mod support;

use base64::Engine as _;
use pemo_connector_sdk::http::{self, Request};
use pemo_runner::run_recipe;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use support::*;

const MOVED_APP: &str = "def total(prices: list[int]) -> int:\n    \"\"\"Return the sum of prices.\"\"\"\n    return sum(prices)\n# advanced on main\n";
const CRASH_MOVED_APP: &str = "def total(prices: list[int]) -> int:\n    \"\"\"Return the sum of prices.\"\"\"\n    return sum(prices)\n# crash advanced on main\n";

fn telemetry_path(tag: &str) -> PathBuf {
    std::env::temp_dir().join(format!(
        "pemo-runner-p1-llmdocs-{tag}-{}.jsonl",
        uuid::Uuid::new_v4().simple()
    ))
}

fn read_telemetry(path: &Path) -> (Vec<Value>, BTreeMap<String, f64>) {
    let text = std::fs::read_to_string(path).unwrap_or_default();
    let mut spans = Vec::new();
    let mut metrics = BTreeMap::new();
    for line in text.lines() {
        let value: Value = serde_json::from_str(line).expect("telemetry json line");
        match value["kind"].as_str() {
            Some("span") => spans.push(value["span"].clone()),
            Some("metric") => {
                let name = value["name"].as_str().expect("metric name").to_string();
                metrics.insert(name, value["value"].as_f64().expect("metric value"));
            }
            _ => {}
        }
    }
    (spans, metrics)
}

fn saved_step_names(stack: &TestStack, job_id: &str) -> Vec<String> {
    stack.trace(job_id)["steps"]
        .as_array()
        .map(|steps| {
            steps
                .iter()
                .filter_map(|step| step["name"].as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

fn dashboard(stack: &TestStack) -> Value {
    let response = http::request(
        "GET",
        &format!("http://{}/v1/dashboard", stack.orch_addr),
        &[("Authorization".into(), format!("Bearer {TRIGGER_TOKEN}"))],
        None,
        Duration::from_secs(5),
    )
    .expect("dashboard http");
    assert_eq!(
        response.status,
        200,
        "{}",
        String::from_utf8_lossy(&response.body)
    );
    serde_json::from_slice(&response.body).expect("dashboard json")
}

fn dashboard_job<'a>(dashboard: &'a Value, job_id: &str) -> &'a Value {
    dashboard["recent_jobs"]
        .as_array()
        .expect("recent_jobs")
        .iter()
        .find(|job| job["id"] == job_id)
        .expect("job in dashboard")
}

fn mock_commit(addr: SocketAddr, branch: &str, path: &str, content: &str) -> String {
    let body = json!({
        "branch": branch,
        "commit_message": format!("advance {branch} via {path}"),
        "actions": [{"action": "update", "file_path": path, "content": content}]
    });
    let response = http::request_with_host(
        "POST",
        &format!("http://{addr}/api/v4/projects/101/repository/commits"),
        Some("mock-gitlab"),
        &[
            ("Authorization".into(), format!("Bearer {FIXTURE_TOKEN}")),
            ("PRIVATE-TOKEN".into(), FIXTURE_TOKEN.into()),
            ("Content-Type".into(), "application/json".into()),
        ],
        Some(&serde_json::to_vec(&body).unwrap()),
        Duration::from_secs(5),
    )
    .expect("mock commit request");
    assert_eq!(
        response.status,
        201,
        "mock commit failed: {}",
        String::from_utf8_lossy(&response.body)
    );
    let value: Value = serde_json::from_slice(&response.body).expect("commit json");
    value["id"].as_str().expect("commit id").to_string()
}

fn mock_branch(addr: SocketAddr, branch: &str) -> Value {
    let response = http::request_with_host(
        "GET",
        &format!(
            "http://{addr}/api/v4/projects/101/repository/branches/{}",
            branch.replace('/', "%2F")
        ),
        Some("mock-gitlab"),
        &[
            ("Authorization".into(), format!("Bearer {FIXTURE_TOKEN}")),
            ("PRIVATE-TOKEN".into(), FIXTURE_TOKEN.into()),
        ],
        None,
        Duration::from_secs(5),
    )
    .expect("mock branch request");
    assert_eq!(
        response.status,
        200,
        "{}",
        String::from_utf8_lossy(&response.body)
    );
    serde_json::from_slice(&response.body).expect("branch json")
}

fn mock_file(addr: SocketAddr, ref_name: &str, path_encoded: &str) -> String {
    let response = http::request_with_host(
        "GET",
        &format!(
            "http://{addr}/api/v4/projects/101/repository/files/{path_encoded}?ref={ref_name}"
        ),
        Some("mock-gitlab"),
        &[
            ("Authorization".into(), format!("Bearer {FIXTURE_TOKEN}")),
            ("PRIVATE-TOKEN".into(), FIXTURE_TOKEN.into()),
        ],
        None,
        Duration::from_secs(5),
    )
    .expect("mock file request");
    assert_eq!(
        response.status,
        200,
        "{}",
        String::from_utf8_lossy(&response.body)
    );
    let value: Value = serde_json::from_slice(&response.body).expect("file json");
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(value["content"].as_str().expect("file content"))
        .expect("base64");
    String::from_utf8(bytes).expect("utf8 file")
}

fn reconcile_at(stack: &TestStack, now: chrono::DateTime<chrono::Utc>) -> Value {
    let response = http::request(
        "POST",
        &format!("http://{}/v1/admin/reconcile", stack.orch_addr),
        &[("Authorization".into(), format!("Bearer {TRIGGER_TOKEN}"))],
        Some(&serde_json::to_vec(&json!({"now": now.to_rfc3339()})).unwrap()),
        Duration::from_secs(5),
    )
    .expect("admin reconcile");
    assert_eq!(
        response.status,
        200,
        "{}",
        String::from_utf8_lossy(&response.body)
    );
    serde_json::from_slice(&response.body).expect("reconcile json")
}

fn fixture_file(path: &str) -> String {
    std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/llm-docs")
            .join(path),
    )
    .expect("fixture file")
}

#[test]
fn provider_outage_is_safe_visible_and_resumable_with_full_identity() {
    let _guard = serial();
    let stack = TestStack::start();
    stack.llm_control.fail_next();
    let (job_id, token) = stack.create_job("llm-docs", "input-p1-outage", None);
    let trace_id = stack.trace(&job_id)["trace_id"]
        .as_str()
        .unwrap()
        .to_string();
    let workspace = temp_workspace("p1-outage");
    let telemetry_file = telemetry_path("outage");
    let mut config = stack.engine_config(&job_id, &token, &workspace);
    config.telemetry_file = Some(telemetry_file.display().to_string());
    let err = run_recipe(&llm_docs_recipe(), config).expect_err("provider outage stops pipeline");
    assert_eq!(err.code, "upstream_unavailable", "{err}");
    assert!(err.retryable);
    let row = job_row(&job_id);
    assert_eq!(row["status"], "queued", "{row}");
    assert_eq!(row["error"]["code"], "upstream_unavailable", "{row}");
    assert_eq!(row["usage"]["tokens"], 0, "{row}");
    assert_eq!(row["usage"]["cost_usd"], 0.0, "{row}");
    assert_eq!(saved_step_names(&stack, &job_id), vec!["analyze"]);
    assert_eq!(stack.all_mrs(101).len(), 0);
    let (branch_status, _) =
        stack.gitlab_get("/api/v4/projects/101/repository/branches/pemo%2Fllm-docs-input-p1");
    assert_eq!(branch_status, 404, "no branch created on provider outage");

    let (spans, metrics) = read_telemetry(&telemetry_file);
    assert_eq!(
        metrics["runner_llm_calls_total{model=\"pemo-chat\",outcome=\"error\"}"],
        1.0
    );
    assert!(
        metrics
            .get("runner_llm_calls_total{model=\"pemo-chat\",outcome=\"success\"}")
            .copied()
            .unwrap_or(0.0)
            == 0.0
    );
    assert!(
        metrics
            .get("runner_llm_tokens_total{type=\"total\"}")
            .copied()
            .unwrap_or(0.0)
            == 0.0
    );
    assert!(
        metrics
            .get("runner_llm_cost_usd_total")
            .copied()
            .unwrap_or(0.0)
            == 0.0
    );
    assert_eq!(
        metrics["runner_budget_remaining{resource=\"tokens\"}"],
        40000.0
    );
    assert_eq!(
        metrics["runner_budget_remaining{resource=\"cost_usd\"}"],
        1.0
    );
    assert!(metrics["runner_budget_remaining{resource=\"turns\"}"] >= 3.0);
    let job_span = spans
        .iter()
        .find(|span| span["name"] == "runner.job")
        .unwrap();
    assert_eq!(job_span["trace_id"], trace_id.as_str());
    assert_eq!(job_span["attributes"]["outcome"], "error");
    assert_eq!(job_span["attributes"]["error.code"], "upstream_unavailable");
    assert_eq!(job_span["attributes"]["error.retryable"], true);
    let step_span = spans
        .iter()
        .find(|span| span["name"] == "runner.step" && span["attributes"]["outcome"] == "error")
        .expect("generate error span");
    assert_eq!(step_span["trace_id"], trace_id.as_str());
    assert_eq!(step_span["attributes"]["step.name"], "generate");
    assert_eq!(
        step_span["attributes"]["error.code"],
        "upstream_unavailable"
    );
    assert_eq!(step_span["attributes"]["error.retryable"], true);

    let board = dashboard(&stack);
    let job_view = dashboard_job(&board, &job_id);
    assert_eq!(job_view["status"], "queued");
    assert_eq!(job_view["trace_id"], trace_id.as_str());
    assert_eq!(job_view["error"]["code"], "upstream_unavailable");
    assert_eq!(job_view["trace_id"], job_span["trace_id"]);
    assert_eq!(job_view["checks"].as_array().unwrap().len(), 0);
    assert_eq!(job_view["actions"].as_array().unwrap().len(), 0);
    assert_eq!(job_view["usage"]["tokens"], 0);
    let trace = stack.trace(&job_id);
    assert_eq!(trace["trace_id"], trace_id.as_str());
    assert_eq!(trace["error"]["code"], "upstream_unavailable");

    // Resume completes safely with one MR and full dashboard/trace identity.
    let (_, resumed_token) = stack.resume_job("input-p1-outage", "llm-docs");
    let resumed_telemetry = telemetry_path("outage-resume");
    let mut config = stack.engine_config(&job_id, &resumed_token, &workspace);
    config.telemetry_file = Some(resumed_telemetry.display().to_string());
    let outcome = run_recipe(&llm_docs_recipe(), config).expect("resume after outage");
    assert_eq!(outcome.steps_replayed, 1);
    assert_eq!(outcome.steps_executed, 5);
    let row = job_row(&job_id);
    assert_eq!(row["status"], "succeeded", "{row}");
    assert_eq!(row["attempt"], 2, "{row}");
    assert!(row["usage"]["tokens"].as_u64().unwrap() >= 120);
    assert!(row["usage"]["cost_usd"].as_f64().unwrap() > 0.0);
    let mrs = stack.all_mrs(101);
    assert_eq!(mrs.len(), 1, "{mrs:?}");
    assert_eq!(mrs[0]["state"], "merged");
    let (_, resumed_spans, resumed_metrics) = {
        let (spans, metrics) = read_telemetry(&resumed_telemetry);
        ((), spans, metrics)
    };
    assert_eq!(resumed_metrics["runner_retries_total"], 1.0);
    assert!(resumed_spans
        .iter()
        .all(|span| span["trace_id"] == trace_id.as_str()));
    let board = dashboard(&stack);
    let job_view = dashboard_job(&board, &job_id);
    assert_eq!(job_view["status"], "succeeded");
    assert_eq!(job_view["trace_id"], trace_id.as_str());
    assert!(job_view["usage"]["cost_usd"].as_f64().unwrap() > 0.0);
    let checks = job_view["checks"].as_array().unwrap();
    assert_eq!(checks.len(), 1, "{checks:?}");
    assert_eq!(checks[0]["step"], "verify");
    assert_eq!(checks[0]["check_name"], "docs_check");
    assert_eq!(checks[0]["passed"], true);
    assert_eq!(checks[0]["exit_code"], 0);
    assert!(!checks[0]["log_artifact"].as_str().unwrap().is_empty());
    let actions = job_view["actions"].as_array().unwrap();
    assert_eq!(actions.len(), 3, "{actions:?}");
    let by_op: BTreeMap<&str, &Value> = actions
        .iter()
        .map(|action| (action["operation"].as_str().unwrap(), action))
        .collect();
    assert_eq!(by_op["create_merge_request"]["external_id"], "1");
    assert_eq!(by_op["merge_merge_request"]["external_id"], "1");
    assert!(
        by_op["create_commit"]["external_id"]
            .as_str()
            .unwrap()
            .len()
            >= 8
    );
    let trace = stack.trace(&job_id);
    assert_eq!(trace["trace_id"], trace_id.as_str());
    assert_eq!(trace["actions"].as_array().unwrap().len(), 3);
    assert_eq!(trace["steps"].as_array().unwrap().len(), 6);
    let _ = std::fs::remove_dir_all(&workspace);
    let _ = std::fs::remove_file(&telemetry_file);
    let _ = std::fs::remove_file(&resumed_telemetry);
}

#[test]
fn stale_commit_blocks_auto_merge_preserves_docs_only_and_fresh_run_merges_one_mr() {
    let _guard = serial();
    let stack = TestStack::start();
    let (job_id, token) = stack.create_job("llm-docs", "input-stale", None);
    let workspace = temp_workspace("p1-stale");
    let mock_addr = stack.mock.addr;
    let moved = Arc::new(AtomicBool::new(false));
    let moved_flag = moved.clone();
    let (proxy_addr, _proxy) = start_forward_proxy(stack.orch_addr, move |req: &Request| {
        if req.method == "POST" && req.path.ends_with("/steps") {
            let body: Value = serde_json::from_slice(&req.body).unwrap_or(json!({}));
            if body["name"] == "publish_mr" && !moved_flag.swap(true, Ordering::SeqCst) {
                let commit = mock_commit(mock_addr, "main", "src/app.py", MOVED_APP);
                assert_eq!(commit.len(), 40);
            }
        }
        None
    });
    let telemetry_file = telemetry_path("stale");
    let mut config = stack.engine_config(&job_id, &token, &workspace);
    config.orchestrator_url = format!("http://{proxy_addr}");
    config.telemetry_file = Some(telemetry_file.display().to_string());
    let err = run_recipe(&llm_docs_recipe(), config).expect_err("stale docs job refused");
    assert_eq!(err.code, "stale_base", "{err}");
    assert!(!err.retryable);
    let row = job_row(&job_id);
    assert_eq!(row["status"], "failed", "{row}");
    assert_eq!(row["error"]["code"], "stale_base", "{row}");
    assert_eq!(
        saved_step_names(&stack, &job_id),
        vec![
            "analyze",
            "generate",
            "verify",
            "publish_commit",
            "publish_mr"
        ]
    );
    let mrs = stack.all_mrs(101);
    assert_eq!(mrs.len(), 1, "{mrs:?}");
    let old_mr = &mrs[0];
    assert_eq!(old_mr["state"], "opened");
    let old_iid = old_mr["iid"].as_u64().unwrap();
    let source_branch = old_mr["source_branch"].as_str().unwrap().to_string();
    assert_eq!(source_branch, "pemo/llm-docs-input-st");
    // Stale MR must stay docs-only: app code equals original commit A, docs updated.
    assert_eq!(
        mock_file(mock_addr, &source_branch, "src%2Fapp.py"),
        fixture_file("src/app.py"),
        "stale MR must not gain code changes"
    );
    assert!(mock_file(mock_addr, &source_branch, "docs%2Fllm%2Foverview.md").contains("mock llm"));
    assert_eq!(mock_file(mock_addr, "main", "src%2Fapp.py"), MOVED_APP);
    assert_ne!(
        mock_branch(mock_addr, "main")["commit"]["id"],
        mock_branch(mock_addr, &source_branch)["commit"]["id"]
    );
    let (_, spans, metrics) = {
        let (spans, metrics) = read_telemetry(&telemetry_file);
        ((), spans, metrics)
    };
    let fail_span = spans
        .iter()
        .find(|span| {
            span["name"] == "runner.step"
                && span["attributes"]["step.name"] == "publish_merge"
                && span["attributes"]["outcome"] == "error"
        })
        .expect("stale publish_merge error span");
    assert_eq!(fail_span["attributes"]["error.code"], "stale_base");
    let job_span = spans
        .iter()
        .find(|span| span["name"] == "runner.job")
        .unwrap();
    assert_eq!(job_span["attributes"]["error.code"], "stale_base");
    assert_eq!(
        metrics["runner_llm_calls_total{model=\"pemo-chat\",outcome=\"success\"}"],
        1.0
    );
    let _ = std::fs::remove_dir_all(&workspace);
    let _ = std::fs::remove_file(&telemetry_file);

    // Fresh run from current main B produces exactly one new merged docs-only MR; old MR stays open.
    let (fresh_job, fresh_token) = stack.create_job("llm-docs", "fresh-v2", None);
    let fresh_workspace = temp_workspace("p1-stale-fresh");
    let config = stack.engine_config(&fresh_job, &fresh_token, &fresh_workspace);
    let outcome = run_recipe(&llm_docs_recipe(), config).expect("fresh run succeeds");
    assert_eq!(outcome.status, "succeeded");
    assert_eq!(saved_step_names(&stack, &fresh_job).len(), 6);
    let mrs = stack.all_mrs(101);
    assert_eq!(mrs.len(), 2, "no duplicate MRs, one fresh MR: {mrs:?}");
    let old = mrs
        .iter()
        .find(|mr| mr["iid"].as_u64() == Some(old_iid))
        .expect("old MR retained");
    assert_eq!(old["state"], "opened", "old stale MR stays unmerged");
    let fresh = mrs
        .iter()
        .find(|mr| mr["iid"].as_u64() != Some(old_iid))
        .expect("fresh MR");
    assert_eq!(fresh["state"], "merged");
    let fresh_branch = fresh["source_branch"].as_str().unwrap().to_string();
    assert_eq!(fresh_branch, "pemo/llm-docs-fresh-v2");
    assert!(mock_file(mock_addr, &fresh_branch, "docs%2Fllm%2Foverview.md").contains("mock llm"));
    assert_eq!(
        mock_file(mock_addr, &fresh_branch, "src%2Fapp.py"),
        MOVED_APP,
        "fresh docs-only MR inherits current main code unchanged"
    );
    let old_after = mrs
        .iter()
        .find(|mr| mr["iid"].as_u64() == Some(old_iid))
        .unwrap();
    assert_eq!(old_after["state"], "opened");
    assert_eq!(
        mock_file(mock_addr, &source_branch, "src%2Fapp.py"),
        fixture_file("src/app.py"),
        "old stale MR still has no code change"
    );
    let _ = std::fs::remove_dir_all(&fresh_workspace);
}

#[test]
fn crash_after_stale_detection_records_stale_before_any_merge_on_resume() {
    let _guard = serial();
    let stack = TestStack::start();
    let (job_id, token) = stack.create_job("llm-docs", "input-crash", None);
    let workspace = temp_workspace("p1-stale-crash");
    let mock_addr = stack.mock.addr;
    let moved = Arc::new(AtomicBool::new(false));
    let fail_dropped = Arc::new(AtomicBool::new(false));
    let moved_flag = moved.clone();
    let fail_flag = fail_dropped.clone();
    let (proxy_addr, _proxy) = start_forward_proxy(stack.orch_addr, move |req: &Request| {
        if req.method == "POST" && req.path.ends_with("/steps") {
            let body: Value = serde_json::from_slice(&req.body).unwrap_or(json!({}));
            if body["name"] == "publish_mr" && !moved_flag.swap(true, Ordering::SeqCst) {
                mock_commit(mock_addr, "main", "src/app.py", CRASH_MOVED_APP);
            }
        }
        if req.method == "POST" && req.path.ends_with("/fail") {
            let body: Value = serde_json::from_slice(&req.body).unwrap_or(json!({}));
            if body["code"] == "stale_base" && !fail_flag.swap(true, Ordering::SeqCst) {
                return Some((
                    503,
                    json!({"error": {"code": "upstream_unavailable", "message": "fail record dropped", "retryable": true, "retry_after_ms": 10}}),
                ));
            }
        }
        None
    });
    let config = stack.engine_config(&job_id, &token, &workspace);
    let mut config = config;
    config.orchestrator_url = format!("http://{proxy_addr}");
    let err = run_recipe(&llm_docs_recipe(), config).expect_err("stale detected before crash");
    assert_eq!(err.code, "stale_base", "{err}");
    // Runner died while recording failure: job remains running, MR unmerged, no merge step saved.
    let row = job_row(&job_id);
    assert_eq!(row["status"], "running", "{row}");
    assert!(row["error"].is_null(), "{row}");
    assert_eq!(
        saved_step_names(&stack, &job_id),
        vec![
            "analyze",
            "generate",
            "verify",
            "publish_commit",
            "publish_mr"
        ]
    );
    let mrs = stack.all_mrs(101);
    assert_eq!(mrs.len(), 1);
    assert_eq!(mrs[0]["state"], "opened");
    assert_eq!(mrs[0]["iid"], 1);
    let source_branch = mrs[0]["source_branch"].as_str().unwrap().to_string();
    assert_eq!(
        mock_file(mock_addr, &source_branch, "src%2Fapp.py"),
        fixture_file("src/app.py")
    );
    assert!(mock_file(mock_addr, &source_branch, "docs%2Fllm%2Foverview.md").contains("mock llm"));

    // Expire the dropped lease and dispatch attempt 2, then resume from the committed step.
    let base = chrono::Utc::now();
    let expire_at = base + chrono::Duration::seconds(120);
    let stats = reconcile_at(&stack, expire_at);
    assert_eq!(stats["expired_leases"], 1, "{stats}");
    assert_eq!(stats["retries_queued"], 1, "{stats}");
    let dispatch_at = expire_at + chrono::Duration::seconds(3);
    let stats = reconcile_at(&stack, dispatch_at);
    assert_eq!(stats["dispatched"], 1, "{stats}");
    // Resume records the stale error before any merge attempt succeeds or mutates GitLab.
    let (_, resumed_token) = stack.resume_job("input-crash", "llm-docs");
    let config = stack.engine_config(&job_id, &resumed_token, &workspace);
    let err = run_recipe(&llm_docs_recipe(), config).expect_err("resume still stale");
    assert_eq!(err.code, "stale_base", "{err}");
    let row = job_row(&job_id);
    assert_eq!(row["status"], "failed", "{row}");
    assert_eq!(row["error"]["code"], "stale_base", "{row}");
    assert!(row["attempt"].as_i64().unwrap_or(0) >= 2, "{row}");
    assert_eq!(
        saved_step_names(&stack, &job_id),
        vec![
            "analyze",
            "generate",
            "verify",
            "publish_commit",
            "publish_mr"
        ]
    );
    let mrs = stack.all_mrs(101);
    assert_eq!(mrs.len(), 1, "no additional MR on stale resume");
    assert_eq!(mrs[0]["state"], "opened", "never auto-merged");
    assert_eq!(
        mock_file(mock_addr, &source_branch, "src%2Fapp.py"),
        fixture_file("src/app.py")
    );
    assert!(mock_file(mock_addr, &source_branch, "docs%2Fllm%2Foverview.md").contains("mock llm"));
    assert_eq!(
        mock_file(mock_addr, "main", "src%2Fapp.py"),
        CRASH_MOVED_APP
    );
    let _ = std::fs::remove_dir_all(&workspace);
}
