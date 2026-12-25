mod common;

use chrono::{Duration, Utc};
use common::*;
use pemo_orchestrator::executor::LocalExecutor;
use pemo_orchestrator::http::HttpServer;
use pemo_orchestrator::service::{Orchestrator, OrchestratorConfig};
use serde_json::json;
use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::Arc;
use std::thread;
use std::time::{Duration as StdDuration, Instant};
use uuid::Uuid;

fn stub_binary() -> PathBuf {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    for rel in [
        "target/debug/pemo-runner-stub",
        "target/release/pemo-runner-stub",
    ] {
        let path = root.join(rel);
        if path.is_file() {
            return path;
        }
    }
    panic!("pemo-runner-stub binary not found; run cargo build --workspace first");
}

fn start_local_env(
    extra_env: Vec<(String, String)>,
) -> (std::net::SocketAddr, Arc<Orchestrator>, HttpServer) {
    reset_db();
    let mut client = db_client();
    pemo_orchestrator::store::apply_schema(&mut client).expect("schema");
    let listener = TcpListener::bind("127.0.0.1:0").expect("probe bind");
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let mut base_env = vec![(
        "PEMO_ORCHESTRATOR_URL".to_string(),
        format!("http://127.0.0.1:{port}"),
    )];
    base_env.extend(extra_env);
    let executor = Arc::new(LocalExecutor::new(stub_binary(), base_env));
    let config = OrchestratorConfig {
        secret: SECRET.to_string(),
        ..OrchestratorConfig::default()
    };
    let orch = Arc::new(Orchestrator::new(client, config, executor));
    let server = HttpServer::start(&format!("127.0.0.1:{port}"), orch.clone()).expect("server");
    (server.addr, orch, server)
}

fn wait_until<F: Fn() -> bool>(what: &str, timeout_ms: u64, predicate: F) {
    let start = Instant::now();
    while start.elapsed() < StdDuration::from_millis(timeout_ms) {
        if predicate() {
            return;
        }
        thread::sleep(StdDuration::from_millis(50));
    }
    panic!("timeout waiting for {what}");
}

#[test]
fn local_executor_runs_stub_to_completion_and_trace() {
    let _guard = serial();
    let (addr, _orch, _server) = start_local_env(vec![
        ("PEMO_STUB_TOTAL_STEPS".into(), "2".into()),
        ("PEMO_STUB_USAGE_TOKENS".into(), "25".into()),
        ("PEMO_STUB_USAGE_COST".into(), "0.5".into()),
    ]);
    let (status, created) = http_json(
        addr,
        "POST",
        "/v1/jobs",
        Some(TRIGGER_TOKEN),
        Some(trigger_body(
            "llm-docs",
            llm_docs_target(),
            "v1",
            "2026-12-24T00:00:00Z",
        )),
    );
    assert_eq!(status, 201, "{created}");
    let job_id = Uuid::parse_str(created["job_id"].as_str().unwrap()).unwrap();
    wait_until("job succeeded", 5000, || {
        let mut client = db_client();
        let status: String = client
            .query_one("SELECT status FROM core.jobs WHERE id=$1", &[&job_id])
            .unwrap()
            .get(0);
        status == "succeeded"
    });
    let (status, trace) = http_json(
        addr,
        "GET",
        &format!("/v1/jobs/{job_id}/trace"),
        Some(TRIGGER_TOKEN),
        None,
    );
    assert_eq!(status, 200, "{trace}");
    assert_eq!(trace["steps"].as_array().unwrap().len(), 2);
    assert_eq!(trace["usage"]["tokens"], 50);
    assert_eq!(trace["usage"]["cost_usd"], 1.0);
    assert_eq!(trace["usage"]["turns"], 2);
}

#[test]
fn local_executor_crash_after_save_resumes_without_replaying() {
    let _guard = serial();
    let (addr, _orch, _server) = start_local_env(vec![
        ("PEMO_STUB_TOTAL_STEPS".into(), "2".into()),
        ("PEMO_STUB_CRASH_AFTER_SAVE_ATTEMPT".into(), "1".into()),
    ]);
    let (status, created) = http_json(
        addr,
        "POST",
        "/v1/jobs",
        Some(TRIGGER_TOKEN),
        Some(trigger_body(
            "llm-docs",
            llm_docs_target(),
            "v1",
            "2026-12-24T00:00:00Z",
        )),
    );
    assert_eq!(status, 201, "{created}");
    let job_id = Uuid::parse_str(created["job_id"].as_str().unwrap()).unwrap();
    wait_until("step 1 saved before crash", 3000, || {
        step_count(job_id) == 1
    });
    // Crash occurred after save; job must not be marked done.
    {
        let mut client = db_client();
        let status: String = client
            .query_one("SELECT status FROM core.jobs WHERE id=$1", &[&job_id])
            .unwrap()
            .get(0);
        assert_eq!(status, "running");
        client
            .execute(
                "UPDATE core.jobs SET lease_expires_at = now() - interval '1 second' WHERE id=$1",
                &[&job_id],
            )
            .unwrap();
    }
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
    let future = (Utc::now() + Duration::seconds(3)).to_rfc3339();
    let (status, stats) = http_json(
        addr,
        "POST",
        "/v1/admin/reconcile",
        Some(TRIGGER_TOKEN),
        Some(json!({"now": future})),
    );
    assert_eq!(status, 200, "{stats}");
    wait_until("job succeeded after resume", 5000, || {
        let mut client = db_client();
        let status: String = client
            .query_one("SELECT status FROM core.jobs WHERE id=$1", &[&job_id])
            .unwrap()
            .get(0);
        status == "succeeded"
    });
    let job = fetch_job(&_orch_env(), job_id);
    assert_eq!(job.attempt, 2);
    assert_eq!(step_count(job_id), 2);
}

fn _orch_env() -> TestEnv {
    // Helper adapter only for fetch_job signature; the DB URL is global.
    TestEnv::attach(
        "127.0.0.1:0".parse().unwrap(),
        Arc::new(Orchestrator::new(
            db_client(),
            OrchestratorConfig::default(),
            Arc::new(pemo_orchestrator::executor::LocalExecutor::new(
                stub_binary(),
                vec![],
            )),
        )),
    )
}
