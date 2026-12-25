mod support;

use pemo_connector_sdk::http::Request;
use pemo_runner::client::OrchestratorClient;
use pemo_runner::handles::{ArtifactHandle, MAX_ARTIFACT_BYTES};
use pemo_runner::recipe::parse_recipe;
use pemo_runner::run_recipe;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use support::*;

fn telemetry_path(tag: &str) -> PathBuf {
    std::env::temp_dir().join(format!(
        "pemo-runner-p1-{tag}-{}.jsonl",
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

fn assert_close(actual: f64, expected: f64, tolerance: f64) {
    assert!(
        (actual - expected).abs() <= tolerance,
        "expected {expected} got {actual}"
    );
}

fn second_llm_step_recipe() -> String {
    let base = llm_docs_recipe();
    let extra = r#"  - name: generate_second
    seq: 3
    kind: llm
    model: pemo-chat
    fixture_marker: PEMO_LLM_DOCS_FIXTURE
    request_messages:
      - role: user
        content: "Second docs refresh marker PEMO_LLM_DOCS_FIXTURE"
    response_schema:
      type: object
      required: [files, summary]
      properties:
        files:
          type: array
          items:
            type: object
            required: [path, content]
            properties:
              path: {type: string}
              content: {type: string}
        summary: {type: string}
      additionalProperties: false
    input:
      type: object
      properties: {}
    output:
      type: object
      required: [files, summary]
      properties:
        files: {type: array}
        summary: {type: string}
"#;
    let recipe = base.replace(
        "  - name: verify\n    seq: 3",
        &format!("{extra}  - name: verify\n    seq: 4"),
    );
    let recipe = recipe.replace(
        "  - name: publish_commit\n    seq: 4",
        "  - name: publish_commit\n    seq: 5",
    );
    let recipe = recipe.replace(
        "  - name: publish_mr\n    seq: 5",
        "  - name: publish_mr\n    seq: 6",
    );
    recipe.replace(
        "  - name: publish_merge\n    seq: 6",
        "  - name: publish_merge\n    seq: 7",
    )
}

fn sandbox_oversize_recipe() -> &'static str {
    r#"recipe_version: 1
name: unit-tests
version: 1.0.0
target:
  type: repository
  required_fields: [key]
auto_merge: false
loop_guard: true
input_version:
  algorithm: sha256
  paths: ["src/**"]
  output_paths: []
budget: {max_turns: 4, max_tokens: 4000, max_cost_usd: 1.0, deadline_sec: 60}
steps:
  - name: noisy
    seq: 1
    kind: sandbox
    command: [python3, "-c", "print('x' * 1100000)"]
    working_dir: /workspace
    timeout_sec: 20
    env_allowlist: []
    input: {type: object, properties: {}, additionalProperties: false}
    output: {type: object, properties: {}, additionalProperties: false}
"#
}

#[test]
fn p1_metrics_and_trace_cover_steps_llm_connector_budget_and_pi() {
    let _guard = serial();
    // Direct LLM recipe: all metric families and trace attributes.
    let stack = TestStack::start();
    let (job_id, token) = stack.create_job("llm-docs", "input-p1-metrics", None);
    let trace_id = stack.trace(&job_id)["trace_id"]
        .as_str()
        .unwrap()
        .to_string();
    let workspace = temp_workspace("p1-metrics");
    let telemetry_file = telemetry_path("metrics");
    let mut config = stack.engine_config(&job_id, &token, &workspace);
    config.telemetry_file = Some(telemetry_file.display().to_string());
    let outcome = run_recipe(&llm_docs_recipe(), config).expect("happy recipe");
    assert_eq!(outcome.status, "succeeded");
    let (spans, metrics) = read_telemetry(&telemetry_file);
    let job_span = spans
        .iter()
        .find(|span| span["name"] == "runner.job")
        .expect("job span");
    assert_eq!(job_span["trace_id"], trace_id.as_str());
    assert_eq!(job_span["attributes"]["job.id"], job_id.as_str());
    assert_eq!(job_span["attributes"]["outcome"], "success");
    assert_eq!(job_span["attributes"]["budget.max_turns"], 4);
    assert_eq!(job_span["attributes"]["budget.max_tokens"], 40000);
    assert_eq!(job_span["attributes"]["budget.max_cost_usd"], 1.0);
    assert_eq!(job_span["attributes"]["budget.deadline_sec"], 600);
    assert_eq!(job_span["attributes"]["usage.turns"], 1);
    assert_eq!(job_span["attributes"]["usage.tokens"], 120);
    assert!(job_span["attributes"]["usage.cost_usd"].is_number());
    assert!(job_span["attributes"]["duration_ms"].is_number());
    let step_spans: Vec<&Value> = spans
        .iter()
        .filter(|span| span["name"] == "runner.step")
        .collect();
    assert_eq!(step_spans.len(), 6, "{step_spans:?}");
    for span in &step_spans {
        assert_eq!(span["trace_id"], trace_id.as_str());
        assert_eq!(span["attributes"]["outcome"], "success");
        assert!(span["attributes"]["duration_ms"].is_number(), "{span}");
        assert!(span["attributes"]["usage.tokens"].is_number(), "{span}");
        assert!(span["attributes"]["usage.cost_usd"].is_number(), "{span}");
        assert!(span["attributes"]["usage.turns"].is_number(), "{span}");
        assert!(span["attributes"]["error.code"].is_null());
    }
    let verify_span = step_spans
        .iter()
        .find(|span| span["attributes"]["step.name"] == "verify")
        .unwrap();
    assert!(verify_span["attributes"]["artifact.id"].is_string());
    assert!(verify_span["attributes"]["artifact.sha256"].is_string());

    assert_eq!(
        metrics["runner_jobs_total{recipe=\"llm-docs\",outcome=\"success\"}"],
        1.0
    );
    for (step, kind) in [
        ("analyze", "connector_read"),
        ("generate", "llm"),
        ("verify", "verify"),
        ("publish_commit", "mutation"),
        ("publish_mr", "mutation"),
        ("publish_merge", "mutation"),
    ] {
        let key = format!(
            "runner_step_duration_ms{{recipe=\"llm-docs\",step=\"{step}\",kind=\"{kind}\",outcome=\"success\"}}"
        );
        assert!(
            metrics.get(&key).copied().unwrap_or(0.0) > 0.0,
            "missing {key}"
        );
    }
    assert_eq!(
        metrics["runner_llm_calls_total{model=\"pemo-chat\",outcome=\"success\"}"],
        1.0
    );
    assert_eq!(metrics["runner_llm_tokens_total{type=\"prompt\"}"], 60.0);
    assert_eq!(
        metrics["runner_llm_tokens_total{type=\"completion\"}"],
        60.0
    );
    assert_eq!(metrics["runner_llm_tokens_total{type=\"total\"}"], 120.0);
    assert_close(metrics["runner_llm_cost_usd_total"], 0.0012, 1e-9);
    for (operation, count) in [
        ("get_delta", 1.0),
        ("get_branch", 3.0),
        ("create_commit", 1.0),
        ("create_merge_request", 1.0),
        ("merge_merge_request", 1.0),
    ] {
        let key = format!(
            "runner_connector_calls_total{{connector=\"gitlab\",operation=\"{operation}\",outcome=\"success\"}}"
        );
        assert_eq!(
            metrics.get(&key).copied(),
            Some(count),
            "metric {key}: {metrics:?}"
        );
    }
    assert_eq!(metrics["runner_retries_total"], 0.0);
    assert_eq!(metrics["runner_budget_remaining{resource=\"turns\"}"], 3.0);
    assert_eq!(
        metrics["runner_budget_remaining{resource=\"tokens\"}"],
        39880.0
    );
    assert_close(
        metrics["runner_budget_remaining{resource=\"cost_usd\"}"],
        0.9988,
        1e-9,
    );
    let deadline_remaining = metrics["runner_budget_remaining{resource=\"deadline_sec\"}"];
    assert!(
        deadline_remaining > 590.0 && deadline_remaining <= 600.0,
        "deadline remaining {deadline_remaining}"
    );
    let _ = std::fs::remove_dir_all(&workspace);
    let _ = std::fs::remove_file(&telemetry_file);

    // Pi recipe: Pi RPC metric success and error traces.
    let stack = TestStack::start();
    let (job_id, token) = stack.create_job("unit-tests", "input-p1-pi", None);
    let workspace = temp_workspace("p1-pi");
    let telemetry_file = telemetry_path("pi");
    let mut config = stack.engine_config(&job_id, &token, &workspace);
    config.pi_binary = Some(pi_binary_path().display().to_string());
    config.telemetry_file = Some(telemetry_file.display().to_string());
    let outcome = run_recipe(&pi_recipe("PEMO_LLM_DOCS_FIXTURE", 10), config).expect("pi recipe");
    assert_eq!(outcome.status, "succeeded");
    let (spans, metrics) = read_telemetry(&telemetry_file);
    assert_eq!(metrics["runner_pi_rpc_total{outcome=\"success\"}"], 1.0);
    assert_eq!(
        metrics["runner_llm_calls_total{model=\"pemo-chat\",outcome=\"success\"}"],
        1.0
    );
    assert_eq!(metrics["runner_llm_tokens_total{type=\"total\"}"], 120.0);
    assert_eq!(metrics["runner_connector_calls_total{connector=\"gitlab\",operation=\"create_merge_request\",outcome=\"success\"}"], 1.0);
    assert_eq!(
        spans
            .iter()
            .filter(|span| span["name"] == "runner.step")
            .count(),
        3
    );
    let _ = std::fs::remove_dir_all(&workspace);
    let _ = std::fs::remove_file(&telemetry_file);

    let mrs_before_crash = stack.all_mrs(101).len();
    let (job_id, token) = stack.create_job("unit-tests", "input-p1-pi-crash", None);
    let workspace = temp_workspace("p1-pi-crash");
    let telemetry_file = telemetry_path("pi-crash");
    let mut config = stack.engine_config(&job_id, &token, &workspace);
    config.pi_binary = Some(pi_binary_path().display().to_string());
    config.telemetry_file = Some(telemetry_file.display().to_string());
    let err = run_recipe(&pi_recipe("MOCK_PI_CRASH", 10), config).expect_err("pi crash");
    assert_eq!(err.code, "pi_crashed");
    let (spans, metrics) = read_telemetry(&telemetry_file);
    assert_eq!(metrics["runner_pi_rpc_total{outcome=\"error\"}"], 1.0);
    let error_step = spans
        .iter()
        .find(|span| span["name"] == "runner.step" && span["attributes"]["outcome"] == "error")
        .expect("pi error step span");
    assert_eq!(error_step["attributes"]["error.code"], "pi_crashed");
    assert_eq!(error_step["attributes"]["error.retryable"], false);
    let job_span = spans
        .iter()
        .find(|span| span["name"] == "runner.job")
        .expect("job span");
    assert_eq!(job_span["attributes"]["outcome"], "error");
    assert_eq!(job_span["attributes"]["error.code"], "pi_crashed");
    assert_eq!(stack.all_mrs(101).len(), mrs_before_crash);
    let _ = std::fs::remove_dir_all(&workspace);
    let _ = std::fs::remove_file(&telemetry_file);
}

#[test]
fn p1_overrides_recorded_enforced_and_malformed_rejected() {
    let _guard = serial();
    // Turns override enforced before the second LLM call.
    let stack = TestStack::start();
    let (job_id, token) = stack.create_job("llm-docs", "input-p1-turns", None);
    let workspace = temp_workspace("p1-turns");
    let telemetry_file = telemetry_path("turns");
    let mut config = stack.engine_config(&job_id, &token, &workspace);
    config.telemetry_file = Some(telemetry_file.display().to_string());
    let recipe = second_llm_step_recipe().replace("max_turns: 4", "max_turns: 1");
    let err = run_recipe(&recipe, config).expect_err("turns budget breach");
    assert_eq!(err.code, "budget_exceeded", "{err}");
    assert_eq!(job_row(&job_id)["status"], "failed");
    assert_eq!(
        saved_step_names(&stack, &job_id),
        vec!["analyze", "generate"]
    );
    assert_eq!(stack.all_mrs(101).len(), 0);
    assert_eq!(
        stack.llm_control.calls(),
        1,
        "breach before second LLM call"
    );
    let (spans, metrics) = read_telemetry(&telemetry_file);
    let job_span = spans
        .iter()
        .find(|span| span["name"] == "runner.job")
        .unwrap();
    assert_eq!(job_span["attributes"]["budget.max_turns"], 1);
    assert_eq!(job_span["attributes"]["outcome"], "error");
    assert_eq!(job_span["attributes"]["error.code"], "budget_exceeded");
    assert_eq!(job_span["attributes"]["error.retryable"], false);
    let fail_span = spans
        .iter()
        .find(|span| {
            span["name"] == "runner.step" && span["attributes"]["step.name"] == "generate_second"
        })
        .expect("failed step span");
    assert_eq!(fail_span["attributes"]["outcome"], "error");
    assert_eq!(fail_span["attributes"]["error.code"], "budget_exceeded");
    assert_eq!(
        metrics["runner_llm_calls_total{model=\"pemo-chat\",outcome=\"success\"}"],
        1.0
    );
    assert_eq!(metrics["runner_budget_remaining{resource=\"turns\"}"], 0.0);
    let _ = std::fs::remove_dir_all(&workspace);
    let _ = std::fs::remove_file(&telemetry_file);

    // Token override recorded and enforced.
    let (job_id, token) = stack.create_job("llm-docs", "input-p1-tokens", None);
    let workspace = temp_workspace("p1-tokens");
    let telemetry_file = telemetry_path("tokens");
    let mut config = stack.engine_config(&job_id, &token, &workspace);
    config.telemetry_file = Some(telemetry_file.display().to_string());
    let recipe = llm_docs_recipe().replace("max_tokens: 40000", "max_tokens: 10");
    let err = run_recipe(&recipe, config).expect_err("token budget breach");
    assert_eq!(err.code, "budget_exceeded", "{err}");
    assert_eq!(saved_step_names(&stack, &job_id), vec!["analyze"]);
    assert_eq!(stack.all_mrs(101).len(), 0);
    let (spans, _) = read_telemetry(&telemetry_file);
    let job_span = spans
        .iter()
        .find(|span| span["name"] == "runner.job")
        .unwrap();
    assert_eq!(job_span["attributes"]["budget.max_tokens"], 10);
    assert_eq!(job_span["attributes"]["error.code"], "budget_exceeded");
    let _ = std::fs::remove_dir_all(&workspace);
    let _ = std::fs::remove_file(&telemetry_file);

    // Cost override recorded and enforced.
    let (job_id, token) = stack.create_job("llm-docs", "input-p1-cost", None);
    let workspace = temp_workspace("p1-cost");
    let telemetry_file = telemetry_path("cost");
    let mut config = stack.engine_config(&job_id, &token, &workspace);
    config.telemetry_file = Some(telemetry_file.display().to_string());
    let recipe = llm_docs_recipe().replace("max_cost_usd: 1.0", "max_cost_usd: 0.000001");
    let err = run_recipe(&recipe, config).expect_err("cost budget breach");
    assert_eq!(err.code, "budget_exceeded", "{err}");
    assert_eq!(saved_step_names(&stack, &job_id), vec!["analyze"]);
    assert_eq!(stack.all_mrs(101).len(), 0);
    let (spans, _) = read_telemetry(&telemetry_file);
    let job_span = spans
        .iter()
        .find(|span| span["name"] == "runner.job")
        .unwrap();
    assert_eq!(job_span["attributes"]["budget.max_cost_usd"], 0.000001);
    assert_eq!(job_span["attributes"]["error.code"], "budget_exceeded");
    let _ = std::fs::remove_dir_all(&workspace);
    let _ = std::fs::remove_file(&telemetry_file);

    // Deadline override enforced across the job, before any mutation.
    let (job_id, token) = stack.create_job("llm-docs", "input-p1-deadline", None);
    let workspace = temp_workspace("p1-deadline");
    let telemetry_file = telemetry_path("deadline");
    let mut config = stack.engine_config(&job_id, &token, &workspace);
    config.telemetry_file = Some(telemetry_file.display().to_string());
    stack.llm_control.set_slow_ms(1_100);
    let recipe = llm_docs_recipe().replace("deadline_sec: 600", "deadline_sec: 1");
    let started = Instant::now();
    let err = run_recipe(&recipe, config).expect_err("deadline budget breach");
    let elapsed = started.elapsed();
    stack.llm_control.set_slow_ms(0);
    assert_eq!(err.code, "deadline_exceeded", "{err}");
    assert!(elapsed >= Duration::from_millis(900), "{elapsed:?}");
    assert!(elapsed < Duration::from_secs(3), "{elapsed:?}");
    assert_eq!(job_row(&job_id)["status"], "failed");
    assert_eq!(saved_step_names(&stack, &job_id), vec!["analyze"]);
    assert_eq!(stack.all_mrs(101).len(), 0);
    let (spans, _) = read_telemetry(&telemetry_file);
    let job_span = spans
        .iter()
        .find(|span| span["name"] == "runner.job")
        .unwrap();
    assert_eq!(job_span["attributes"]["budget.deadline_sec"], 1);
    assert_eq!(job_span["attributes"]["error.code"], "deadline_exceeded");
    let fail_span = spans
        .iter()
        .find(|span| span["name"] == "runner.step" && span["attributes"]["outcome"] == "error")
        .expect("failed step span");
    assert_eq!(fail_span["attributes"]["error.code"], "deadline_exceeded");
    let _ = std::fs::remove_dir_all(&workspace);
    let _ = std::fs::remove_file(&telemetry_file);

    // Malformed overrides are rejected and defaults remain unchanged.
    let baseline = parse_recipe(&llm_docs_recipe()).unwrap();
    assert_eq!(baseline.budget.max_turns, Some(4));
    assert_eq!(baseline.budget.max_tokens, Some(40_000));
    assert_eq!(baseline.budget.max_cost_usd, Some(1.0));
    assert_eq!(baseline.budget.deadline_sec, Some(600));
    let malformed = vec![
        llm_docs_recipe().replace("max_turns: 4", "max_turns: -1"),
        llm_docs_recipe().replace("max_turns: 4", "max_turns: 0"),
        llm_docs_recipe().replace("max_turns: 4", "max_turns: 1.5"),
        llm_docs_recipe().replace("max_turns: 4", "max_turns: four"),
        llm_docs_recipe().replace("max_tokens: 40000", "max_tokens: 0"),
        llm_docs_recipe().replace("max_tokens: 40000", "max_tokens: -5"),
        llm_docs_recipe().replace("max_cost_usd: 1.0", "max_cost_usd: 0"),
        llm_docs_recipe().replace("max_cost_usd: 1.0", "max_cost_usd: -0.1"),
        llm_docs_recipe().replace("deadline_sec: 600", "deadline_sec: 0"),
        llm_docs_recipe().replace("deadline_sec: 600", "deadline_sec: -1"),
        llm_docs_recipe().replace("deadline_sec: 600", "deadline_sec: 86401"),
        llm_docs_recipe().replace("max_turns: 4", "max_turns: 4\n  unknown_budget: 1"),
    ];
    for recipe in malformed {
        let err = parse_recipe(&recipe).expect_err("malformed override must fail");
        assert_eq!(err.code, "invalid_budget", "{err}");
    }
    let unchanged = parse_recipe(&llm_docs_recipe()).unwrap();
    assert_eq!(unchanged.budget.max_turns, baseline.budget.max_turns);
    assert_eq!(unchanged.budget.max_tokens, baseline.budget.max_tokens);
    assert_eq!(unchanged.budget.max_cost_usd, baseline.budget.max_cost_usd);
    assert_eq!(unchanged.budget.deadline_sec, baseline.budget.deadline_sec);
}

#[test]
fn p1_artifact_limits_are_typed_atomic_and_preserve_resume() {
    let _guard = serial();
    let stack = TestStack::start();
    let (job_id, token) = stack.create_job("llm-docs", "input-p1-artifacts", None);
    let client = OrchestratorClient::new(&format!("http://{}", stack.orch_addr), &token);
    let artifacts = ArtifactHandle {
        client,
        job_id: job_id.clone(),
    };

    // Over single-artifact limit fails typed with no stored row and no step.
    let oversized = vec![b'a'; MAX_ARTIFACT_BYTES + 1];
    let err = artifacts
        .save("huge.log", "verify", "text/plain", &oversized)
        .expect_err("oversized artifact");
    assert_eq!(err.code, "artifact_too_large", "{err}");
    assert!(!err.retryable);
    let row = job_row(&job_id);
    let job_uuid: uuid::Uuid = job_id.parse().unwrap();
    let mut db = db_client();
    assert_eq!(
        db.query_one(
            "SELECT count(*) FROM core.artifacts WHERE job_id=$1",
            &[&job_uuid]
        )
        .unwrap()
        .get::<_, i64>(0),
        0
    );
    assert_eq!(
        stack.trace(&job_id)["steps"].as_array().unwrap().len(),
        0,
        "no step completion visible"
    );
    assert_eq!(row["status"], "running");

    // Exactly 1 MiB is accepted; the 16 MiB per-job cap rejects the 17th MiB atomically.
    let limit = vec![b'b'; MAX_ARTIFACT_BYTES];
    let first = artifacts
        .save("one.log", "verify", "text/plain", &limit)
        .expect("exact limit accepted");
    assert_eq!(first.size_bytes as usize, MAX_ARTIFACT_BYTES);
    assert_eq!(first.sha256.len(), 64);
    for index in 2..=16 {
        let saved = artifacts
            .save(&format!("{index}.log"), "verify", "text/plain", &limit)
            .expect("within 16 MiB job cap");
        assert_eq!(saved.size_bytes as usize, MAX_ARTIFACT_BYTES);
    }
    let err = artifacts
        .save("17.log", "verify", "text/plain", &limit)
        .expect_err("17th MiB exceeds job cap");
    assert_eq!(err.code, "artifact_too_large", "{err}");
    assert!(!err.retryable);
    let count: i64 = db
        .query_one(
            "SELECT count(*) FROM core.artifacts WHERE job_id=$1",
            &[&job_uuid],
        )
        .unwrap()
        .get(0);
    assert_eq!(count, 16, "no partial artifact stored");
    let total: i64 = db
        .query_one(
            "SELECT coalesce(sum(octet_length(content)),0) FROM core.artifacts WHERE job_id=$1",
            &[&job_uuid],
        )
        .unwrap()
        .get(0);
    assert_eq!(total as usize, 16 * MAX_ARTIFACT_BYTES);

    // Engine sandbox step over 1 MiB log fails without saving artifact or step.
    let stack = TestStack::start();
    let (probe_job, probe_token) = stack.create_job("unit-tests", "input-p1-probe", None);
    let workspace = temp_workspace("p1-artifact-probe");
    let config = stack.engine_config(&probe_job, &probe_token, &workspace);
    let err = run_recipe(sandbox_oversize_recipe(), config).expect_err("oversized sandbox log");
    assert_eq!(err.code, "artifact_too_large", "{err}");
    assert_eq!(saved_step_names(&stack, &probe_job).len(), 0);
    let probe_uuid: uuid::Uuid = probe_job.parse().unwrap();
    assert_eq!(
        db.query_one(
            "SELECT count(*) FROM core.artifacts WHERE job_id=$1",
            &[&probe_uuid]
        )
        .unwrap()
        .get::<_, i64>(0),
        0
    );
    assert_eq!(job_row(&probe_job)["status"], "failed");
    assert_eq!(stack.all_mrs(101).len(), 0);
    let _ = std::fs::remove_dir_all(&workspace);
}

#[test]
fn p1_repeated_heartbeat_timeouts_stop_at_cap_without_duplicate_mutation() {
    let _guard = serial();
    let stack = TestStack::start();
    let (job_id, token) = stack.create_job("llm-docs", "input-p1-heartbeat", None);
    let workspace = temp_workspace("p1-heartbeat");
    let heartbeat_calls = Arc::new(AtomicUsize::new(0));
    let calls = heartbeat_calls.clone();
    let (proxy_addr, _proxy) = start_forward_proxy(stack.orch_addr, move |req: &Request| {
        if req.method == "POST" && req.path.ends_with("/heartbeat") {
            calls.fetch_add(1, Ordering::SeqCst);
            return Some((
                503,
                json!({"error": {"code": "orchestrator_unavailable", "message": "heartbeat timeout", "retryable": true, "retry_after_ms": 10}}),
            ));
        }
        None
    });
    stack.llm_control.set_slow_ms(180);
    let telemetry_file = telemetry_path("heartbeat-retry");
    let mut config = stack.engine_config(&job_id, &token, &workspace);
    config.orchestrator_url = format!("http://{proxy_addr}");
    config.heartbeat_interval = Duration::from_millis(20);
    config.telemetry_file = Some(telemetry_file.display().to_string());
    let started = Instant::now();
    let err = run_recipe(&llm_docs_recipe(), config).expect_err("heartbeat retries capped");
    let elapsed = started.elapsed();
    stack.llm_control.set_slow_ms(0);
    assert_eq!(err.code, "orchestrator_unavailable", "{err}");
    assert!(
        elapsed < Duration::from_secs(2),
        "bounded retries must not loop: {elapsed:?}"
    );
    assert_eq!(
        heartbeat_calls.load(Ordering::SeqCst),
        1 + pemo_runner::engine::HEARTBEAT_RETRY_MAX as usize,
        "initial heartbeat + bounded retries only"
    );
    assert_eq!(job_row(&job_id)["status"], "queued");
    assert_eq!(
        job_row(&job_id)["error"]["code"],
        "orchestrator_unavailable"
    );
    assert_eq!(stack.all_mrs(101).len(), 0, "no mutation after timeout");
    assert!(
        !saved_step_names(&stack, &job_id).contains(&"publish_mr".to_string()),
        "mutation steps must not run"
    );
    let (spans, metrics) = read_telemetry(&telemetry_file);
    assert_eq!(
        metrics["runner_retries_total"],
        pemo_runner::engine::HEARTBEAT_RETRY_MAX as f64
    );
    let job_span = spans
        .iter()
        .find(|span| span["name"] == "runner.job")
        .unwrap();
    assert_eq!(job_span["attributes"]["outcome"], "error");
    assert_eq!(
        job_span["attributes"]["error.code"],
        "orchestrator_unavailable"
    );
    let _ = std::fs::remove_dir_all(&workspace);
    let _ = std::fs::remove_file(&telemetry_file);
}
