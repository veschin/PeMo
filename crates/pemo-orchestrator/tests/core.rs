mod common;

use chrono::{Duration, Utc};
use common::*;
use pemo_orchestrator::executor::{
    build_k8s_job_manifest, validate_k8s_job_manifest, Executor, ExecutorError, JobPodSpec,
    KubernetesExecutor,
};
use pemo_orchestrator::service::OrchestratorConfig;
use serde_json::{json, Value};
use std::sync::Arc;
use std::thread;
use uuid::Uuid;

#[test]
fn duplicate_trigger_returns_existing_job() {
    let _guard = serial();
    let env = TestEnv::start();
    let body = trigger_body("llm-docs", llm_docs_target(), "v1", "2026-12-24T00:00:00Z");
    let (status, first) = create_job(&env, body.clone());
    assert_eq!(status, 201, "{first}");
    assert_eq!(first["deduped"], false);
    assert_eq!(first["status"], "running");
    assert_eq!(first["attempt"], 1);
    assert_eq!(env.executor.submission_count(), 1);
    let job_id = first["job_id"].as_str().unwrap().to_string();

    let (status, second) = create_job(&env, body);
    assert_eq!(status, 200, "{second}");
    assert_eq!(second["deduped"], true);
    assert_eq!(second["job_id"], job_id);
    assert_eq!(env.executor.submission_count(), 1);
    assert_eq!(job_count(), 1);
}

#[test]
fn concurrent_duplicate_trigger_creates_one_job_and_pod() {
    let _guard = serial();
    let env = TestEnv::start();
    let body = trigger_body("llm-docs", llm_docs_target(), "v1", "2026-12-24T00:00:00Z");
    let addr = env.addr;
    let mut handles = Vec::new();
    for _ in 0..2 {
        let body = body.clone();
        handles.push(thread::spawn(move || {
            http_json(addr, "POST", "/v1/jobs", Some(TRIGGER_TOKEN), Some(body))
        }));
    }
    let results: Vec<(u16, Value)> = handles.into_iter().map(|h| h.join().unwrap()).collect();
    assert!(
        results.iter().all(|(s, _)| *s == 200 || *s == 201),
        "{results:?}"
    );
    assert_eq!(results[0].1["job_id"], results[1].1["job_id"]);
    assert_eq!(job_count(), 1);
    assert_eq!(env.executor.submission_count(), 1);
}

#[test]
fn cross_connection_concurrent_duplicate_trigger_returns_one_job() {
    let _guard = serial();
    reset_db();
    let mut client_a = db_client();
    let mut client_b = db_client();
    pemo_orchestrator::store::apply_schema(&mut client_a).unwrap();
    pemo_orchestrator::store::apply_schema(&mut client_b).unwrap();
    let exec_a = Arc::new(FakeExecutor::new());
    let exec_b = Arc::new(FakeExecutor::new());
    let orch_a = Arc::new(pemo_orchestrator::service::Orchestrator::new(
        client_a,
        OrchestratorConfig::default(),
        exec_a.clone(),
    ));
    let orch_b = Arc::new(pemo_orchestrator::service::Orchestrator::new(
        client_b,
        OrchestratorConfig::default(),
        exec_b.clone(),
    ));
    let server_a = pemo_orchestrator::http::HttpServer::start("127.0.0.1:0", orch_a).unwrap();
    let server_b = pemo_orchestrator::http::HttpServer::start("127.0.0.1:0", orch_b).unwrap();
    let body = trigger_body("llm-docs", llm_docs_target(), "v1", "2026-12-24T00:00:00Z");
    let addr_a = server_a.addr;
    let addr_b = server_b.addr;
    let body_a = body.clone();
    let body_b = body;
    let first = thread::spawn(move || {
        http_json(
            addr_a,
            "POST",
            "/v1/jobs",
            Some(TRIGGER_TOKEN),
            Some(body_a),
        )
    });
    let second = thread::spawn(move || {
        http_json(
            addr_b,
            "POST",
            "/v1/jobs",
            Some(TRIGGER_TOKEN),
            Some(body_b),
        )
    });
    let (a, b) = (first.join().unwrap(), second.join().unwrap());
    assert!(a.0 == 201 || a.0 == 200, "{a:?}");
    assert!(b.0 == 201 || b.0 == 200, "{b:?}");
    assert_eq!(a.1["job_id"], b.1["job_id"]);
    assert!(a.1["deduped"] != b.1["deduped"]);
    assert_eq!(job_count(), 1);
    assert_eq!(exec_a.submission_count() + exec_b.submission_count(), 1);
}

#[test]
fn malformed_unauthorized_and_unknown_triggers_persist_nothing() {
    let _guard = serial();
    let env = TestEnv::start();
    let (status, _) = http_request(env.addr, "POST", "/v1/jobs", None, Some("{}"));
    assert_eq!(status, 401);
    let (status, _) = http_request(env.addr, "POST", "/v1/jobs", Some("wrong"), Some("{}"));
    assert_eq!(status, 401);
    let (status, _) = http_request(
        env.addr,
        "POST",
        "/v1/jobs",
        Some(TRIGGER_TOKEN),
        Some("{bad"),
    );
    assert_eq!(status, 400);
    let (status, body) = create_job(
        &env,
        trigger_body("nope", llm_docs_target(), "v1", "2026-12-24T00:00:00Z"),
    );
    assert_eq!(status, 422);
    assert_eq!(body["error"]["code"], "unknown_recipe");
    let (status, body) = create_job(
        &env,
        trigger_body(
            "llm-docs",
            json!({"type": "repository", "key": "102", "service": "payments-api"}),
            "v1",
            "2026-12-24T00:00:00Z",
        ),
    );
    assert_eq!(status, 422);
    assert_eq!(body["error"]["code"], "unexpected_target");
    let (status, body) = create_job(
        &env,
        trigger_body(
            "llm-docs",
            json!({"type": "repository", "key": "101", "service": "billing-admin"}),
            "v1",
            "2026-12-24T00:00:00Z",
        ),
    );
    assert_eq!(status, 422);
    assert_eq!(body["error"]["code"], "unexpected_target");
    let (status, _) = create_job(&env, json!({"recipe": "llm-docs"}));
    assert_eq!(status, 400);
    assert_eq!(job_count(), 0);
    assert_eq!(env.executor.submission_count(), 0);
    let (status, health) = http_request(env.addr, "GET", "/healthz", None, None);
    assert_eq!(status, 200);
    assert_eq!(health["ok"], true);
}

#[test]
fn stale_version_and_target_lock_keep_existing_job() {
    let _guard = serial();
    let env = TestEnv::start();
    let (status, first) = create_llm_docs(&env, "v2", "2026-12-24T00:00:10Z");
    assert_eq!(status, 201);
    let job_id = first["job_id"].as_str().unwrap().to_string();
    let (status, body) = create_llm_docs(&env, "v1", "2026-12-24T00:00:00Z");
    assert_eq!(status, 409, "{body}");
    assert_eq!(body["error"]["code"], "stale_input_version");
    let (status, body) = create_llm_docs(&env, "v3", "2026-12-24T00:00:20Z");
    assert_eq!(status, 409, "{body}");
    assert_eq!(body["error"]["code"], "target_locked");
    assert_eq!(body["error"]["retryable"], true);
    assert_eq!(job_count(), 1);
    assert_eq!(env.executor.submission_count(), 1);
    let (status, cancelled) = http_json(
        env.addr,
        "POST",
        &format!("/v1/jobs/{job_id}/cancel"),
        Some(TRIGGER_TOKEN),
        Some(json!({"reason": "unlock"})),
    );
    assert_eq!(status, 200);
    assert_eq!(cancelled["status"], "cancelled");
    let (status, _) = create_llm_docs(&env, "v3", "2026-12-24T00:00:20Z");
    assert_eq!(status, 201);
    assert_eq!(job_count(), 2);
}

#[test]
fn dispatch_timeout_leaves_recoverable_job_without_duplicate_job() {
    let _guard = serial();
    let env = TestEnv::start();
    env.executor.fail_next(ExecutorError::retryable(
        "upstream_timeout",
        "kubernetes API timeout",
    ));
    let (status, body) = create_llm_docs(&env, "v1", "2026-12-24T00:00:00Z");
    assert_eq!(status, 503, "{body}");
    assert_eq!(body["error"]["code"], "upstream_unavailable");
    assert_eq!(body["error"]["retryable"], true);
    let job_id = Uuid::parse_str(
        body["job_id"]
            .as_str()
            .expect("dispatch error includes job_id"),
    )
    .unwrap();
    assert_eq!(job_count(), 1);
    let queued = fetch_job(&env, job_id);
    assert_eq!(queued.status, "queued");
    assert!(queued.error.is_some());
    let future = (Utc::now() + Duration::seconds(5)).to_rfc3339();
    let (status, stats) = http_json(
        env.addr,
        "POST",
        "/v1/admin/reconcile",
        Some(TRIGGER_TOKEN),
        Some(json!({"now": future})),
    );
    assert_eq!(status, 200, "{stats}");
    let running = fetch_job(&env, job_id);
    assert_eq!(running.status, "running");
    assert_eq!(running.attempt, 2);
    assert_eq!(job_count(), 1);
    assert_eq!(env.executor.submission_count(), 2);
    assert!(running.pod_ref.is_some());
}

#[test]
fn forbidden_pod_specs_and_kubernetes_api_errors_are_rejected() {
    let _guard = serial();
    let env = TestEnv::start();
    let good = JobPodSpec {
        recipe: "llm-docs".into(),
        job_id: Uuid::new_v4(),
        attempt: 1,
        token: "t".into(),
        image: "pemo-runner-stub:dev".into(),
        limits: json!({"cpu": "1", "memory": "2Gi"}),
        runtime_class: "pemo-sandbox".into(),
        namespace: "pemo".into(),
        ttl_seconds: 600,
        deadline_sec: 900,
        env: vec![],
    };
    let manifest = build_k8s_job_manifest(&good).expect("valid manifest");
    assert!(validate_k8s_job_manifest(&manifest).is_ok());
    let mut two = manifest.clone();
    two["spec"]["template"]["spec"]["containers"]
        .as_array_mut()
        .unwrap()
        .push(json!({"name": "sidecar", "image": "x"}));
    assert_eq!(
        validate_k8s_job_manifest(&two).unwrap_err().code,
        "forbidden_pod_spec"
    );
    let mut sa = manifest.clone();
    sa["spec"]["template"]["spec"]["automountServiceAccountToken"] = json!(true);
    assert_eq!(
        validate_k8s_job_manifest(&sa).unwrap_err().code,
        "forbidden_pod_spec"
    );
    let mut runtime = manifest.clone();
    runtime["spec"]["template"]["spec"]
        .as_object_mut()
        .unwrap()
        .remove("runtimeClassName");
    assert_eq!(
        validate_k8s_job_manifest(&runtime).unwrap_err().code,
        "forbidden_pod_spec"
    );
    let mut runc = manifest.clone();
    runc["spec"]["template"]["spec"]["runtimeClassName"] = json!("runc");
    assert_eq!(
        validate_k8s_job_manifest(&runc).unwrap_err().code,
        "forbidden_pod_spec"
    );
    let mut limits = manifest.clone();
    limits["spec"]["template"]["spec"]["containers"][0]["resources"]
        .as_object_mut()
        .unwrap()
        .remove("limits");
    assert_eq!(
        validate_k8s_job_manifest(&limits).unwrap_err().code,
        "forbidden_pod_spec"
    );
    let mut bad_spec = good.clone();
    bad_spec.limits = json!({});
    assert_eq!(
        build_k8s_job_manifest(&bad_spec).unwrap_err().code,
        "forbidden_pod_spec"
    );
    let (status, body) = create_job(
        &env,
        json!({
            "recipe": "llm-docs", "target": llm_docs_target(), "input_version": "v1",
            "source": "manual", "limits": {"cpu": ""}
        }),
    );
    assert_eq!(status, 400, "{body}");
    assert_eq!(job_count(), 0);

    // Kubernetes executor handles AlreadyExists (recovery) and errors idempotently.
    let dir = std::env::temp_dir().join(format!("pemo-kubectl-{}", Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let script = dir.join("kubectl");
    std::fs::write(
        &script,
        "#!/bin/sh\nif [ \"$1\" = create ]; then\n  if [ -f \"$LOG\" ]; then echo 'Error from server (AlreadyExists): jobs.batch already exists' >&2; exit 1; fi\n  touch \"$LOG\"; cat > \"$LOG\".manifest; exit 0\nfi\necho \"$@\" >> \"$LOG\".delete\nexit 0\n",
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let log_path = dir.join("log");
    std::env::set_var("LOG", &log_path);
    let executor = KubernetesExecutor::new(
        "pemo".into(),
        script.to_string_lossy().to_string(),
        "pemo-sandbox".into(),
        vec![(
            "PEMO_ORCHESTRATOR_URL".into(),
            "http://orchestrator:9000".into(),
        )],
    );
    let first = executor.submit(&good).expect("first create");
    let second = executor.submit(&good).expect("AlreadyExists recovery");
    assert_eq!(first, second);
    executor
        .deschedule(good.job_id, Some(&first))
        .expect("delete");
    assert!(
        std::fs::read_to_string(format!("{}.manifest", log_path.display()))
            .unwrap()
            .contains("pemo-job-")
    );
    assert!(
        std::fs::read_to_string(format!("{}.delete", log_path.display()))
            .unwrap()
            .contains("delete")
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn happy_step_trace_completion_and_ttl_cleanup() {
    let _guard = serial();
    let env = TestEnv::start();
    let (status, created) = create_llm_docs(&env, "v1", "2026-12-24T00:00:00Z");
    assert_eq!(status, 201, "{created}");
    let job_id = Uuid::parse_str(created["job_id"].as_str().unwrap()).unwrap();
    let token = token_from_response(&created);
    let (status, context) = http_json(
        env.addr,
        "GET",
        &format!("/v1/jobs/{job_id}"),
        Some(&token),
        None,
    );
    assert_eq!(status, 200, "{context}");
    assert_eq!(context["job"]["status"], "running");
    assert_eq!(context["steps"].as_array().unwrap().len(), 0);
    let (status, hb) = http_json(
        env.addr,
        "POST",
        &format!("/v1/jobs/{job_id}/heartbeat"),
        Some(&token),
        Some(json!({})),
    );
    assert_eq!(status, 200, "{hb}");
    assert!(hb["remaining_budget"]["tokens"].as_u64().unwrap() > 0);
    let step = save_step_body("analyze", 1, "ih-1", 100, 0.01);
    let (status, saved) = http_json(
        env.addr,
        "POST",
        &format!("/v1/jobs/{job_id}/steps"),
        Some(&token),
        Some(step.clone()),
    );
    assert_eq!(status, 201, "{saved}");
    assert_eq!(saved["replayed"], false);
    let (status, replay) = http_json(
        env.addr,
        "POST",
        &format!("/v1/jobs/{job_id}/steps"),
        Some(&token),
        Some(step),
    );
    assert_eq!(status, 200, "{replay}");
    assert_eq!(replay["replayed"], true);
    let step2 = save_step_body("publish", 2, "ih-2", 50, 0.02);
    let (status, _) = http_json(
        env.addr,
        "POST",
        &format!("/v1/jobs/{job_id}/steps"),
        Some(&token),
        Some(step2),
    );
    assert_eq!(status, 201);
    let action_id = Uuid::new_v4();
    env.orch
        .db()
        .execute(
            "INSERT INTO core.actions (action_id, connector, operation, idempotency_key, request_hash, target, job_id, sub, external_id, status, duration_ms, trace_id) VALUES ($1,'gitlab','create_merge_request','llm-docs:101:abc:mr','hash-1',$2,$3,'runner-a1','5001','succeeded',12,$4)",
            &[&action_id, &json!({"key":"101"}), &job_id, &created["trace_id"].as_str().unwrap()],
        )
        .unwrap();
    let (status, trace) = http_json(
        env.addr,
        "GET",
        &format!("/v1/jobs/{job_id}/trace"),
        Some(TRIGGER_TOKEN),
        None,
    );
    assert_eq!(status, 200, "{trace}");
    assert_eq!(trace["trace_id"], created["trace_id"]);
    assert_eq!(trace["steps"].as_array().unwrap().len(), 2);
    assert_eq!(trace["usage"]["tokens"], 150);
    assert_eq!(trace["usage"]["turns"], 2);
    assert_eq!(trace["budget"]["max_turns"], 12);
    assert_eq!(trace["actions"].as_array().unwrap().len(), 1);
    let action = &trace["actions"][0];
    assert_eq!(action["action_id"], action_id.to_string());
    assert_eq!(action["connector"], "gitlab");
    assert_eq!(action["operation"], "create_merge_request");
    assert_eq!(action["idempotency_key"], "llm-docs:101:abc:mr");
    assert_eq!(action["external_id"], "5001");
    assert_eq!(action["status"], "succeeded");
    assert_eq!(action["duration_ms"], 12);
    let (status, done) = http_json(
        env.addr,
        "POST",
        &format!("/v1/jobs/{job_id}/complete"),
        Some(&token),
        Some(json!({"result": {"ok": true}})),
    );
    assert_eq!(status, 200, "{done}");
    assert_eq!(done["status"], "succeeded");
    let finished = fetch_job(&env, job_id);
    assert_eq!(finished.status, "succeeded");
    let future = (Utc::now() + Duration::seconds(601)).to_rfc3339();
    let (status, stats) = http_json(
        env.addr,
        "POST",
        "/v1/admin/reconcile",
        Some(TRIGGER_TOKEN),
        Some(json!({"now": future})),
    );
    assert_eq!(status, 200, "{stats}");
    let cleaned = fetch_job(&env, job_id);
    assert!(cleaned.cleaned_at.is_some());
    assert!(env
        .executor
        .descheduled()
        .iter()
        .any(|(id, _)| *id == job_id));
}

#[test]
fn cancel_wins_and_blocks_later_steps() {
    let _guard = serial();
    let env = TestEnv::start();
    let (status, created) = create_llm_docs(&env, "v1", "2026-12-24T00:00:00Z");
    assert_eq!(status, 201);
    let job_id = Uuid::parse_str(created["job_id"].as_str().unwrap()).unwrap();
    let token = token_from_response(&created);
    let (status, _) = http_json(
        env.addr,
        "POST",
        &format!("/v1/jobs/{job_id}/steps"),
        Some(&token),
        Some(save_step_body("step-1", 1, "h1", 10, 0.0)),
    );
    assert_eq!(status, 201);
    let (status, cancelled) = http_json(
        env.addr,
        "POST",
        &format!("/v1/jobs/{job_id}/cancel"),
        Some(TRIGGER_TOKEN),
        Some(json!({"reason": "operator"})),
    );
    assert_eq!(status, 200, "{cancelled}");
    assert_eq!(cancelled["status"], "cancelled");
    let (status, body) = http_json(
        env.addr,
        "POST",
        &format!("/v1/jobs/{job_id}/steps"),
        Some(&token),
        Some(save_step_body("step-2", 2, "h2", 10, 0.0)),
    );
    assert_eq!(status, 409, "{body}");
    assert_eq!(body["error"]["code"], "job_terminal");
    let (status, body) = http_json(
        env.addr,
        "POST",
        &format!("/v1/jobs/{job_id}/heartbeat"),
        Some(&token),
        Some(json!({})),
    );
    assert_eq!(status, 409, "{body}");
    let (status, body) = http_json(
        env.addr,
        "POST",
        &format!("/v1/jobs/{job_id}/complete"),
        Some(&token),
        Some(json!({})),
    );
    assert_eq!(status, 409, "{body}");
    assert_eq!(step_count(job_id), 1);
    let (status, again) = http_json(
        env.addr,
        "POST",
        &format!("/v1/jobs/{job_id}/cancel"),
        Some(TRIGGER_TOKEN),
        Some(json!({})),
    );
    assert_eq!(status, 200);
    assert_eq!(again["idempotent"], true);
    assert!(env
        .executor
        .descheduled()
        .iter()
        .any(|(id, _)| *id == job_id));
}

#[test]
fn deadline_blocks_step_and_fails_job() {
    let _guard = serial();
    let env = TestEnv::start();
    let (status, created) = create_llm_docs(&env, "v1", "2026-12-24T00:00:00Z");
    assert_eq!(status, 201);
    let job_id = Uuid::parse_str(created["job_id"].as_str().unwrap()).unwrap();
    let token = token_from_response(&created);
    env.orch
        .db()
        .execute(
            "UPDATE core.jobs SET deadline_at = now() - interval '1 second' WHERE id=$1",
            &[&job_id],
        )
        .unwrap();
    let (status, body) = http_json(
        env.addr,
        "POST",
        &format!("/v1/jobs/{job_id}/steps"),
        Some(&token),
        Some(save_step_body("step-1", 1, "h1", 10, 0.0)),
    );
    assert_eq!(status, 409, "{body}");
    assert_eq!(body["error"]["code"], "deadline_exceeded");
    assert_eq!(step_count(job_id), 0);
    let job = fetch_job(&env, job_id);
    assert_eq!(job.status, "failed");
    let (status, body) = http_json(
        env.addr,
        "POST",
        &format!("/v1/jobs/{job_id}/complete"),
        Some(&token),
        Some(json!({})),
    );
    assert_eq!(status, 409, "{body}");
}

#[test]
fn budget_breach_and_step_conflict_are_atomic() {
    let _guard = serial();
    let env = TestEnv::start();
    let body = json!({
        "recipe": "llm-docs", "target": llm_docs_target(), "input_version": "v1",
        "observed_at": "2026-12-24T00:00:00Z", "source": "manual",
        "budget": {"max_turns": 2, "max_tokens": 100, "max_cost_usd": 1.0, "deadline_sec": 600}
    });
    let (status, created) = create_job(&env, body);
    assert_eq!(status, 201, "{created}");
    let job_id = Uuid::parse_str(created["job_id"].as_str().unwrap()).unwrap();
    let token = token_from_response(&created);
    let (status, _) = http_json(
        env.addr,
        "POST",
        &format!("/v1/jobs/{job_id}/steps"),
        Some(&token),
        Some(save_step_body("step-1", 1, "h1", 60, 0.01)),
    );
    assert_eq!(status, 201);
    let (status, body) = http_json(
        env.addr,
        "POST",
        &format!("/v1/jobs/{job_id}/steps"),
        Some(&token),
        Some(save_step_body("step-2", 2, "h2", 50, 0.01)),
    );
    assert_eq!(status, 422, "{body}");
    assert_eq!(body["error"]["code"], "budget_exceeded");
    assert_eq!(step_count(job_id), 1);
    let job = fetch_job(&env, job_id);
    assert_eq!(job.status, "failed");
    assert_eq!(job.usage["tokens"], 60);

    let env = TestEnv::start();
    let (status, created) = create_llm_docs(&env, "v1", "2026-12-24T00:00:00Z");
    assert_eq!(status, 201);
    let job_id = Uuid::parse_str(created["job_id"].as_str().unwrap()).unwrap();
    let token = token_from_response(&created);
    let (status, _) = http_json(
        env.addr,
        "POST",
        &format!("/v1/jobs/{job_id}/steps"),
        Some(&token),
        Some(json!({"name": "s1", "seq": 1, "input_hash": "h1", "output": {"a": 1}})),
    );
    assert_eq!(status, 201);
    let (status, body) = http_json(
        env.addr,
        "POST",
        &format!("/v1/jobs/{job_id}/steps"),
        Some(&token),
        Some(json!({"name": "s1", "seq": 1, "input_hash": "h2", "output": {"a": 1}})),
    );
    assert_eq!(status, 409, "{body}");
    assert_eq!(body["error"]["code"], "step_conflict");
    let (status, body) = http_json(
        env.addr,
        "POST",
        &format!("/v1/jobs/{job_id}/steps"),
        Some(&token),
        Some(json!({"name": "s2", "seq": 1, "input_hash": "h2", "output": {"a": 2}})),
    );
    assert_eq!(status, 409, "{body}");
    assert_eq!(step_count(job_id), 1);
}

#[test]
fn retry_reaches_attempt_cap_without_infinite_retry() {
    let _guard = serial();
    let env = TestEnv::start();
    let (status, created) = create_llm_docs(&env, "v1", "2026-12-24T00:00:00Z");
    assert_eq!(status, 201, "{created}");
    let job_id = Uuid::parse_str(created["job_id"].as_str().unwrap()).unwrap();
    let mut token = token_from_response(&created);
    for attempt in 1i32..=3 {
        let (status, result) = http_json(
            env.addr,
            "POST",
            &format!("/v1/jobs/{job_id}/fail"),
            Some(&token),
            Some(json!({"code": "connector_timeout", "message": "boom", "retryable": true})),
        );
        assert_eq!(status, 200, "{result}");
        if attempt < 3 {
            assert_eq!(result["status"], "queued", "{result}");
            assert_eq!(
                result["retry_in_ms"],
                [2000, 10000, 30000][attempt as usize - 1]
            );
            env.orch
                .db()
                .execute(
                    "UPDATE core.jobs SET next_attempt_at = now() - interval '1 second' WHERE id=$1",
                    &[&job_id],
                )
                .unwrap();
            let (status, stats) = http_json(
                env.addr,
                "POST",
                "/v1/admin/reconcile",
                Some(TRIGGER_TOKEN),
                Some(json!({})),
            );
            assert_eq!(status, 200, "{stats}");
            let job = fetch_job(&env, job_id);
            assert_eq!(job.status, "running");
            assert_eq!(job.attempt, attempt + 1);
            token = mint_runner_token(&job, job.lease_owner.as_deref().unwrap());
        } else {
            assert_eq!(result["status"], "failed", "{result}");
            assert_eq!(result["error"]["code"], "connector_timeout");
        }
    }
    let job = fetch_job(&env, job_id);
    assert_eq!(job.status, "failed");
    assert_eq!(job.attempt, 3);
    assert_eq!(job.error.unwrap()["code"], "connector_timeout");
    let (_, stats) = http_json(
        env.addr,
        "POST",
        "/v1/admin/reconcile",
        Some(TRIGGER_TOKEN),
        Some(json!({})),
    );
    assert_eq!(stats["dispatched"], 0);
    assert_eq!(env.executor.submission_count(), 3);
}

#[test]
fn lease_expiry_requeues_and_resumes_without_replaying_step() {
    let _guard = serial();
    let env = TestEnv::start();
    let (status, created) = create_llm_docs(&env, "v1", "2026-12-24T00:00:00Z");
    assert_eq!(status, 201, "{created}");
    let job_id = Uuid::parse_str(created["job_id"].as_str().unwrap()).unwrap();
    let token = token_from_response(&created);
    let step1 = save_step_body("step-1", 1, "h1", 10, 0.0);
    let (status, _) = http_json(
        env.addr,
        "POST",
        &format!("/v1/jobs/{job_id}/steps"),
        Some(&token),
        Some(step1.clone()),
    );
    assert_eq!(status, 201);
    env.orch
        .db()
        .execute(
            "UPDATE core.jobs SET lease_expires_at = now() - interval '1 second' WHERE id=$1",
            &[&job_id],
        )
        .unwrap();
    let (status, stats) = http_json(
        env.addr,
        "POST",
        "/v1/admin/reconcile",
        Some(TRIGGER_TOKEN),
        Some(json!({})),
    );
    assert_eq!(status, 200, "{stats}");
    assert_eq!(stats["expired_leases"], 1);
    assert_eq!(stats["retries_queued"], 1);
    let queued = fetch_job(&env, job_id);
    assert_eq!(queued.status, "queued");
    assert_eq!(queued.attempt, 1);
    assert!(env
        .executor
        .descheduled()
        .iter()
        .any(|(id, _)| *id == job_id));
    let future = (Utc::now() + Duration::seconds(3)).to_rfc3339();
    let (status, stats) = http_json(
        env.addr,
        "POST",
        "/v1/admin/reconcile",
        Some(TRIGGER_TOKEN),
        Some(json!({"now": future})),
    );
    assert_eq!(status, 200, "{stats}");
    let running = fetch_job(&env, job_id);
    assert_eq!(running.status, "running");
    assert_eq!(running.attempt, 2);
    let new_token = mint_runner_token(&running, running.lease_owner.as_deref().unwrap());
    let (status, context) = http_json(
        env.addr,
        "GET",
        &format!("/v1/jobs/{job_id}"),
        Some(&new_token),
        None,
    );
    assert_eq!(status, 200, "{context}");
    assert_eq!(context["steps"].as_array().unwrap().len(), 1);
    let (status, replay) = http_json(
        env.addr,
        "POST",
        &format!("/v1/jobs/{job_id}/steps"),
        Some(&new_token),
        Some(step1),
    );
    assert_eq!(status, 200, "{replay}");
    assert_eq!(replay["replayed"], true);
    let (status, _) = http_json(
        env.addr,
        "POST",
        &format!("/v1/jobs/{job_id}/steps"),
        Some(&new_token),
        Some(save_step_body("step-2", 2, "h2", 10, 0.0)),
    );
    assert_eq!(status, 201);
    let (status, done) = http_json(
        env.addr,
        "POST",
        &format!("/v1/jobs/{job_id}/complete"),
        Some(&new_token),
        Some(json!({})),
    );
    assert_eq!(status, 200, "{done}");
    assert_eq!(done["status"], "succeeded");
    assert_eq!(step_count(job_id), 2);
    assert_eq!(fetch_job(&env, job_id).status, "succeeded");
}

#[test]
fn artifact_endpoints_save_read_and_validate() {
    use base64::Engine as _;
    let _guard = serial();
    let env = TestEnv::start();
    let (status, created) = create_llm_docs(&env, "v1", "2026-12-24T00:00:00Z");
    assert_eq!(status, 201);
    let job_id = Uuid::parse_str(created["job_id"].as_str().unwrap()).unwrap();
    let token = token_from_response(&created);
    let sha = pemo_core::sha256_hex(b"hello");
    let body = json!({
        "name": "verify.log", "step_name": "verify", "content_type": "text/plain",
        "content_base64": "aGVsbG8=", "size_bytes": 5, "sha256": sha
    });
    let (status, saved) = http_json(
        env.addr,
        "POST",
        &format!("/v1/jobs/{job_id}/artifacts"),
        Some(&token),
        Some(body.clone()),
    );
    assert_eq!(status, 201, "{saved}");
    let artifact_id = saved["artifact_id"].as_str().unwrap().to_string();
    assert_eq!(saved["size_bytes"], 5);
    assert_eq!(saved["sha256"], sha);
    assert!(saved["expires_at"].is_string());
    let (status, read) = http_json(
        env.addr,
        "GET",
        &format!("/v1/jobs/{job_id}/artifacts/{artifact_id}"),
        Some(&token),
        None,
    );
    assert_eq!(status, 200, "{read}");
    assert_eq!(read["content_base64"], "aGVsbG8=");
    assert_eq!(read["name"], "verify.log");
    assert_eq!(read["step_name"], "verify");
    assert_eq!(read["content_type"], "text/plain");
    assert!(read["expires_at"].is_string());

    let step_body = json!({
        "name": "verify", "seq": 1, "input_hash": "ih-verify",
        "output": {"passed": true},
        "artifact_refs": [{"artifact_id": artifact_id, "sha256": sha, "size_bytes": 5}]
    });
    let (status, step_saved) = http_json(
        env.addr,
        "POST",
        &format!("/v1/jobs/{job_id}/steps"),
        Some(&token),
        Some(step_body),
    );
    assert_eq!(status, 201, "{step_saved}");
    assert_eq!(
        step_saved["step"]["artifact_refs"][0]["artifact_id"],
        artifact_id
    );
    let (status, context) = http_json(
        env.addr,
        "GET",
        &format!("/v1/jobs/{job_id}"),
        Some(&token),
        None,
    );
    assert_eq!(status, 200, "{context}");
    assert_eq!(context["steps"][0]["artifact_refs"][0]["sha256"], sha);
    let (status, trace) = http_json(
        env.addr,
        "GET",
        &format!("/v1/jobs/{job_id}/trace"),
        Some(TRIGGER_TOKEN),
        None,
    );
    assert_eq!(status, 200, "{trace}");
    assert_eq!(
        trace["steps"][0]["artifact_refs"][0]["artifact_id"],
        artifact_id
    );
    let (status, mismatch) = http_json(
        env.addr,
        "POST",
        &format!("/v1/jobs/{job_id}/steps"),
        Some(&token),
        Some(json!({
            "name": "other", "seq": 2, "input_hash": "ih-other", "output": {},
            "artifact_refs": [{"artifact_id": artifact_id, "sha256": "0".repeat(64), "size_bytes": 5}]
        })),
    );
    assert_eq!(status, 422, "{mismatch}");
    assert_eq!(mismatch["error"]["code"], "artifact_mismatch");
    let (status, missing_ref) = http_json(
        env.addr,
        "POST",
        &format!("/v1/jobs/{job_id}/steps"),
        Some(&token),
        Some(json!({
            "name": "other2", "seq": 3, "input_hash": "ih-other2", "output": {},
            "artifact_refs": [{"artifact_id": Uuid::new_v4(), "sha256": sha, "size_bytes": 5}]
        })),
    );
    assert_eq!(status, 404, "{missing_ref}");
    assert_eq!(missing_ref["error"]["code"], "artifact_mismatch");

    let mut bad_size = body.clone();
    bad_size["size_bytes"] = json!(4);
    let (status, response) = http_json(
        env.addr,
        "POST",
        &format!("/v1/jobs/{job_id}/artifacts"),
        Some(&token),
        Some(bad_size),
    );
    assert_eq!(status, 400, "{response}");
    let mut bad_sha = body.clone();
    bad_sha["sha256"] = json!("0".repeat(64));
    let (status, _) = http_json(
        env.addr,
        "POST",
        &format!("/v1/jobs/{job_id}/artifacts"),
        Some(&token),
        Some(bad_sha),
    );
    assert_eq!(status, 400);
    let mut unknown_field = body.clone();
    unknown_field["bogus"] = json!(true);
    let (status, _) = http_json(
        env.addr,
        "POST",
        &format!("/v1/jobs/{job_id}/artifacts"),
        Some(&token),
        Some(unknown_field),
    );
    assert_eq!(status, 400);
    let big = vec![0_u8; 1_048_577];
    let big_body = json!({
        "name": "big.bin", "content_base64": base64::engine::general_purpose::STANDARD.encode(&big),
        "size_bytes": big.len(), "sha256": pemo_core::sha256_hex(&big)
    });
    let (status, response) = http_json(
        env.addr,
        "POST",
        &format!("/v1/jobs/{job_id}/artifacts"),
        Some(&token),
        Some(big_body),
    );
    assert_eq!(status, 422, "{response}");
    assert_eq!(response["error"]["code"], "artifact_too_large");

    let wrong_claims = pemo_core::Claims {
        iss: "pemo-orchestrator".into(),
        sub: "runner-other-a1".into(),
        job_id: Uuid::new_v4().to_string(),
        recipe: "llm-docs".into(),
        target: llm_docs_target(),
        exp: (Utc::now() + Duration::hours(1)).timestamp() as u64,
    };
    let wrong_token = pemo_core::mint_jwt(SECRET, &wrong_claims).unwrap();
    let (status, _) = http_json(
        env.addr,
        "POST",
        &format!("/v1/jobs/{job_id}/artifacts"),
        Some(&wrong_token),
        Some(body.clone()),
    );
    assert_eq!(status, 403);

    let (status, done) = http_json(
        env.addr,
        "POST",
        &format!("/v1/jobs/{job_id}/complete"),
        Some(&token),
        Some(json!({})),
    );
    assert_eq!(status, 200, "{done}");
    let (status, read_after) = http_json(
        env.addr,
        "GET",
        &format!("/v1/jobs/{job_id}/artifacts/{artifact_id}"),
        Some(&token),
        None,
    );
    assert_eq!(status, 200, "{read_after}");
    let (status, response) = http_json(
        env.addr,
        "POST",
        &format!("/v1/jobs/{job_id}/artifacts"),
        Some(&token),
        Some(body),
    );
    assert_eq!(status, 409, "{response}");
    let (status, _) = http_json(
        env.addr,
        "GET",
        &format!("/v1/jobs/{job_id}/artifacts/{}", Uuid::new_v4()),
        Some(&token),
        None,
    );
    assert_eq!(status, 404);
    env.orch
        .db()
        .execute(
            "UPDATE core.artifacts SET expires_at = now() - interval '1 second' WHERE id=$1",
            &[&Uuid::parse_str(&artifact_id).unwrap()],
        )
        .unwrap();
    let (status, _) = http_json(
        env.addr,
        "GET",
        &format!("/v1/jobs/{job_id}/artifacts/{artifact_id}"),
        Some(&token),
        None,
    );
    assert_eq!(status, 404);
}

#[test]
fn artifact_endpoint_bad_paths_and_job_limit() {
    use base64::Engine as _;
    let _guard = serial();
    let env = TestEnv::start();
    let (status, created) = create_llm_docs(&env, "v1", "2026-12-24T00:00:00Z");
    assert_eq!(status, 201);
    let job_id = Uuid::parse_str(created["job_id"].as_str().unwrap()).unwrap();
    let token = token_from_response(&created);
    let sha = pemo_core::sha256_hex(b"hello");
    let body = json!({
        "name": "a.log", "content_base64": "aGVsbG8=", "size_bytes": 5, "sha256": sha
    });
    for method in ["POST", "GET"] {
        let path = if method == "POST" {
            format!("/v1/jobs/{job_id}/artifacts")
        } else {
            format!("/v1/jobs/{job_id}/artifacts/{}", Uuid::new_v4())
        };
        let (status, _) = http_json(
            env.addr,
            method,
            &path,
            None,
            if method == "POST" {
                Some(body.clone())
            } else {
                None
            },
        );
        assert_eq!(status, 401, "missing jwt {method}");
        let (status, _) = http_json(
            env.addr,
            method,
            &path,
            Some("bad-token"),
            if method == "POST" {
                Some(body.clone())
            } else {
                None
            },
        );
        assert_eq!(status, 401, "invalid jwt {method}");
    }
    let (status, saved) = http_json(
        env.addr,
        "POST",
        &format!("/v1/jobs/{job_id}/artifacts"),
        Some(&token),
        Some(body.clone()),
    );
    assert_eq!(status, 201);
    let artifact_id = saved["artifact_id"].as_str().unwrap().to_string();
    env.orch
        .db()
        .execute(
            "UPDATE core.jobs SET lease_expires_at = now() - interval '1 second' WHERE id=$1",
            &[&job_id],
        )
        .unwrap();
    let (status, response) = http_json(
        env.addr,
        "GET",
        &format!("/v1/jobs/{job_id}/artifacts/{artifact_id}"),
        Some(&token),
        None,
    );
    assert_eq!(status, 409, "{response}");
    assert_eq!(response["error"]["code"], "lease_lost");
    let (status, response) = http_json(
        env.addr,
        "POST",
        &format!("/v1/jobs/{job_id}/artifacts"),
        Some(&token),
        Some(body.clone()),
    );
    assert_eq!(status, 409, "{response}");
    assert_eq!(response["error"]["code"], "lease_lost");

    let env = TestEnv::start();
    let (status, created) = create_llm_docs(&env, "v1", "2026-12-24T00:00:00Z");
    assert_eq!(status, 201);
    let job_id = Uuid::parse_str(created["job_id"].as_str().unwrap()).unwrap();
    let token = token_from_response(&created);
    env.orch
        .db()
        .execute(
            "UPDATE core.jobs SET deadline_at = now() - interval '1 second' WHERE id=$1",
            &[&job_id],
        )
        .unwrap();
    let (status, response) = http_json(
        env.addr,
        "POST",
        &format!("/v1/jobs/{job_id}/artifacts"),
        Some(&token),
        Some(body),
    );
    assert_eq!(status, 409, "{response}");
    assert_eq!(response["error"]["code"], "deadline_exceeded");
    let job = fetch_job(&env, job_id);
    assert_eq!(job.status, "failed");
    let count: i64 = env
        .orch
        .db()
        .query_one(
            "SELECT count(*) FROM core.artifacts WHERE job_id=$1",
            &[&job_id],
        )
        .unwrap()
        .get(0);
    assert_eq!(count, 0);

    let env = TestEnv::start();
    let (status, created) = create_llm_docs(&env, "v1", "2026-12-24T00:00:00Z");
    assert_eq!(status, 201);
    let job_id = Uuid::parse_str(created["job_id"].as_str().unwrap()).unwrap();
    let token = token_from_response(&created);
    let content = vec![0_u8; 1_048_576];
    let body = json!({
        "name": "mib.bin",
        "content_base64": base64::engine::general_purpose::STANDARD.encode(&content),
        "size_bytes": content.len(),
        "sha256": pemo_core::sha256_hex(&content)
    });
    for i in 0..16 {
        let mut item = body.clone();
        item["name"] = json!(format!("mib-{i}.bin"));
        let (status, response) = http_json(
            env.addr,
            "POST",
            &format!("/v1/jobs/{job_id}/artifacts"),
            Some(&token),
            Some(item),
        );
        assert_eq!(status, 201, "artifact {i}: {response}");
    }
    let (status, response) = http_json(
        env.addr,
        "POST",
        &format!("/v1/jobs/{job_id}/artifacts"),
        Some(&token),
        Some(body),
    );
    assert_eq!(status, 422, "{response}");
    assert_eq!(response["error"]["code"], "artifact_too_large");
}

#[test]
fn retry_beyond_deadline_terminates_without_dispatch() {
    let _guard = serial();
    let env = TestEnv::start();
    let (status, created) = create_llm_docs(&env, "v1", "2026-12-24T00:00:00Z");
    assert_eq!(status, 201, "{created}");
    let job_id = Uuid::parse_str(created["job_id"].as_str().unwrap()).unwrap();
    let token = token_from_response(&created);
    env.orch
        .db()
        .execute(
            "UPDATE core.jobs SET deadline_at = now() + interval '1 second' WHERE id=$1",
            &[&job_id],
        )
        .unwrap();
    let (status, result) = http_json(
        env.addr,
        "POST",
        &format!("/v1/jobs/{job_id}/fail"),
        Some(&token),
        Some(json!({"code": "connector_timeout", "message": "boom", "retryable": true})),
    );
    assert_eq!(status, 200, "{result}");
    assert_eq!(result["status"], "failed", "{result}");
    assert_eq!(result["error"]["code"], "deadline_exceeded");
    let job = fetch_job(&env, job_id);
    assert_eq!(job.status, "failed");
    assert_eq!(job.error.unwrap()["code"], "deadline_exceeded");
    let (_, stats) = http_json(
        env.addr,
        "POST",
        "/v1/admin/reconcile",
        Some(TRIGGER_TOKEN),
        Some(json!({})),
    );
    assert_eq!(stats["dispatched"], 0);
    assert_eq!(env.executor.submission_count(), 1);
}

#[test]
fn retryable_fail_accepts_expired_lease_and_deschedules_old_pod() {
    let _guard = serial();
    let env = TestEnv::start();
    let (status, created) = create_llm_docs(&env, "v1", "2026-12-24T00:00:00Z");
    assert_eq!(status, 201);
    let job_id = Uuid::parse_str(created["job_id"].as_str().unwrap()).unwrap();
    let token = token_from_response(&created);
    env.orch
        .db()
        .execute(
            "UPDATE core.jobs SET lease_expires_at = now() - interval '1 second' WHERE id=$1",
            &[&job_id],
        )
        .unwrap();
    let (status, result) = http_json(
        env.addr,
        "POST",
        &format!("/v1/jobs/{job_id}/fail"),
        Some(&token),
        Some(json!({"code": "connector_timeout", "message": "late", "retryable": true})),
    );
    assert_eq!(status, 200, "{result}");
    assert_eq!(result["status"], "queued");
    let job = fetch_job(&env, job_id);
    assert_eq!(job.status, "queued");
    assert!(env
        .executor
        .descheduled()
        .iter()
        .any(|(id, _)| *id == job_id));

    let env = TestEnv::start();
    let (status, created) = create_llm_docs(&env, "v1", "2026-12-24T00:00:00Z");
    assert_eq!(status, 201);
    let job_id = Uuid::parse_str(created["job_id"].as_str().unwrap()).unwrap();
    let token = token_from_response(&created);
    env.orch
        .db()
        .execute(
            "UPDATE core.jobs SET lease_expires_at = now() - interval '1 second' WHERE id=$1",
            &[&job_id],
        )
        .unwrap();
    let (status, result) = http_json(
        env.addr,
        "POST",
        &format!("/v1/jobs/{job_id}/fail"),
        Some(&token),
        Some(json!({"code": "bad", "message": "late", "retryable": false})),
    );
    assert_eq!(status, 409, "{result}");
    assert_eq!(result["error"]["code"], "lease_lost");
}

#[test]
fn request_bodies_reject_unknown_fields_and_wrong_types() {
    let _guard = serial();
    let env = TestEnv::start();
    let (status, created) = create_llm_docs(&env, "v1", "2026-12-24T00:00:00Z");
    assert_eq!(status, 201);
    let job_id = Uuid::parse_str(created["job_id"].as_str().unwrap()).unwrap();
    let token = token_from_response(&created);
    for (path, body, auth) in [
        (
            format!("/v1/jobs/{job_id}/heartbeat"),
            json!({"bogus": true}),
            Some(token.as_str()),
        ),
        (
            format!("/v1/jobs/{job_id}/complete"),
            json!({"bogus": true}),
            Some(token.as_str()),
        ),
        (
            format!("/v1/jobs/{job_id}/complete"),
            json!({"result": "not-object"}),
            Some(token.as_str()),
        ),
        (
            format!("/v1/jobs/{job_id}/cancel"),
            json!({"reason": 5}),
            Some(TRIGGER_TOKEN),
        ),
        (
            format!("/v1/jobs/{job_id}/cancel"),
            json!({"bogus": true}),
            Some(TRIGGER_TOKEN),
        ),
        (
            "/v1/admin/reconcile".to_string(),
            json!({"bogus": true}),
            Some(TRIGGER_TOKEN),
        ),
        (
            "/v1/admin/reconcile".to_string(),
            json!({"now": 5}),
            Some(TRIGGER_TOKEN),
        ),
    ] {
        let (status, response) = http_json(env.addr, "POST", &path, auth, Some(body));
        assert_eq!(status, 400, "{path}: {response}");
        assert_eq!(response["error"]["code"], "invalid_input");
    }
    assert_eq!(fetch_job(&env, job_id).status, "running");
    assert_eq!(step_count(job_id), 0);
}

#[test]
fn artifact_limits_are_enforced_in_postgres() {
    let _guard = serial();
    let env = TestEnv::start();
    let (status, created) = create_llm_docs(&env, "v1", "2026-12-24T00:00:00Z");
    assert_eq!(status, 201);
    let job_id = Uuid::parse_str(created["job_id"].as_str().unwrap()).unwrap();
    let expires = Utc::now() + Duration::days(30);
    let sha = "a".repeat(64);
    let insert = |client: &mut postgres::Client,
                  size: usize,
                  stored: i32|
     -> Result<u64, postgres::Error> {
        let content = vec![0u8; size];
        client.execute(
            "INSERT INTO core.artifacts (id, job_id, name, content, size_bytes, sha256, expires_at) VALUES ($1,$2,$3,$4,$5,$6,$7)",
            &[&Uuid::new_v4(), &job_id, &"artifact.bin".to_string(), &content, &stored, &sha, &expires],
        )
    };
    let mut client = env.orch.db();
    // size_bytes must match octet_length(content)
    let mismatch = insert(&mut client, 3, 2);
    assert!(mismatch.is_err());
    let single_too_large = insert(&mut client, 1_048_577, 1_048_577);
    assert!(single_too_large.is_err());
    for _ in 0..16 {
        insert(&mut client, 1_048_576, 1_048_576).expect("1 MiB within per-job limit");
    }
    let over_job = insert(&mut client, 1, 1);
    assert!(over_job.is_err());
}

#[test]
fn runner_auth_and_lease_ownership_are_enforced() {
    let _guard = serial();
    let env = TestEnv::start();
    let (status, created) = create_llm_docs(&env, "v1", "2026-12-24T00:00:00Z");
    assert_eq!(status, 201);
    let job_id = Uuid::parse_str(created["job_id"].as_str().unwrap()).unwrap();
    let token = token_from_response(&created);
    let job = fetch_job(&env, job_id);
    let wrong_claims = pemo_core::Claims {
        iss: "pemo-orchestrator".into(),
        sub: "runner-wrong-a1".into(),
        job_id: Uuid::new_v4().to_string(),
        recipe: job.recipe.clone(),
        target: job.target.clone(),
        exp: (Utc::now() + Duration::hours(1)).timestamp() as u64,
    };
    let wrong_job = pemo_core::mint_jwt(SECRET, &wrong_claims).unwrap();
    let (status, body) = http_json(
        env.addr,
        "GET",
        &format!("/v1/jobs/{job_id}"),
        Some(&wrong_job),
        None,
    );
    assert_eq!(status, 403, "{body}");
    let (status, _) = http_json(env.addr, "GET", &format!("/v1/jobs/{job_id}"), None, None);
    assert_eq!(status, 401);
    let (status, _) = http_json(
        env.addr,
        "GET",
        &format!("/v1/jobs/{job_id}"),
        Some("not-a-jwt"),
        None,
    );
    assert_eq!(status, 401);
    let wrong_sub = mint_runner_token(&job, "runner-other-a1");
    let (status, body) = http_json(
        env.addr,
        "POST",
        &format!("/v1/jobs/{job_id}/heartbeat"),
        Some(&wrong_sub),
        Some(json!({})),
    );
    assert_eq!(status, 409, "{body}");
    assert_eq!(body["error"]["code"], "lease_lost");
    let (status, _) = http_json(
        env.addr,
        "POST",
        &format!("/v1/jobs/{job_id}/heartbeat"),
        Some(&token),
        Some(json!({})),
    );
    assert_eq!(status, 200);
    let _ = OrchestratorConfig::default();
}
