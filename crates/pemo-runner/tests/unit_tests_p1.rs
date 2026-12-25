mod support;

use base64::Engine as _;
use pemo_connector_sdk::http::{self, Request};
use pemo_runner::run_recipe;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use support::*;

fn telemetry_path(tag: &str) -> PathBuf {
    std::env::temp_dir().join(format!(
        "pemo-runner-unit-tests-{tag}-{}.jsonl",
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

fn mock_update_source(stack: &TestStack, path: &str, content: &str) {
    let body = json!({
        "branch": "main",
        "start_branch": "main",
        "commit_message": "change source for delta test",
        "actions": [{"action": "update", "file_path": path, "content": content}]
    });
    let response = http::request_with_host(
        "POST",
        &format!(
            "http://{}/api/v4/projects/101/repository/commits",
            stack.mock.addr
        ),
        Some("mock-gitlab"),
        &[
            ("Authorization".into(), format!("Bearer {FIXTURE_TOKEN}")),
            ("PRIVATE-TOKEN".into(), FIXTURE_TOKEN.into()),
            ("Content-Type".into(), "application/json".into()),
        ],
        Some(&serde_json::to_vec(&body).unwrap()),
        Duration::from_secs(5),
    )
    .expect("mock source commit");
    assert_eq!(
        response.status,
        201,
        "{}",
        String::from_utf8_lossy(&response.body)
    );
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

fn fixture_file(path: &str) -> String {
    std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/llm-docs")
            .join(path),
    )
    .expect("fixture file")
}

fn decode_file(value: &Value) -> String {
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(value["content"].as_str().expect("content"))
        .expect("base64");
    String::from_utf8(bytes).expect("utf8")
}

fn mock_file(stack: &TestStack, branch: &str, path_encoded: &str) -> (u16, String) {
    let (status, value) = stack.gitlab_get(&format!(
        "/api/v4/projects/101/repository/files/{path_encoded}?ref={branch}"
    ));
    if status == 200 {
        (status, decode_file(&value))
    } else {
        (status, value.to_string())
    }
}

struct VerifyRow {
    verify: Value,
    output: Value,
}

fn verify_step(stack: &TestStack, job_id: &str) -> VerifyRow {
    let verify = stack.trace(job_id)["steps"]
        .as_array()
        .unwrap()
        .iter()
        .find(|step| step["name"] == "verify")
        .cloned()
        .expect("verify step in trace");
    let output = step_output(job_id, "verify").expect("verify output row");
    VerifyRow { verify, output }
}

fn step_output(job_id: &str, name: &str) -> Option<Value> {
    let mut client = db_client();
    client
        .query_opt(
            "SELECT output FROM core.job_steps WHERE job_id=($1::text)::uuid AND name=$2",
            &[&job_id, &name],
        )
        .ok()
        .flatten()
        .map(|row| row.get(0))
}

fn post_job(stack: &TestStack, input_version: &str, observed_at: &str) -> (u16, Value) {
    let body = json!({
        "recipe": "unit-tests",
        "target": {"type": "repository", "key": "101", "service": "orders-service"},
        "input_version": input_version,
        "observed_at": observed_at,
        "source": "manual",
    });
    let response = http::request(
        "POST",
        &format!("http://{}/v1/jobs", stack.orch_addr),
        &[("Authorization".into(), format!("Bearer {TRIGGER_TOKEN}"))],
        Some(&serde_json::to_vec(&body).unwrap()),
        Duration::from_secs(10),
    )
    .expect("post job");
    (
        response.status,
        serde_json::from_slice(&response.body).unwrap_or(json!({})),
    )
}

#[test]
fn happy_unit_tests_candidate_verifies_effective_tests_and_merges_tests_only() {
    let _guard = serial();
    let stack = TestStack::start();
    let (job_id, token) = stack.create_job("unit-tests", "input-ut-happy", None);
    let workspace = temp_workspace("ut-happy");
    let telemetry_file = telemetry_path("happy");
    let mut config = stack.engine_config(&job_id, &token, &workspace);
    config.telemetry_file = Some(telemetry_file.display().to_string());
    let outcome = run_recipe(&unit_tests_recipe(), config).expect("unit-tests recipe runs");
    assert_eq!(outcome.status, "succeeded");
    assert_eq!(outcome.steps_executed, 6);
    assert_eq!(outcome.steps_replayed, 0);
    assert_eq!(outcome.usage.turns, 1);
    assert!(outcome.usage.tokens >= 120);
    assert!(outcome.usage.cost_usd > 0.0);
    let row = job_row(&job_id);
    assert_eq!(row["status"], "succeeded", "{row}");
    assert_eq!(row["recipe"], "unit-tests");

    let trace = stack.trace(&job_id);
    let steps = trace["steps"].as_array().unwrap();
    let names: Vec<&str> = steps
        .iter()
        .map(|step| step["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        vec![
            "analyze",
            "generate",
            "verify",
            "publish_commit",
            "publish_mr",
            "publish_merge"
        ]
    );
    let VerifyRow { verify, output } = verify_step(&stack, &job_id);
    assert_eq!(output["passed"], true, "{verify} {output}");
    assert_eq!(output["check_name"], "unit_tests_check");
    assert_eq!(output["exit_code"], 0);
    let effectiveness = &output["effectiveness"];
    assert_eq!(effectiveness["broken_source"], "src/app.py");
    assert_eq!(effectiveness["effective"], true);
    assert_eq!(effectiveness["broken_passed"], false);
    assert_ne!(effectiveness["broken_exit_code"], 0);
    assert_eq!(effectiveness["skipped"], false);
    assert_eq!(verify["artifact_refs"].as_array().unwrap().len(), 1);
    let artifact_id = verify["artifact_refs"][0]["artifact_id"]
        .as_str()
        .unwrap()
        .to_string();
    let mut db = db_client();
    let log_bytes: Vec<u8> = db
        .query_one(
            "SELECT content FROM core.artifacts WHERE id=($1::text)::uuid",
            &[&artifact_id],
        )
        .expect("verify log artifact")
        .get(0);
    let log_text = String::from_utf8_lossy(&log_bytes);
    assert!(
        log_text.contains("effectiveness check: broken_source=src/app.py"),
        "{log_text}"
    );
    assert!(log_text.contains("1 passed"), "{log_text}");
    assert!(log_text.contains("effective: true"), "{log_text}");

    let actions = trace["actions"].as_array().unwrap();
    let keys: Vec<&str> = actions
        .iter()
        .map(|action| action["idempotency_key"].as_str().unwrap())
        .collect();
    assert_eq!(
        keys,
        vec![
            "unit-tests:101:input-ut-happy:commit",
            "unit-tests:101:input-ut-happy:mr",
            "unit-tests:101:input-ut-happy:merge",
        ]
    );
    assert!(actions.iter().all(|action| action["status"] == "succeeded"));

    let mrs = stack.all_mrs(101);
    assert_eq!(mrs.len(), 1, "{mrs:?}");
    let mr = &mrs[0];
    assert_eq!(mr["state"], "merged");
    let branch = mr["source_branch"].as_str().unwrap().to_string();
    assert_eq!(branch, "pemo/unit-tests-input-ut");
    let (status, test_file) = mock_file(&stack, &branch, "tests%2Ftest_app.py");
    assert_eq!(status, 200);
    assert!(
        test_file.contains("assert total([1, 2, 3]) == 6"),
        "{test_file}"
    );
    let (status, app_file) = mock_file(&stack, &branch, "src%2Fapp.py");
    assert_eq!(status, 200);
    assert_eq!(app_file, fixture_file("src/app.py"));
    let (status, merged_test) = mock_file(&stack, "main", "tests%2Ftest_app.py");
    assert_eq!(status, 200, "merged tests-only file lands on main");
    assert!(merged_test.contains("test_total"));
    let (_, main_app) = mock_file(&stack, "main", "src%2Fapp.py");
    assert_eq!(
        main_app,
        fixture_file("src/app.py"),
        "production source untouched"
    );
    let (_, main_docs) = mock_file(&stack, "main", "docs%2Fllm%2Foverview.md");
    assert_eq!(main_docs, fixture_file("docs/llm/overview.md"));
    assert_eq!(
        std::fs::read_to_string(workspace.join("src/app.py")).unwrap(),
        fixture_file("src/app.py"),
        "workspace production file restored after effectiveness check"
    );

    let (spans, metrics) = read_telemetry(&telemetry_file);
    let trace_id = trace["trace_id"].as_str().unwrap();
    assert!(spans.iter().all(|span| span["trace_id"] == trace_id));
    assert_eq!(
        metrics["runner_llm_calls_total{model=\"pemo-chat\",outcome=\"success\"}"],
        1.0
    );
    assert_eq!(metrics["runner_connector_calls_total{connector=\"gitlab\",operation=\"create_merge_request\",outcome=\"success\"}"], 1.0);
    assert_close_positive(metrics["runner_llm_cost_usd_total"]);

    // Unchanged source: same (recipe,target,input_version) dedupes; no new job, action, MR or branch.
    let (status, duplicate) = post_job(&stack, "input-ut-happy", "2026-12-24T00:10:00Z");
    assert_eq!(status, 200, "{duplicate}");
    assert_eq!(duplicate["deduped"], true);
    assert_eq!(duplicate["job_id"], job_id.as_str());
    let job_count: i64 = db
        .query_one("SELECT count(*) FROM core.jobs", &[])
        .unwrap()
        .get(0);
    assert_eq!(job_count, 1);
    assert_eq!(stack.all_mrs(101).len(), 1);
    let action_count: i64 = db
        .query_one("SELECT count(*) FROM core.actions", &[])
        .unwrap()
        .get(0);
    assert_eq!(action_count, 3);
    let _ = std::fs::remove_dir_all(&workspace);
    let _ = std::fs::remove_file(&telemetry_file);
}

fn assert_close_positive(value: f64) {
    assert!(
        value > 0.0 && value.is_finite(),
        "expected positive metric, got {value}"
    );
}

#[test]
fn production_path_candidate_and_malformed_output_are_rejected_without_mutation() {
    let _guard = serial();
    let stack = TestStack::start();
    // Candidate touching production code.
    let (job_id, token) = stack.create_job("unit-tests", "input-ut-scope", None);
    let workspace = temp_workspace("ut-scope");
    let config = stack.engine_config(&job_id, &token, &workspace);
    let recipe =
        unit_tests_recipe().replace("marker PEMO_UNIT_TESTS_FIXTURE", "CANDIDATE_OUTSIDE_SCOPE");
    let err = run_recipe(&recipe, config).expect_err("production path rejected");
    assert_eq!(err.code, "tests_only_violated", "{err}");
    assert_eq!(job_row(&job_id)["status"], "failed");
    assert_eq!(job_row(&job_id)["error"]["code"], "tests_only_violated");
    assert_eq!(
        saved_step_names(&stack, &job_id),
        vec!["analyze", "generate"]
    );
    assert_eq!(stack.all_mrs(101).len(), 0);
    let (status, _) =
        stack.gitlab_get("/api/v4/projects/101/repository/branches/pemo%2Funit-tests-input-ut");
    assert_eq!(status, 404);
    assert_eq!(
        std::fs::read_to_string(workspace.join("src/app.py")).unwrap(),
        fixture_file("src/app.py")
    );
    let _ = std::fs::remove_dir_all(&workspace);

    // Malformed JSON model output.
    let (job_id, token) = stack.create_job("unit-tests", "input-ut-malformed", None);
    let workspace = temp_workspace("ut-malformed");
    let config = stack.engine_config(&job_id, &token, &workspace);
    let recipe =
        unit_tests_recipe().replace("marker PEMO_UNIT_TESTS_FIXTURE", "MALFORMED_LLM_OUTPUT");
    let err = run_recipe(&recipe, config).expect_err("malformed output");
    assert_eq!(err.code, "invalid_llm_output", "{err}");
    assert_eq!(saved_step_names(&stack, &job_id), vec!["analyze"]);
    assert_eq!(stack.all_mrs(101).len(), 0);
    let _ = std::fs::remove_dir_all(&workspace);

    // Schema-invalid output missing required files.
    let (job_id, token) = stack.create_job("unit-tests", "input-ut-schema", None);
    let workspace = temp_workspace("ut-schema");
    let config = stack.engine_config(&job_id, &token, &workspace);
    let recipe =
        unit_tests_recipe().replace("marker PEMO_UNIT_TESTS_FIXTURE", "UNIT_TESTS_BAD_SCHEMA");
    let err = run_recipe(&recipe, config).expect_err("schema-invalid output");
    assert_eq!(err.code, "invalid_llm_output", "{err}");
    assert_eq!(saved_step_names(&stack, &job_id), vec!["analyze"]);
    assert_eq!(stack.all_mrs(101).len(), 0);
    let _ = std::fs::remove_dir_all(&workspace);
}

#[test]
fn provider_outage_stops_retryable_without_budget_overrun_or_mutation() {
    let _guard = serial();
    let stack = TestStack::start();
    stack.llm_control.fail_next();
    let (job_id, token) = stack.create_job("unit-tests", "input-ut-outage", None);
    let workspace = temp_workspace("ut-outage");
    let telemetry_file = telemetry_path("outage");
    let mut config = stack.engine_config(&job_id, &token, &workspace);
    config.telemetry_file = Some(telemetry_file.display().to_string());
    let err = run_recipe(&unit_tests_recipe(), config).expect_err("provider outage");
    assert_eq!(err.code, "upstream_unavailable", "{err}");
    assert!(err.retryable);
    let row = job_row(&job_id);
    assert_eq!(row["status"], "queued", "{row}");
    assert_eq!(row["error"]["code"], "upstream_unavailable", "{row}");
    assert_eq!(row["usage"]["tokens"], 0, "{row}");
    assert_eq!(row["usage"]["cost_usd"], 0.0, "{row}");
    assert_eq!(saved_step_names(&stack, &job_id), vec!["analyze"]);
    assert_eq!(stack.all_mrs(101).len(), 0);
    let (_spans, metrics) = read_telemetry(&telemetry_file);
    assert_eq!(
        metrics["runner_llm_calls_total{model=\"pemo-chat\",outcome=\"error\"}"],
        1.0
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
    let _ = std::fs::remove_dir_all(&workspace);
    let _ = std::fs::remove_file(&telemetry_file);
}

#[test]
fn failing_or_ineffective_generated_tests_are_rejected_without_mutation() {
    let _guard = serial();
    let stack = TestStack::start();
    // Tests fail on pristine source.
    let (job_id, token) = stack.create_job("unit-tests", "input-ut-fails", None);
    let workspace = temp_workspace("ut-fails");
    let config = stack.engine_config(&job_id, &token, &workspace);
    let recipe = unit_tests_recipe().replace("marker PEMO_UNIT_TESTS_FIXTURE", "UNIT_TESTS_FAILS");
    let err = run_recipe(&recipe, config).expect_err("failing tests");
    assert_eq!(err.code, "verification_failed", "{err}");
    let row = job_row(&job_id);
    assert_eq!(row["status"], "failed", "{row}");
    assert_eq!(row["error"]["code"], "verification_failed");
    let message = row["error"]["message"].as_str().unwrap_or("");
    assert!(
        message.contains("assert") || message.contains("FAILED") || message.contains("1 failed"),
        "job error carries test output: {message}"
    );
    assert_eq!(
        saved_step_names(&stack, &job_id),
        vec!["analyze", "generate", "verify"]
    );
    let VerifyRow { verify, output } = verify_step(&stack, &job_id);
    assert_eq!(output["passed"], false);
    assert_ne!(output["exit_code"], 0);
    assert_eq!(output["effectiveness"]["skipped"], true);
    let artifact_id = verify["artifact_refs"][0]["artifact_id"].as_str().unwrap();
    let mut db = db_client();
    let log_bytes: Vec<u8> = db
        .query_one(
            "SELECT content FROM core.artifacts WHERE id=($1::text)::uuid",
            &[&artifact_id],
        )
        .unwrap()
        .get(0);
    let log_text = String::from_utf8_lossy(&log_bytes);
    assert!(
        log_text.contains("assert"),
        "test output captured in artifact: {log_text}"
    );
    assert_eq!(stack.all_mrs(101).len(), 0);
    let _ = std::fs::remove_dir_all(&workspace);

    // Tests pass on pristine and broken source: tests_not_effective.
    let (job_id, token) = stack.create_job("unit-tests", "input-ut-ineffective", None);
    let workspace = temp_workspace("ut-ineffective");
    let config = stack.engine_config(&job_id, &token, &workspace);
    let recipe =
        unit_tests_recipe().replace("marker PEMO_UNIT_TESTS_FIXTURE", "UNIT_TESTS_INEFFECTIVE");
    let err = run_recipe(&recipe, config).expect_err("ineffective tests");
    assert_eq!(err.code, "tests_not_effective", "{err}");
    assert!(!err.retryable);
    let row = job_row(&job_id);
    assert_eq!(row["status"], "failed", "{row}");
    assert_eq!(row["error"]["code"], "tests_not_effective", "{row}");
    assert!(
        row["error"]["message"]
            .as_str()
            .unwrap_or("")
            .contains("passed on broken copy"),
        "{row}"
    );
    let VerifyRow { output, .. } = verify_step(&stack, &job_id);
    assert_eq!(output["passed"], false);
    assert_eq!(output["effectiveness"]["effective"], false);
    assert_eq!(output["effectiveness"]["broken_passed"], true);
    assert_eq!(output["effectiveness"]["broken_exit_code"], 0);
    assert!(output["effectiveness"]["broken_source"]
        .as_str()
        .unwrap()
        .ends_with("src/app.py"));
    assert_eq!(
        saved_step_names(&stack, &job_id),
        vec!["analyze", "generate", "verify"]
    );
    assert_eq!(stack.all_mrs(101).len(), 0);
    assert_eq!(
        std::fs::read_to_string(workspace.join("src/app.py")).unwrap(),
        fixture_file("src/app.py"),
        "production workspace file restored after ineffective check"
    );
    let _ = std::fs::remove_dir_all(&workspace);
}

#[test]
fn crash_after_mr_creation_resumes_without_duplicate_commit_or_mr() {
    let _guard = serial();
    let stack = TestStack::start();
    let (job_id, token) = stack.create_job("unit-tests", "input-ut-crash", None);
    let workspace = temp_workspace("ut-crash");
    let failed_once = Arc::new(AtomicBool::new(false));
    let flag = failed_once.clone();
    let (proxy_addr, _proxy) = start_forward_proxy(stack.orch_addr, move |req: &Request| {
        if req.method == "POST" && req.path.ends_with("/steps") {
            let body: Value = serde_json::from_slice(&req.body).unwrap_or(json!({}));
            if body["name"] == "publish_mr" && !flag.swap(true, Ordering::SeqCst) {
                return Some((
                    503,
                    json!({"error":{"code":"upstream_unavailable","message":"save publish_mr failed","retryable":true,"retry_after_ms":500}}),
                ));
            }
        }
        None
    });
    let mut config = stack.engine_config(&job_id, &token, &workspace);
    config.orchestrator_url = format!("http://{proxy_addr}");
    let err = run_recipe(&unit_tests_recipe(), config).expect_err("crash before completion");
    assert_eq!(err.code, "upstream_unavailable", "{err}");
    assert!(err.retryable);
    assert_eq!(job_row(&job_id)["status"], "queued");
    assert_eq!(
        saved_step_names(&stack, &job_id),
        vec!["analyze", "generate", "verify", "publish_commit"]
    );
    let mrs = stack.all_mrs(101);
    assert_eq!(mrs.len(), 1, "MR exists before crash: {mrs:?}");
    assert_eq!(mrs[0]["state"], "opened");
    let branch = mrs[0]["source_branch"].as_str().unwrap().to_string();
    assert_eq!(branch, "pemo/unit-tests-input-ut");

    let (resumed_id, resumed_token) = stack.resume_job("input-ut-crash", "unit-tests");
    assert_eq!(resumed_id, job_id);
    let config = stack.engine_config(&job_id, &resumed_token, &workspace);
    let outcome = run_recipe(&unit_tests_recipe(), config).expect("resume succeeds");
    assert_eq!(outcome.status, "succeeded");
    assert_eq!(outcome.steps_replayed, 4);
    assert_eq!(outcome.steps_executed, 2);
    let row = job_row(&job_id);
    assert_eq!(row["status"], "succeeded", "{row}");
    assert_eq!(row["attempt"], 2, "{row}");
    let mrs = stack.all_mrs(101);
    assert_eq!(mrs.len(), 1, "no duplicate MR after resume: {mrs:?}");
    assert_eq!(mrs[0]["state"], "merged");
    let actions = stack.trace(&job_id)["actions"].as_array().unwrap().clone();
    assert_eq!(actions.len(), 3, "{actions:?}");
    let keys: Vec<&str> = actions
        .iter()
        .map(|action| action["idempotency_key"].as_str().unwrap())
        .collect();
    assert_eq!(
        keys,
        vec![
            "unit-tests:101:input-ut-crash:commit",
            "unit-tests:101:input-ut-crash:mr",
            "unit-tests:101:input-ut-crash:merge",
        ]
    );
    assert!(actions.iter().all(|action| action["status"] == "succeeded"));
    let (status, test_file) = mock_file(&stack, "main", "tests%2Ftest_app.py");
    assert_eq!(status, 200);
    assert!(test_file.contains("test_total"));
    assert_eq!(
        mock_file(&stack, "main", "src%2Fapp.py").1,
        fixture_file("src/app.py")
    );
    let _ = std::fs::remove_dir_all(&workspace);
}

#[test]
fn concurrent_target_lock_and_absent_auto_merge_policy_block_second_work_and_merge() {
    let _guard = serial();
    let stack = TestStack::start();
    let (job_id, token) = stack.create_job("unit-tests", "input-ut-lock", None);
    let (status, conflict) = post_job(&stack, "input-ut-lock-other", "2026-12-24T00:00:30Z");
    assert_eq!(status, 409, "{conflict}");
    assert_eq!(conflict["error"]["code"], "target_locked");
    assert_eq!(conflict["error"]["retryable"], true);
    let mut db = db_client();
    let job_count: i64 = db
        .query_one("SELECT count(*) FROM core.jobs", &[])
        .unwrap()
        .get(0);
    assert_eq!(job_count, 1);
    let workspace = temp_workspace("ut-lock");
    let config = stack.engine_config(&job_id, &token, &workspace);
    let outcome = run_recipe(&unit_tests_recipe(), config).expect("first owner completes");
    assert_eq!(outcome.status, "succeeded");
    assert_eq!(stack.all_mrs(101).len(), 1);
    assert_eq!(
        stack
            .gitlab_get("/api/v4/projects/101/repository/branches/pemo%2Funit-tests-input-ut")
            .0,
        200
    );
    let _ = std::fs::remove_dir_all(&workspace);

    // auto_merge false: MR stays open for review, no merge and no production change.
    mock_update_source(
        &stack,
        "src/app.py",
        "def total(prices: list[int]) -> int:\n    # changed source\n    return sum(prices)\n",
    );
    let (job_id, token) = stack.create_job("unit-tests", "reviewcase", None);
    let workspace = temp_workspace("ut-review");
    let config = stack.engine_config(&job_id, &token, &workspace);
    let recipe = unit_tests_recipe().replace("auto_merge: true", "auto_merge: false");
    let err = run_recipe(&recipe, config).expect_err("awaiting review");
    assert_eq!(err.code, "awaiting_review", "{err}");
    let row = job_row(&job_id);
    assert_eq!(row["status"], "failed", "{row}");
    assert_eq!(row["error"]["code"], "awaiting_review");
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
    assert_eq!(mrs.len(), 2, "new MR open plus earlier merged MR: {mrs:?}");
    let review_mr = mrs
        .iter()
        .find(|mr| mr["source_branch"] == "pemo/unit-tests-reviewca")
        .unwrap();
    assert_eq!(
        review_mr["state"], "opened",
        "auto_merge false leaves MR open"
    );
    let actions = stack.trace(&job_id)["actions"].as_array().unwrap().clone();
    assert_eq!(actions.len(), 2, "no merge action: {actions:?}");
    assert!(actions
        .iter()
        .all(|action| action["operation"] != "merge_merge_request"));
    let (_, review_app) = mock_file(&stack, "pemo/unit-tests-reviewca", "src%2Fapp.py");
    assert_eq!(
        review_app,
        "def total(prices: list[int]) -> int:\n    # changed source\n    return sum(prices)\n"
    );
    let _ = std::fs::remove_dir_all(&workspace);
}
