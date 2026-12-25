mod common;

use chrono::{Duration, Utc};
use common::*;
use pemo_orchestrator::executor::{Executor, KubernetesExecutor, LocalExecutor};
use pemo_orchestrator::http::HttpServer;
use pemo_orchestrator::service::{Orchestrator, OrchestratorConfig};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::Arc;
use uuid::Uuid;

fn make_script(dir: &std::path::Path, name: &str, body: &str) -> PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, body).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    path
}

fn run_contract(executor: Arc<dyn Executor>) -> Value {
    reset_db();
    let mut client = db_client();
    pemo_orchestrator::store::apply_schema(&mut client).expect("schema");
    let orch = Arc::new(Orchestrator::new(
        client,
        OrchestratorConfig::default(),
        executor,
    ));
    let server = HttpServer::start("127.0.0.1:0", orch.clone()).expect("server");
    let addr = server.addr;

    let body = trigger_body("llm-docs", llm_docs_target(), "v1", "2026-12-24T00:00:00Z");
    let (status, created) = http_json(addr, "POST", "/v1/jobs", Some(TRIGGER_TOKEN), Some(body));
    assert_eq!(status, 201, "{created}");
    let job_id = Uuid::parse_str(created["job_id"].as_str().unwrap()).unwrap();
    let token = token_from_response(&created);
    let (status, _) = http_json(
        addr,
        "POST",
        &format!("/v1/jobs/{job_id}/steps"),
        Some(&token),
        Some(save_step_body("step-1", 1, "h1", 10, 0.1)),
    );
    assert_eq!(status, 201);

    let mut db = db_client();
    db.execute(
        "UPDATE core.jobs SET lease_expires_at = now() - interval '1 second' WHERE id=$1",
        &[&job_id],
    )
    .unwrap();
    let (status, stats) = http_json(
        addr,
        "POST",
        "/v1/admin/reconcile",
        Some(TRIGGER_TOKEN),
        Some(json!({})),
    );
    assert_eq!(status, 200, "{stats}");
    assert_eq!(stats["expired_leases"], 1);
    assert_eq!(stats["retries_queued"], 1);
    let queued = fetch_job(&orch_env(addr, orch.clone()), job_id);
    assert_eq!(queued.status, "queued");
    let future = (Utc::now() + Duration::seconds(3)).to_rfc3339();
    let (status, stats) = http_json(
        addr,
        "POST",
        "/v1/admin/reconcile",
        Some(TRIGGER_TOKEN),
        Some(json!({"now": future})),
    );
    assert_eq!(status, 200, "{stats}");
    let running = fetch_job(&orch_env(addr, orch.clone()), job_id);
    assert_eq!(running.status, "running");
    assert_eq!(running.attempt, 2);
    let new_token = mint_runner_token(&running, running.lease_owner.as_deref().unwrap());
    let (status, context) = http_json(
        addr,
        "GET",
        &format!("/v1/jobs/{job_id}"),
        Some(&new_token),
        None,
    );
    assert_eq!(status, 200, "{context}");
    assert_eq!(context["steps"].as_array().unwrap().len(), 1);
    let (status, replay) = http_json(
        addr,
        "POST",
        &format!("/v1/jobs/{job_id}/steps"),
        Some(&new_token),
        Some(save_step_body("step-1", 1, "h1", 10, 0.1)),
    );
    assert_eq!(status, 200, "{replay}");
    assert_eq!(replay["replayed"], true);
    let (status, _) = http_json(
        addr,
        "POST",
        &format!("/v1/jobs/{job_id}/steps"),
        Some(&new_token),
        Some(save_step_body("step-2", 2, "h2", 15, 0.2)),
    );
    assert_eq!(status, 201);
    let (status, completed) = http_json(
        addr,
        "POST",
        &format!("/v1/jobs/{job_id}/complete"),
        Some(&new_token),
        Some(json!({"result": {"ok": true}})),
    );
    assert_eq!(status, 200, "{completed}");

    let second_body = trigger_body("llm-docs", llm_docs_target(), "v2", "2026-12-24T00:01:00Z");
    let (status, second) = http_json(
        addr,
        "POST",
        "/v1/jobs",
        Some(TRIGGER_TOKEN),
        Some(second_body),
    );
    assert_eq!(status, 201, "{second}");
    let second_id = Uuid::parse_str(second["job_id"].as_str().unwrap()).unwrap();
    let (status, cancelled) = http_json(
        addr,
        "POST",
        &format!("/v1/jobs/{second_id}/cancel"),
        Some(TRIGGER_TOKEN),
        Some(json!({"reason": "parity"})),
    );
    assert_eq!(status, 200, "{cancelled}");
    let (status, again) = http_json(
        addr,
        "POST",
        &format!("/v1/jobs/{second_id}/cancel"),
        Some(TRIGGER_TOKEN),
        Some(json!({})),
    );
    assert_eq!(status, 200);
    assert_eq!(again["idempotent"], true);
    let (status, second_trace) = http_json(
        addr,
        "GET",
        &format!("/v1/jobs/{second_id}/trace"),
        Some(TRIGGER_TOKEN),
        None,
    );
    assert_eq!(status, 200);
    assert_eq!(second_trace["status"], "cancelled");

    let (status, trace) = http_json(
        addr,
        "GET",
        &format!("/v1/jobs/{job_id}/trace"),
        Some(TRIGGER_TOKEN),
        None,
    );
    assert_eq!(status, 200, "{trace}");
    let steps: Vec<Value> = trace["steps"]
        .as_array()
        .unwrap()
        .iter()
        .map(|step| json!({"name": step["name"], "seq": step["seq"], "input_hash": step["input_hash"], "usage": step["usage"]}))
        .collect();
    json!({
        "status": trace["status"],
        "attempt": trace["attempt"],
        "steps": steps,
        "usage": trace["usage"],
        "error": trace["error"],
        "budget": trace["budget"],
        "cancel_status": second_trace["status"],
        "cancel_idempotent": again["idempotent"]
    })
}

fn orch_env(addr: std::net::SocketAddr, orch: Arc<Orchestrator>) -> TestEnv {
    TestEnv::attach(addr, orch)
}

#[test]
fn local_and_kubernetes_executors_follow_same_contract() {
    let _guard = serial();
    let dir = std::env::temp_dir().join(format!("pemo-parity-{}", Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let local_stub = make_script(&dir, "stub", "#!/bin/sh\nexit 0\n");
    let kubectl = make_script(&dir, "kubectl", "#!/bin/sh\nexit 0\n");
    let local: Arc<dyn Executor> = Arc::new(LocalExecutor::new(local_stub, vec![]));
    let kube: Arc<dyn Executor> = Arc::new(KubernetesExecutor::new(
        "pemo".into(),
        kubectl.to_string_lossy().to_string(),
        "pemo-sandbox".into(),
        vec![],
    ));
    let local_result = run_contract(local);
    let kube_result = run_contract(kube);
    assert_eq!(local_result, kube_result);
    assert_eq!(local_result["status"], "succeeded");
    assert_eq!(local_result["attempt"], 2);
    assert_eq!(local_result["cancel_status"], "cancelled");
    assert_eq!(local_result["cancel_idempotent"], true);
    let _ = std::fs::remove_dir_all(&dir);
}
