mod common;

use chrono::{Duration, Utc};
use common::*;
use pemo_orchestrator::executor::ExecutorError;
use pemo_orchestrator::service::OrchestratorConfig;
use serde_json::{json, Value};
use uuid::Uuid;

fn space_target() -> Value {
    json!({"type":"space","key":"DOCS"})
}

fn java_target() -> Value {
    json!({"type":"repository","key":"102","service":"payments-api"})
}

fn job_uuid(value: &Value) -> Uuid {
    Uuid::parse_str(value["job_id"].as_str().expect("job_id")).expect("uuid")
}

#[test]
fn config_validation_and_env_overrides() {
    let mut config = OrchestratorConfig::default();
    let defaults = config.clone();
    config
        .apply_env_lookup(|key| match key {
            "PEMO_MAX_ACTIVE_JOBS" => Some("3".into()),
            "PEMO_MAX_ACTIVE_PER_RECIPE" => Some("2".into()),
            "PEMO_RETRY_BACKOFF_MS" => Some("1000, 5000, 9000".into()),
            "PEMO_MAX_ATTEMPTS" => Some("5".into()),
            _ => None,
        })
        .expect("valid overrides");
    assert_eq!(config.max_active_jobs, 3);
    assert_eq!(config.max_active_per_recipe, 2);
    assert_eq!(config.backoff_ms, vec![1000, 5000, 9000]);
    assert_eq!(config.max_attempts, 5);
    assert_eq!(orchestrator_defaults(&defaults).0, 8);
    assert_eq!(orchestrator_defaults(&defaults).1, 4);
    assert_eq!(defaults.backoff_ms, vec![2000, 10000, 30000]);

    let valid = config.clone();
    for (key, value) in [
        ("PEMO_MAX_ACTIVE_JOBS", "0"),
        ("PEMO_MAX_ACTIVE_JOBS", "abc"),
        ("PEMO_MAX_ACTIVE_PER_RECIPE", "0"),
        ("PEMO_RETRY_BACKOFF_MS", ""),
        ("PEMO_RETRY_BACKOFF_MS", "1000,0"),
        ("PEMO_RETRY_BACKOFF_MS", "1000,,2000"),
        ("PEMO_RETRY_BACKOFF_MS", "400000"),
        ("PEMO_MAX_ATTEMPTS", "0"),
        ("PEMO_MAX_ATTEMPTS", "11"),
    ] {
        let mut candidate = config.clone();
        let result = candidate.apply_env_lookup(|k| (k == key).then(|| value.to_string()));
        assert!(result.is_err(), "{key}={value} must be rejected");
        assert_eq!(candidate.max_active_jobs, valid.max_active_jobs);
        assert_eq!(candidate.max_active_per_recipe, valid.max_active_per_recipe);
        assert_eq!(candidate.backoff_ms, valid.backoff_ms);
        assert_eq!(candidate.max_attempts, valid.max_attempts);
    }
    let bad_lease = OrchestratorConfig {
        lease_seconds: 10,
        heartbeat_seconds: 10,
        ..Default::default()
    };
    assert!(bad_lease.validate().is_err());
    let valid_lease = OrchestratorConfig {
        lease_seconds: 10,
        heartbeat_seconds: 1,
        ..Default::default()
    };
    assert!(valid_lease.validate().is_ok());
}

fn orchestrator_defaults(config: &OrchestratorConfig) -> (u64, u64) {
    (config.max_active_jobs, config.max_active_per_recipe)
}

#[test]
fn quota_admission_rejection_and_duplicate_under_full_quota() {
    let _guard = serial();
    let config = OrchestratorConfig {
        max_active_jobs: 1,
        ..Default::default()
    };
    let env = TestEnv::start_with(config);
    let (status, first) = create_job(
        &env,
        trigger_body(
            "llm-docs",
            llm_docs_target(),
            "quota-v1",
            "2026-12-24T00:00:00Z",
        ),
    );
    assert_eq!(status, 201, "{first}");
    let first_id = first["job_id"].as_str().unwrap().to_string();
    assert_eq!(job_count(), 1);

    // Quota full: different recipe/target admission rejected with typed retryable error.
    let (status, rejected) = create_job(
        &env,
        trigger_body(
            "java-fix",
            java_target(),
            "quota-java-v1",
            "2026-12-24T00:00:05Z",
        ),
    );
    assert_eq!(status, 429, "{rejected}");
    assert_eq!(rejected["error"]["code"], "active_job_quota_exceeded");
    assert_eq!(rejected["error"]["retryable"], true);
    assert_eq!(job_count(), 1);
    assert_eq!(env.executor.submission_count(), 1);

    // Duplicate trigger of the accepted job while quota is full returns the existing job.
    let (status, duplicate) = create_job(
        &env,
        trigger_body(
            "llm-docs",
            llm_docs_target(),
            "quota-v1",
            "2026-12-24T00:00:00Z",
        ),
    );
    assert_eq!(status, 200, "{duplicate}");
    assert_eq!(duplicate["deduped"], true);
    assert_eq!(duplicate["job_id"], first_id.as_str());
    assert_eq!(job_count(), 1);
    assert_eq!(env.executor.submission_count(), 1);

    // Per-recipe quota: a synthetic active llm-docs job on another target fills the recipe quota.
    let config = OrchestratorConfig {
        max_active_jobs: 5,
        max_active_per_recipe: 1,
        ..Default::default()
    };
    let env = TestEnv::start_with(config);
    let mut client = db_client();
    let synthetic = Uuid::new_v4();
    client
        .execute(
            "INSERT INTO core.jobs (id, recipe, target_type, target_key, target, input_version, observed_at, source, status, attempt, max_attempts, image, limits, budget, trace_id, executor, deadline_at) \
             VALUES ($1,'llm-docs','repository','repository:102',$2,'syn','2026-12-24T00:00:00Z','manual','running',1,3,'img','{\"cpu\":\"1\",\"memory\":\"2Gi\"}'::jsonb,'{\"max_turns\":12,\"max_tokens\":200000,\"max_cost_usd\":2.0,\"deadline_sec\":900}'::jsonb,'syn-trace','local',now()+interval '1 hour')",
            &[&synthetic, &json!({"type":"repository","key":"102","service":"payments-api"})],
        )
        .unwrap();
    let (status, rejected) = create_job(
        &env,
        trigger_body(
            "llm-docs",
            llm_docs_target(),
            "quota-recipe-v1",
            "2026-12-24T00:00:10Z",
        ),
    );
    assert_eq!(status, 429, "{rejected}");
    assert_eq!(rejected["error"]["code"], "active_job_quota_exceeded");
    assert_eq!(job_count(), 1);
}

#[test]
fn retry_backoff_respected_capped_and_no_infinite_retry() {
    let _guard = serial();
    let env = TestEnv::start();
    let (status, created) = create_job(
        &env,
        trigger_body(
            "llm-docs",
            llm_docs_target(),
            "retry-v1",
            "2026-12-24T00:00:00Z",
        ),
    );
    assert_eq!(status, 201, "{created}");
    let job_id = job_uuid(&created);
    let token = token_from_response(&created);

    // First retryable failure: queued for the first backoff entry (2s).
    let (status, failed) = http_json(
        env.addr,
        "POST",
        &format!("/v1/jobs/{job_id}/fail"),
        Some(&token),
        Some(
            json!({"code":"upstream_unavailable","message":"down","retryable":true,"retry_after_ms":0}),
        ),
    );
    assert_eq!(status, 200, "{failed}");
    assert_eq!(failed["status"], "queued");
    assert_eq!(failed["retry_in_ms"], 2000);
    let base = client_scalar_next_attempt(job_id);

    // Too early: reconcile before next_attempt_at does not dispatch.
    let early =
        (base - Duration::milliseconds(1500)).to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    let (status, stats) = http_json(
        env.addr,
        "POST",
        "/v1/admin/reconcile",
        Some(TRIGGER_TOKEN),
        Some(json!({"now": early})),
    );
    assert_eq!(status, 200, "{stats}");
    assert_eq!(stats["dispatched"], 0, "{stats}");
    assert_eq!(env.executor.submission_count(), 1);

    // At/after backoff: dispatches attempt 2.
    let due =
        (base + Duration::milliseconds(200)).to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    let (status, stats) = http_json(
        env.addr,
        "POST",
        "/v1/admin/reconcile",
        Some(TRIGGER_TOKEN),
        Some(json!({"now": due})),
    );
    assert_eq!(status, 200, "{stats}");
    assert_eq!(stats["dispatched"], 1, "{stats}");
    assert_eq!(env.executor.submission_count(), 2);
    let job = fetch_job(&env, job_id);
    assert_eq!(job.status, "running");
    assert_eq!(job.attempt, 2);
    let token2 = mint_runner_token(&job, job.lease_owner.as_deref().unwrap());

    // Second failure uses the second backoff entry (10s).
    let (status, failed) = http_json(
        env.addr,
        "POST",
        &format!("/v1/jobs/{job_id}/fail"),
        Some(&token2),
        Some(
            json!({"code":"upstream_unavailable","message":"down again","retryable":true,"retry_after_ms":0}),
        ),
    );
    assert_eq!(status, 200, "{failed}");
    assert_eq!(failed["status"], "queued");
    assert_eq!(failed["retry_in_ms"], 10000);
    let target = client_scalar_next_attempt(job_id);
    let premature =
        (target - Duration::seconds(2)).to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    let (_, stats) = http_json(
        env.addr,
        "POST",
        "/v1/admin/reconcile",
        Some(TRIGGER_TOKEN),
        Some(json!({"now": premature})),
    );
    assert_eq!(stats["dispatched"], 0, "{stats}");
    let after =
        (target + Duration::milliseconds(100)).to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    let (_, stats) = http_json(
        env.addr,
        "POST",
        "/v1/admin/reconcile",
        Some(TRIGGER_TOKEN),
        Some(json!({"now": after})),
    );
    assert_eq!(stats["dispatched"], 1, "{stats}");
    let job = fetch_job(&env, job_id);
    assert_eq!(job.attempt, 3);
    let token3 = mint_runner_token(&job, job.lease_owner.as_deref().unwrap());

    // Third failure reaches max attempts and terminates; no further dispatch.
    let (status, failed) = http_json(
        env.addr,
        "POST",
        &format!("/v1/jobs/{job_id}/fail"),
        Some(&token3),
        Some(
            json!({"code":"upstream_unavailable","message":"still down","retryable":true,"retry_after_ms":0}),
        ),
    );
    assert_eq!(status, 200, "{failed}");
    assert_eq!(failed["status"], "failed", "{failed}");
    assert_eq!(failed["retry_in_ms"], 0);
    let job = fetch_job(&env, job_id);
    assert_eq!(job.status, "failed");
    assert_eq!(job.attempt, 3);
    let (_, stats) = http_json(
        env.addr,
        "POST",
        "/v1/admin/reconcile",
        Some(TRIGGER_TOKEN),
        Some(json!({"now": "2099-01-01T00:00:00Z"})),
    );
    assert_eq!(stats["dispatched"], 0, "{stats}");
    assert_eq!(env.executor.submission_count(), 3);

    // Lease expiry is retried with backoff and recorded in metrics.
    let (status, created) = create_job(
        &env,
        trigger_body(
            "llm-docs",
            llm_docs_target(),
            "retry-v2",
            "2026-12-24T00:01:00Z",
        ),
    );
    assert_eq!(status, 201, "{created}");
    let leased_id = job_uuid(&created);
    let mut client = db_client();
    client
        .execute(
            "UPDATE core.jobs SET lease_expires_at = now() - interval '1 second' WHERE id=$1",
            &[&leased_id],
        )
        .unwrap();
    let future =
        (Utc::now() + Duration::seconds(5)).to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    let (_, stats) = http_json(
        env.addr,
        "POST",
        "/v1/admin/reconcile",
        Some(TRIGGER_TOKEN),
        Some(json!({"now": future})),
    );
    assert_eq!(stats["expired_leases"], 1, "{stats}");
    assert_eq!(stats["retries_queued"], 1, "{stats}");
    let (status, metrics) = http_text(env.addr, "GET", "/metrics", Some(TRIGGER_TOKEN));
    assert_eq!(status, 200);
    assert!(metrics.contains("pemo_leases_expired_total 1"), "{metrics}");
    assert!(metrics.contains("pemo_retries_total 3"), "{metrics}");
}

fn client_scalar_next_attempt(job_id: Uuid) -> chrono::DateTime<Utc> {
    let mut client = db_client();
    let row = client
        .query_one(
            "SELECT next_attempt_at FROM core.jobs WHERE id=$1",
            &[&job_id],
        )
        .unwrap();
    row.get(0)
}

fn http_text(
    addr: std::net::SocketAddr,
    method: &str,
    path: &str,
    token: Option<&str>,
) -> (u16, String) {
    use std::io::{Read, Write};
    use std::net::TcpStream;
    let mut stream = TcpStream::connect(addr).expect("connect");
    let mut req = format!("{method} {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n");
    if let Some(token) = token {
        req.push_str(&format!("Authorization: Bearer {token}\r\n"));
    }
    req.push_str("\r\n");
    stream.write_all(req.as_bytes()).unwrap();
    let mut raw = String::new();
    stream.read_to_string(&mut raw).unwrap();
    let (head, body) = raw.split_once("\r\n\r\n").unwrap_or((&raw, ""));
    let status = head
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    (status, body.to_string())
}

#[test]
fn dashboard_and_metrics_are_read_only_and_cover_all_states() {
    let _guard = serial();
    let env = TestEnv::start();
    // Succeeded job.
    let (status, created) = create_job(
        &env,
        trigger_body(
            "llm-docs",
            llm_docs_target(),
            "dash-v1",
            "2026-12-24T00:00:00Z",
        ),
    );
    assert_eq!(status, 201);
    let succeeded_id = job_uuid(&created);
    let succeeded_token = token_from_response(&created);
    let (status, _) = http_json(
        env.addr,
        "POST",
        &format!("/v1/jobs/{succeeded_id}/complete"),
        Some(&succeeded_token),
        Some(json!({})),
    );
    assert_eq!(status, 200);
    // Insert an action row for dashboard visibility.
    let mut client = db_client();
    let trace_id: String = client
        .query_one(
            "SELECT trace_id FROM core.jobs WHERE id=$1",
            &[&succeeded_id],
        )
        .unwrap()
        .get(0);
    client
        .execute(
            "INSERT INTO core.actions (action_id, connector, operation, idempotency_key, request_hash, target, job_id, sub, external_id, status, request_json, response_json, duration_ms, trace_id) \
             VALUES ($1,'gitlab','create_merge_request','dash-key','hash',$2,$3,'runner-dash','1','succeeded','{}'::jsonb,'{}'::jsonb,12,$4)",
            &[&Uuid::new_v4(), &json!({"type":"repository","key":"101"}), &succeeded_id, &trace_id],
        )
        .unwrap();

    // Cancelled job.
    let (status, created) = create_job(
        &env,
        trigger_body("java-fix", java_target(), "dash-v1", "2026-12-24T00:00:10Z"),
    );
    assert_eq!(status, 201);
    let cancelled_id = job_uuid(&created);
    let (status, _) = http_json(
        env.addr,
        "POST",
        &format!("/v1/jobs/{cancelled_id}/cancel"),
        Some(TRIGGER_TOKEN),
        Some(json!({"reason":"operator"})),
    );
    assert_eq!(status, 200);

    // Failed job.
    let (status, created) = create_job(
        &env,
        trigger_body(
            "confluence-rag",
            space_target(),
            "dash-v1",
            "2026-12-24T00:00:20Z",
        ),
    );
    assert_eq!(status, 201);
    let failed_id = job_uuid(&created);
    let failed_token = token_from_response(&created);
    let (status, _) = http_json(
        env.addr,
        "POST",
        &format!("/v1/jobs/{failed_id}/fail"),
        Some(&failed_token),
        Some(
            json!({"code":"verification_failed","message":"bad","retryable":false,"retry_after_ms":0}),
        ),
    );
    assert_eq!(status, 200);

    // Queued job: dispatch failure with retryable error leaves it queued.
    env.executor.fail_next(ExecutorError::retryable(
        "kubernetes_unavailable",
        "api timeout",
    ));
    let (status, queued_response) = create_job(
        &env,
        trigger_body(
            "confluence-rag",
            space_target(),
            "dash-v2",
            "2026-12-24T00:00:30Z",
        ),
    );
    assert_eq!(status, 503, "{queued_response}");
    let queued_id: Uuid = client
        .query_one(
            "SELECT id FROM core.jobs WHERE status='queued' ORDER BY created_at DESC LIMIT 1",
            &[],
        )
        .unwrap()
        .get(0);

    // Running job.
    let (status, created) = create_job(
        &env,
        trigger_body("java-fix", java_target(), "dash-v2", "2026-12-24T00:00:40Z"),
    );
    assert_eq!(status, 201);
    let running_id = job_uuid(&created);

    let before_jobs = job_count();
    let (status, dashboard) =
        http_json(env.addr, "GET", "/v1/dashboard", Some(TRIGGER_TOKEN), None);
    assert_eq!(status, 200, "{dashboard}");
    for state in ["queued", "running", "succeeded", "failed", "cancelled"] {
        assert_eq!(
            dashboard["jobs_by_status"][state], 1,
            "{state}: {dashboard}"
        );
    }
    assert_eq!(dashboard["active_leases"], 1, "{dashboard}");
    let recent = dashboard["recent_jobs"].as_array().unwrap();
    assert!(recent.len() >= 5, "recent jobs {}", recent.len());
    let by_id = |id: Uuid| -> &Value {
        recent
            .iter()
            .find(|job| job["id"] == id.to_string())
            .expect("job in dashboard")
    };
    assert_eq!(by_id(succeeded_id)["status"], "succeeded");
    assert_eq!(by_id(cancelled_id)["status"], "cancelled");
    assert_eq!(by_id(failed_id)["status"], "failed");
    assert_eq!(by_id(queued_id)["status"], "queued");
    assert_eq!(by_id(running_id)["status"], "running");
    assert_eq!(by_id(succeeded_id)["steps_count"], 0);
    let actions = by_id(succeeded_id)["actions"].as_array().unwrap();
    assert_eq!(actions.len(), 1, "{actions:?}");
    assert_eq!(actions[0]["idempotency_key"], "dash-key");
    assert_eq!(actions[0]["external_id"], "1");
    for id in [succeeded_id, cancelled_id, failed_id, queued_id, running_id] {
        let job = by_id(id);
        assert!(job["trace_id"]
            .as_str()
            .map(|s| !s.is_empty())
            .unwrap_or(false));
        assert!(job["usage"].is_object());
        assert!(job["created_at"].is_string());
        assert!(job["recipe"].is_string());
    }
    assert_eq!(by_id(succeeded_id)["trace_id"], trace_id);
    let dashboard_text = dashboard.to_string();
    for forbidden in [
        "job_token",
        "Bearer",
        "pemo-dev-secret",
        "pemo-fixture-token",
        "password",
    ] {
        assert!(
            !dashboard_text.contains(forbidden),
            "dashboard leaks {forbidden}"
        );
    }

    // Read-only: second read changes no job/action/dashboard values.
    let (_, dashboard2) = http_json(env.addr, "GET", "/v1/dashboard", Some(TRIGGER_TOKEN), None);
    assert_eq!(dashboard2["jobs_by_status"], dashboard["jobs_by_status"]);
    assert_eq!(job_count(), before_jobs);
    assert_eq!(
        dashboard2["recent_jobs"].as_array().unwrap().len(),
        recent.len()
    );

    // Metrics text and auth.
    let (status, metrics) = http_text(env.addr, "GET", "/metrics", Some(TRIGGER_TOKEN));
    assert_eq!(status, 200);
    for marker in [
        "pemo_jobs_current{status=\"queued\"} 1",
        "pemo_jobs_current{status=\"running\"} 1",
        "pemo_jobs_current{status=\"succeeded\"} 1",
        "pemo_jobs_current{status=\"failed\"} 1",
        "pemo_jobs_current{status=\"cancelled\"} 1",
        "pemo_lease_active 1",
        "pemo_jobs_created_total",
        "pemo_dispatch_total",
        "pemo_dispatch_duration_ms_p95",
        "pemo_retries_total",
        "pemo_failures_total{code=\"verification_failed\"} 1",
        "pemo_cancellations_total 1",
        "pemo_cleanup_total",
        "pemo_leases_expired_total",
        "pemo_quota_rejections_total",
    ] {
        assert!(metrics.contains(marker), "missing {marker} in:\n{metrics}");
    }
    let (status, body) = http_json(env.addr, "GET", "/metrics", None, None);
    assert_eq!(status, 401, "{body}");
    let (status, body) = http_json(env.addr, "GET", "/v1/dashboard", None, None);
    assert_eq!(status, 401, "{body}");
    let (status, body) = http_json(
        env.addr,
        "POST",
        "/metrics",
        Some(TRIGGER_TOKEN),
        Some(json!({})),
    );
    assert_eq!(status, 405, "{body}");
}

#[test]
fn cleanup_metric_reflects_ttl_cleanup() {
    let _guard = serial();
    let env = TestEnv::start();
    let (status, created) = create_job(
        &env,
        trigger_body(
            "llm-docs",
            llm_docs_target(),
            "cleanup-v1",
            "2026-12-24T00:00:00Z",
        ),
    );
    assert_eq!(status, 201);
    let job_id = job_uuid(&created);
    let token = token_from_response(&created);
    let (status, _) = http_json(
        env.addr,
        "POST",
        &format!("/v1/jobs/{job_id}/complete"),
        Some(&token),
        Some(json!({})),
    );
    assert_eq!(status, 200);
    let future =
        (Utc::now() + Duration::seconds(700)).to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    let (status, stats) = http_json(
        env.addr,
        "POST",
        "/v1/admin/reconcile",
        Some(TRIGGER_TOKEN),
        Some(json!({"now": future})),
    );
    assert_eq!(status, 200, "{stats}");
    assert_eq!(stats["cleaned"], 1, "{stats}");
    let (status, metrics) = http_text(env.addr, "GET", "/metrics", Some(TRIGGER_TOKEN));
    assert_eq!(status, 200);
    assert!(metrics.contains("pemo_cleanup_total 1"), "{metrics}");
    assert_eq!(job_count(), 1);
}

#[test]
fn dashboard_exposes_check_identity_for_completed_and_failed_jobs() {
    let _guard = serial();
    let env = TestEnv::start();
    let (status, created) = create_job(
        &env,
        trigger_body(
            "llm-docs",
            llm_docs_target(),
            "check-dash-v1",
            "2026-12-24T00:00:00Z",
        ),
    );
    assert_eq!(status, 201);
    let succeeded_id = job_uuid(&created);
    let succeeded_token = token_from_response(&created);
    let (status, body) = http_json(
        env.addr,
        "POST",
        &format!("/v1/jobs/{succeeded_id}/complete"),
        Some(&succeeded_token),
        Some(json!({})),
    );
    assert_eq!(status, 200, "{body}");

    let (status, created) = create_job(
        &env,
        trigger_body(
            "java-fix",
            java_target(),
            "check-dash-v2",
            "2026-12-24T00:00:10Z",
        ),
    );
    assert_eq!(status, 201);
    let failed_id = job_uuid(&created);
    let failed_token = token_from_response(&created);
    let (status, body) = http_json(
        env.addr,
        "POST",
        &format!("/v1/jobs/{failed_id}/fail"),
        Some(&failed_token),
        Some(
            json!({"code":"verification_failed","message":"check failed","retryable":false,"retry_after_ms":0}),
        ),
    );
    assert_eq!(status, 200, "{body}");

    let mut client = db_client();
    for (job_id, passed, exit_code, log) in [
        (succeeded_id, true, 0, "artifact-ok"),
        (failed_id, false, 1, "artifact-fail"),
    ] {
        client
            .execute(
                "INSERT INTO core.job_steps (job_id, seq, name, input_hash, output, output_hash, usage, artifact_refs, created_at) \
                 VALUES ($1, 3, 'verify', 'input-hash', $2, 'output-hash', '{}'::jsonb, '[]'::jsonb, now())",
                &[&job_id, &json!({
                    "passed": passed,
                    "check_name": "docs_check",
                    "exit_code": exit_code,
                    "log_artifact": log,
                    "files": []
                })],
            )
            .unwrap();
    }
    let trace_id: String = client
        .query_one(
            "SELECT trace_id FROM core.jobs WHERE id=$1",
            &[&succeeded_id],
        )
        .unwrap()
        .get(0);
    let (status, dashboard) =
        http_json(env.addr, "GET", "/v1/dashboard", Some(TRIGGER_TOKEN), None);
    assert_eq!(status, 200, "{dashboard}");
    let recent = dashboard["recent_jobs"].as_array().unwrap();
    let succeeded = recent
        .iter()
        .find(|job| job["id"] == succeeded_id.to_string())
        .expect("succeeded job visible");
    assert_eq!(succeeded["trace_id"], trace_id);
    assert!(succeeded["usage"].is_object());
    let checks = succeeded["checks"].as_array().unwrap();
    assert_eq!(checks.len(), 1, "{checks:?}");
    assert_eq!(checks[0]["step"], "verify");
    assert_eq!(checks[0]["check_name"], "docs_check");
    assert_eq!(checks[0]["passed"], true);
    assert_eq!(checks[0]["exit_code"], 0);
    assert_eq!(checks[0]["log_artifact"], "artifact-ok");
    let failed = recent
        .iter()
        .find(|job| job["id"] == failed_id.to_string())
        .expect("failed job visible");
    assert_eq!(failed["status"], "failed");
    assert!(failed["trace_id"]
        .as_str()
        .map(|s| !s.is_empty())
        .unwrap_or(false));
    let checks = failed["checks"].as_array().unwrap();
    assert_eq!(checks[0]["check_name"], "docs_check");
    assert_eq!(checks[0]["passed"], false);
    assert_eq!(checks[0]["exit_code"], 1);
    assert!(!dashboard.to_string().contains("pemo-dev-secret"));
}
