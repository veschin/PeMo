mod support;

use pemo_runner::recipe::{parse_recipe, parse_recipe_with_pi, step_input_hash};
use pemo_runner::{run_recipe, RunnerError};
use serde_json::{json, Value};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use support::*;

fn saved_step_names(stack: &TestStack, job_id: &str) -> Vec<String> {
    stack.trace(job_id)["steps"]
        .as_array()
        .map(|steps| {
            steps
                .iter()
                .filter_map(|s| s["name"].as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

#[test]
fn happy_llm_docs_recipe_runs_full_chain_and_trace() {
    let _guard = serial();
    let stack = TestStack::start();
    let (job_id, token) = stack.create_job("llm-docs", "input-v1", None);
    let workspace = temp_workspace("happy");
    let mut config = stack.engine_config(&job_id, &token, &workspace);
    let telemetry_file = std::env::temp_dir().join(format!(
        "pemo-runner-telemetry-{}.jsonl",
        uuid::Uuid::new_v4().simple()
    ));
    config.telemetry_file = Some(telemetry_file.display().to_string());
    let outcome = run_recipe(&llm_docs_recipe(), config).expect("recipe runs");
    assert_eq!(outcome.status, "succeeded");
    assert_eq!(outcome.steps_executed, 6);
    assert_eq!(outcome.steps_replayed, 0);
    assert_eq!(outcome.usage.turns, 1);
    assert!(outcome.usage.tokens >= 120);
    assert!(outcome.usage.cost_usd > 0.0);

    // One docs-only MR merged in the mock GitLab fixture.
    let all = stack.all_mrs(101);
    assert_eq!(all.len(), 1, "{all:?}");
    assert_eq!(all[0]["state"], "merged", "{all:?}");
    assert_eq!(all[0]["source_branch"], "pemo/llm-docs-input-v1");
    // Branch contains the docs update and untouched code.
    let (status, files101) = {
        let branch = all[0]["source_branch"].as_str().unwrap();
        let (s1, file) = stack.gitlab_get(&format!(
            "/api/v4/projects/101/repository/files/docs%2Fllm%2Foverview.md?ref={branch}"
        ));
        assert_eq!(s1, 200);
        let content = base64::Engine::decode(
            &base64::engine::general_purpose::STANDARD,
            file["content"].as_str().unwrap(),
        )
        .unwrap();
        let text = String::from_utf8(content).unwrap();
        assert!(text.starts_with("# Orders service"), "{text}");
        assert!(text.contains("mock llm"), "{text}");
        let (s2, app) = stack.gitlab_get(&format!(
            "/api/v4/projects/101/repository/files/src%2Fapp.py?ref={branch}"
        ));
        assert_eq!(s2, 200);
        let app_text = String::from_utf8(
            base64::Engine::decode(
                &base64::engine::general_purpose::STANDARD,
                app["content"].as_str().unwrap(),
            )
            .unwrap(),
        )
        .unwrap();
        assert!(app_text.contains("def total"), "{app_text}");
        (200, app_text)
    };
    assert_eq!(status, 200);
    assert!(files101.contains("def total"));

    // Trace: six ordered steps, three mutations with action keys, model cost, audit.
    let trace = stack.trace(&job_id);
    assert_eq!(trace["status"], "succeeded", "{trace}");
    assert_eq!(trace["attempt"], 1);
    let names: Vec<String> = saved_step_names(&stack, &job_id);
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
    let actions = trace["actions"].as_array().expect("trace actions");
    let keys: Vec<String> = actions
        .iter()
        .filter_map(|a| a["idempotency_key"].as_str().map(str::to_string))
        .collect();
    assert_eq!(
        keys,
        vec![
            "llm-docs:101:input-v1:commit",
            "llm-docs:101:input-v1:mr",
            "llm-docs:101:input-v1:merge"
        ]
    );
    assert!(trace["usage"]["tokens"].as_u64().unwrap() >= 120);
    assert!(trace["usage"]["cost_usd"].as_f64().unwrap() > 0.0);
    assert_eq!(trace["usage"]["turns"], 1);

    // Verify artifact persisted in PostgreSQL and referenced by the step.
    let verify_step = trace["steps"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["name"] == "verify")
        .unwrap()
        .clone();
    let refs = verify_step["artifact_refs"].as_array().unwrap();
    assert_eq!(refs.len(), 1);
    let artifact_id = refs[0]["artifact_id"].as_str().unwrap();
    let (status, artifact) = {
        use pemo_connector_sdk::http;
        let response = http::request(
            "GET",
            &format!(
                "http://{}/v1/jobs/{job_id}/artifacts/{artifact_id}",
                stack.orch_addr
            ),
            &[("Authorization".into(), format!("Bearer {token}"))],
            None,
            Duration::from_secs(5),
        )
        .unwrap();
        let value: Value = serde_json::from_slice(&response.body).unwrap_or(json!({}));
        (response.status, value)
    };
    assert_eq!(status, 200, "artifact read failed: {artifact}");
    let log_bytes = base64::Engine::decode(
        &base64::engine::general_purpose::STANDARD,
        artifact["content_base64"].as_str().unwrap(),
    )
    .unwrap();
    let log = String::from_utf8(log_bytes).unwrap();
    assert!(log.contains("docs ok"), "{log}");

    // Telemetry spans written for job and steps.
    let telemetry = std::fs::read_to_string(&telemetry_file).unwrap_or_default();
    assert!(telemetry.contains("\"runner.job\""), "{telemetry}");
    assert!(telemetry.contains("\"runner.step\""), "{telemetry}");
    assert!(telemetry.contains("usage.cost_usd"), "{telemetry}");

    // Loop guard: same merge result version dedupes; no new job/pod.
    let submissions_before = stack.executor.submission_count();
    let (dedupe_id, _) = {
        let body = json!({
            "recipe": "llm-docs",
            "target": {"type":"repository","key":"101","service":"orders-service"},
            "input_version": "input-v1",
            "observed_at": "2026-12-24T00:00:00Z",
            "source": "manual"
        });
        use pemo_connector_sdk::http;
        let response = http::request(
            "POST",
            &format!("http://{}/v1/jobs", stack.orch_addr),
            &[("Authorization".into(), format!("Bearer {TRIGGER_TOKEN}"))],
            Some(&serde_json::to_vec(&body).unwrap()),
            Duration::from_secs(5),
        )
        .unwrap();
        let value: Value = serde_json::from_slice(&response.body).unwrap();
        assert_eq!(response.status, 200, "{value}");
        assert_eq!(value["deduped"], true);
        (value["job_id"].as_str().unwrap().to_string(), value)
    };
    assert_eq!(dedupe_id, job_id);
    assert_eq!(stack.executor.submission_count(), submissions_before);
    let _ = std::fs::remove_dir_all(&workspace);
    let _ = std::fs::remove_file(&telemetry_file);
}

#[test]
fn save_failure_after_external_mutation_resumes_without_duplicates() {
    let _guard = serial();
    let stack = TestStack::start();
    let fail_once = Arc::new(AtomicBool::new(true));
    let flag = fail_once.clone();
    let (proxy_addr, _proxy) = start_forward_proxy(stack.orch_addr, move |req| {
        if req.method == "POST" && req.path.ends_with("/steps") && flag.load(Ordering::SeqCst) {
            let body: Value = serde_json::from_slice(&req.body).unwrap_or(json!({}));
            if body["name"] == "publish_commit" {
                flag.store(false, Ordering::SeqCst);
                return Some((
                    503,
                    json!({"error":{"code":"upstream_unavailable","message":"injected save failure","retryable":true,"retry_after_ms":500}}),
                ));
            }
        }
        None
    });
    let (job_id, token) = stack.create_job("llm-docs", "input-save", None);
    let workspace = temp_workspace("save-fail");
    let mut config = stack.engine_config(&job_id, &token, &workspace);
    config.orchestrator_url = format!("http://{proxy_addr}");
    let result = run_recipe(&llm_docs_recipe(), config);
    let err = result.expect_err("save failure must fail the run");
    assert_eq!(err.code, "upstream_unavailable", "{err}");
    assert!(err.retryable);
    let row = job_row(&job_id);
    assert_eq!(row["status"], "queued", "{row}");
    let names = saved_step_names(&stack, &job_id);
    assert_eq!(names, vec!["analyze", "generate", "verify"]);
    assert_eq!(stack.all_mrs(101).len(), 0);
    // The external commit succeeded before the journal save failed.
    let (status, branch) =
        stack.gitlab_get("/api/v4/projects/101/repository/branches/pemo%2Fllm-docs-input-sa");
    assert_eq!(status, 200, "{branch}");
    let commit_sha = branch["commit"]["id"].as_str().unwrap().to_string();

    // Resume attempt 2: completed steps are replayed, external commit is reconciled, one MR.
    let (resumed_id, resumed_token) = stack.resume_job("input-save", "llm-docs");
    assert_eq!(resumed_id, job_id);
    let config = stack.engine_config(&job_id, &resumed_token, &workspace);
    let outcome = run_recipe(&llm_docs_recipe(), config).expect("resume succeeds");
    assert_eq!(outcome.status, "succeeded");
    assert_eq!(outcome.steps_replayed, 3);
    assert_eq!(outcome.steps_executed, 3);
    let row = job_row(&job_id);
    assert_eq!(row["status"], "succeeded", "{row}");
    assert_eq!(row["attempt"], 2);
    let all = stack.all_mrs(101);
    assert_eq!(all.len(), 1, "no duplicate MR after resume: {all:?}");
    assert_eq!(all[0]["state"], "merged");
    let (_, branch_after) =
        stack.gitlab_get("/api/v4/projects/101/repository/branches/pemo%2Fllm-docs-input-sa");
    assert_eq!(branch_after["commit"]["id"].as_str().unwrap(), commit_sha);
    let names = saved_step_names(&stack, &job_id);
    assert_eq!(names.len(), 6);
    let _ = std::fs::remove_dir_all(&workspace);
}

#[test]
fn provider_outage_is_retryable_and_resume_continues_from_failed_step() {
    let _guard = serial();
    let stack = TestStack::start();
    stack.llm_control.fail_next();
    let (job_id, token) = stack.create_job("llm-docs", "input-outage", None);
    let workspace = temp_workspace("outage");
    let config = stack.engine_config(&job_id, &token, &workspace);
    let err = run_recipe(&llm_docs_recipe(), config).expect_err("outage stops pipeline");
    assert_eq!(err.code, "upstream_unavailable", "{err}");
    assert!(err.retryable);
    let row = job_row(&job_id);
    assert_eq!(row["status"], "queued", "{row}");
    assert_eq!(row["error"]["code"], "upstream_unavailable", "{row}");
    assert_eq!(saved_step_names(&stack, &job_id), vec!["analyze"]);
    assert_eq!(stack.all_mrs(101).len(), 0);

    let (_, resumed_token) = stack.resume_job("input-outage", "llm-docs");
    let config = stack.engine_config(&job_id, &resumed_token, &workspace);
    let outcome = run_recipe(&llm_docs_recipe(), config).expect("resume after outage");
    assert_eq!(outcome.steps_replayed, 1);
    assert_eq!(outcome.steps_executed, 5);
    assert_eq!(job_row(&job_id)["status"], "succeeded");
    assert_eq!(stack.all_mrs(101).len(), 1);
    assert_eq!(stack.all_mrs(101)[0]["state"], "merged");
    let _ = std::fs::remove_dir_all(&workspace);
}

#[test]
fn verification_scope_and_failed_check_block_mutation() {
    let _guard = serial();
    // Scope violation: candidate touches src/app.py outside docs/llm.
    let stack = TestStack::start();
    let (job_id, token) = stack.create_job("llm-docs", "input-scope", None);
    let workspace = temp_workspace("scope");
    let mut config = stack.engine_config(&job_id, &token, &workspace);
    config.connector_urls = stack.connector_urls.clone();
    let recipe = llm_docs_recipe().replace(
        "Refresh docs/llm for project $target.key at {analyze.input_version}; marker PEMO_LLM_DOCS_FIXTURE",
        "CANDIDATE_OUTSIDE_SCOPE marker PEMO_LLM_DOCS_FIXTURE",
    );
    let err = run_recipe(&recipe, config).expect_err("scope violation fails");
    assert_eq!(err.code, "docs_only_violated", "{err}");
    assert_eq!(job_row(&job_id)["status"], "failed");
    assert_eq!(job_row(&job_id)["error"]["code"], "docs_only_violated");
    assert_eq!(
        saved_step_names(&stack, &job_id),
        vec!["analyze", "generate"]
    );
    assert_eq!(stack.all_mrs(101).len(), 0);
    let (status, _) =
        stack.gitlab_get("/api/v4/projects/101/repository/branches/pemo%2Fllm-docs-input-sc");
    assert_eq!(status, 404);
    let _ = std::fs::remove_dir_all(&workspace);

    // Failed check: docs check script fails; verify step is recorded passed=false.
    let (job_id, token) = stack.create_job("llm-docs", "input-check", None);
    let workspace = temp_workspace("check-fail");
    let config = stack.engine_config(&job_id, &token, &workspace);
    let recipe = llm_docs_recipe().replace(
        "Refresh docs/llm for project $target.key at {analyze.input_version}; marker PEMO_LLM_DOCS_FIXTURE",
        "CANDIDATE_FAILS_CHECK marker",
    );
    let err = run_recipe(&recipe, config).expect_err("failed check stops before mutation");
    assert_eq!(err.code, "verification_failed", "{err}");
    let row = job_row(&job_id);
    assert_eq!(row["status"], "failed", "{row}");
    assert_eq!(row["error"]["code"], "verification_failed");
    let mut client = db_client();
    let verify_row = client
        .query_one(
            "SELECT output FROM core.job_steps WHERE job_id=($1::text)::uuid AND name='verify'",
            &[&job_id],
        )
        .expect("verify step recorded");
    let verify_output: Value = verify_row.get(0);
    assert_eq!(verify_output["passed"], false, "{verify_output}");
    assert_eq!(stack.all_mrs(101).len(), 0);
    assert_eq!(saved_step_names(&stack, &job_id).len(), 3);
    let _ = std::fs::remove_dir_all(&workspace);
}

#[test]
fn missing_or_mismatched_saved_step_fails_without_mutation() {
    let _guard = serial();
    let stack = TestStack::start();
    use pemo_connector_sdk::http;
    // Mismatched input hash on a saved step.
    let (job_id, token) = stack.create_job("llm-docs", "input-mismatch", None);
    let reference = stack.orch_addr;
    let response = http::request(
        "POST",
        &format!("http://{reference}/v1/jobs/{job_id}/steps"),
        &[("Authorization".into(), format!("Bearer {token}"))],
        Some(
            &serde_json::to_vec(&json!({
                "name": "analyze","seq":1,"input_hash":"deadbeef","output":{"x":1}
            }))
            .unwrap(),
        ),
        Duration::from_secs(5),
    )
    .unwrap();
    assert_eq!(response.status, 201);
    let workspace = temp_workspace("mismatch");
    let config = stack.engine_config(&job_id, &token, &workspace);
    let err = run_recipe(&llm_docs_recipe(), config).expect_err("mismatch fails");
    assert_eq!(err.code, "step_input_mismatch", "{err}");
    assert_eq!(job_row(&job_id)["error"]["code"], "step_input_mismatch");
    assert_eq!(stack.all_mrs(101).len(), 0);
    let _ = std::fs::remove_dir_all(&workspace);

    // Corrupt output hash on a saved step with the correct input hash.
    let (job_id, token) = stack.create_job("llm-docs", "input-corrupt", None);
    let parsed = parse_recipe(&llm_docs_recipe()).unwrap();
    let target = json!({"type":"repository","key":"101","service":"orders-service"});
    let input_hash = step_input_hash(
        &parsed,
        &target,
        "input-corrupt",
        &parsed.steps[0],
        &json!({}),
    );
    let response = http::request(
        "POST",
        &format!("http://{reference}/v1/jobs/{job_id}/steps"),
        &[("Authorization".into(), format!("Bearer {token}"))],
        Some(
            &serde_json::to_vec(&json!({
                "name":"analyze","seq":1,"input_hash":input_hash,
                "output":{"base_sha":"x","input_version":"y","existing_docs":{},"files":[]},
                "output_hash":"bogus"
            }))
            .unwrap(),
        ),
        Duration::from_secs(5),
    )
    .unwrap();
    assert_eq!(response.status, 201);
    let workspace = temp_workspace("corrupt");
    let config = stack.engine_config(&job_id, &token, &workspace);
    let err = run_recipe(&llm_docs_recipe(), config).expect_err("corrupt saved step fails");
    assert_eq!(err.code, "missing_step_output", "{err}");
    assert_eq!(stack.all_mrs(101).len(), 0);
    let _ = std::fs::remove_dir_all(&workspace);
}

#[test]
fn target_lock_lease_and_unexpected_target_guard() {
    let _guard = serial();
    let stack = TestStack::start();
    let (job_id, token) = stack.create_job("llm-docs", "input-lock-a", None);
    // A second job on the same target is rejected while the first is active.
    use pemo_connector_sdk::http;
    let body = json!({
        "recipe":"llm-docs",
        "target":{"type":"repository","key":"101","service":"orders-service"},
        "input_version":"input-lock-b",
        "observed_at":"2026-12-24T00:00:05Z",
        "source":"manual"
    });
    let response = http::request(
        "POST",
        &format!("http://{}/v1/jobs", stack.orch_addr),
        &[("Authorization".into(), format!("Bearer {TRIGGER_TOKEN}"))],
        Some(&serde_json::to_vec(&body).unwrap()),
        Duration::from_secs(5),
    )
    .unwrap();
    let value: Value = serde_json::from_slice(&response.body).unwrap();
    assert_eq!(response.status, 409, "{value}");
    assert_eq!(value["error"]["code"], "target_locked");
    assert_eq!(value["error"]["retryable"], true);

    // Expired lease blocks step execution and leaves no partial state.
    let mut client = db_client();
    client
        .execute(
            "UPDATE core.jobs SET lease_expires_at = now() - interval '1 second' WHERE id=($1::text)::uuid",
            &[&job_id],
        )
        .unwrap();
    let workspace = temp_workspace("lease");
    let config = stack.engine_config(&job_id, &token, &workspace);
    let err = run_recipe(&llm_docs_recipe(), config).expect_err("expired lease blocks runner");
    assert_eq!(err.code, "lease_lost", "{err}");
    assert_eq!(saved_step_names(&stack, &job_id).len(), 0);
    assert_eq!(stack.all_mrs(101).len(), 0);
    let _ = std::fs::remove_dir_all(&workspace);

    // Runner rejects a job target that misses a recipe-required field.
    client
        .execute(
            "UPDATE core.jobs SET status='failed', finished_at=now(), lease_owner=NULL, lease_expires_at=NULL WHERE id=($1::text)::uuid",
            &[&job_id],
        )
        .unwrap();
    let (bad_job, bad_token) = stack.create_job("unit-tests", "input-bad-target", None);
    client
        .execute(
            "UPDATE core.jobs SET target='{\"type\":\"repository\",\"key\":\"101\"}'::jsonb WHERE id=($1::text)::uuid",
            &[&bad_job],
        )
        .unwrap();
    let workspace = temp_workspace("unexpected");
    let config = stack.engine_config(&bad_job, &bad_token, &workspace);
    let err = run_recipe(&llm_docs_recipe(), config).expect_err("missing target field rejected");
    assert_eq!(err.code, "unexpected_target", "{err}");
    assert_eq!(job_row(&bad_job)["error"]["code"], "unexpected_target");
    assert_eq!(stack.all_mrs(101).len(), 0);
    let _ = std::fs::remove_dir_all(&workspace);
}

#[test]
fn budget_overrides_breach_steps_without_mutation() {
    let _guard = serial();
    // Token budget override.
    let stack = TestStack::start();
    let (job_id, token) = stack.create_job("llm-docs", "input-budget-tok", None);
    let workspace = temp_workspace("budget-tokens");
    let config = stack.engine_config(&job_id, &token, &workspace);
    let recipe = llm_docs_recipe().replace("max_tokens: 40000", "max_tokens: 10");
    let err = run_recipe(&recipe, config).expect_err("token budget breach");
    assert_eq!(err.code, "budget_exceeded", "{err}");
    assert_eq!(job_row(&job_id)["status"], "failed");
    assert_eq!(saved_step_names(&stack, &job_id), vec!["analyze"]);
    assert_eq!(stack.all_mrs(101).len(), 0);
    let _ = std::fs::remove_dir_all(&workspace);

    // Cost budget override.
    let (job_id, token) = stack.create_job("llm-docs", "input-budget-cost", None);
    let workspace = temp_workspace("budget-cost");
    let config = stack.engine_config(&job_id, &token, &workspace);
    let recipe = llm_docs_recipe().replace("max_cost_usd: 1.0", "max_cost_usd: 0.000001");
    let err = run_recipe(&recipe, config).expect_err("cost budget breach");
    assert_eq!(err.code, "budget_exceeded", "{err}");
    assert_eq!(stack.all_mrs(101).len(), 0);
    let _ = std::fs::remove_dir_all(&workspace);

    // Invalid budget override is rejected at parse time; existing defaults unchanged.
    let invalid = llm_docs_recipe().replace("max_turns: 4", "max_turns: 0");
    let err = parse_recipe(&invalid).expect_err("invalid budget rejected");
    assert_eq!(err.code, "invalid_budget", "{err}");
    let invalid_unknown =
        llm_docs_recipe().replace("max_turns: 4", "max_turns: 4\n  unknown_field: 1");
    let err = parse_recipe(&invalid_unknown).expect_err("unknown budget field rejected");
    assert_eq!(err.code, "invalid_budget", "{err}");
    let baseline = parse_recipe(&llm_docs_recipe()).unwrap();
    assert_eq!(baseline.budget.max_turns, Some(4));
    assert_eq!(baseline.budget.max_tokens, Some(40_000));
}

#[test]
fn pi_rpc_happy_and_failure_modes() {
    let _guard = serial();
    let stack = TestStack::start();
    let workspace = temp_workspace("pi-happy");
    let (job_id, token) = stack.create_job("unit-tests", "input-pi", None);
    let mut config = stack.engine_config(&job_id, &token, &workspace);
    config.pi_binary = Some(pi_binary_path().display().to_string());
    let recipe = pi_recipe("PEMO_LLM_DOCS_FIXTURE doc json", 10);
    let outcome = run_recipe(&recipe, config.clone()).expect("pi recipe runs");
    assert_eq!(outcome.status, "succeeded");
    assert_eq!(outcome.steps_executed, 3);
    assert!(outcome.usage.turns >= 1);
    assert_eq!(stack.llm_control.calls(), 1);
    assert_eq!(all_mr_counts(&stack), 1);
    let names = saved_step_names(&stack, &job_id);
    assert_eq!(names, vec!["think", "verify", "publish"]);
    let _ = std::fs::remove_dir_all(&workspace);

    // Pi crash, timeout and protocol errors fail without mutation.
    for (marker, expected_code, timeout_sec) in [
        ("MOCK_PI_CRASH", "pi_crashed", 10),
        ("MOCK_PI_TIMEOUT", "pi_timeout", 1),
        ("MOCK_PI_BADLINE", "pi_protocol_error", 10),
    ] {
        let workspace = temp_workspace("pi-fail");
        let (job_id, token) = stack.create_job("unit-tests", &format!("input-pi-{marker}"), None);
        let mut config = stack.engine_config(&job_id, &token, &workspace);
        config.pi_binary = Some(pi_binary_path().display().to_string());
        let recipe = pi_recipe(marker, timeout_sec);
        let err = run_recipe(&recipe, config).expect_err("pi failure stops pipeline");
        assert_eq!(err.code, expected_code, "{marker}: {err}");
        assert_eq!(job_row(&job_id)["status"], "failed");
        assert_eq!(all_mr_counts(&stack), 1, "no mutation on {marker}");
        let _ = std::fs::remove_dir_all(&workspace);
    }

    // Pi enabled requires a Pi image.
    let err = parse_recipe_with_pi(&pi_recipe("x", 5), false).expect_err("pi without image");
    assert_eq!(err.code, "invalid_recipe");
}

fn all_mr_counts(stack: &TestStack) -> usize {
    stack.all_mrs(101).len()
}

#[test]
fn malformed_llm_output_direct_access_and_recipe_validation() {
    let _guard = serial();
    let stack = TestStack::start();
    // Malformed model output.
    let (job_id, token) = stack.create_job("llm-docs", "input-malformed", None);
    let workspace = temp_workspace("malformed");
    let config = stack.engine_config(&job_id, &token, &workspace);
    let recipe = llm_docs_recipe().replace(
        "Refresh docs/llm for project $target.key at {analyze.input_version}; marker PEMO_LLM_DOCS_FIXTURE",
        "MALFORMED_LLM_OUTPUT marker",
    );
    let err = run_recipe(&recipe, config).expect_err("malformed output fails");
    assert_eq!(err.code, "invalid_llm_output", "{err}");
    assert_eq!(
        saved_step_names(&stack, &job_id),
        vec!["analyze"],
        "generate step is not marked done"
    );
    assert_eq!(stack.all_mrs(101).len(), 0);
    let _ = std::fs::remove_dir_all(&workspace);

    // Direct access to an unconfigured connector is a policy violation before any HTTP.
    let (job_id, token) = stack.create_job("llm-docs", "input-policy", None);
    let workspace = temp_workspace("policy");
    let mut config = stack.engine_config(&job_id, &token, &workspace);
    config.connector_urls.remove("jira");
    let recipe = llm_docs_recipe().replace(
        "      - operation: gitlab.get_delta",
        "      - operation: jira.get_issue\n        input: {key: PAY-101}\n      - operation: gitlab.get_delta",
    );
    let err = run_recipe(&recipe, config).expect_err("unconfigured connector blocked");
    assert_eq!(err.code, "policy_violation", "{err}");
    assert_eq!(saved_step_names(&stack, &job_id).len(), 0);
    assert_eq!(stack.all_mrs(101).len(), 0);
    let _ = std::fs::remove_dir_all(&workspace);

    // Unknown step kind / missing verify gate / mismatched step types are rejected at parse.
    let raw_http = llm_docs_recipe().replace("kind: verify", "kind: http");
    let err = parse_recipe(&raw_http).expect_err("unknown kind");
    assert_eq!(err.code, "invalid_recipe");
    let no_gate = r#"recipe_version: 1
name: no-gate
version: 1.0.0
target: {type: repository, required_fields: [key]}
auto_merge: false
loop_guard: true
input_version: {algorithm: sha256, paths: ["src/**"], output_paths: []}
steps:
  - name: publish
    seq: 1
    kind: mutation
    operation: gitlab.create_merge_request
    idempotency_template: "no-gate:101:{input_hash}:mr"
    output_paths: []
    input_mapping: {}
    input: {type: object, properties: {}}
    output: {type: object, properties: {}}
"#;
    let err = parse_recipe(no_gate).expect_err("missing verify gate");
    assert_eq!(err.code, "verification_gate_missing", "{err}");
    let mismatch =
        llm_docs_recipe().replace("required: [candidate_actions]", "required: [missing_field]");
    let err = parse_recipe(&mismatch).expect_err("step type mismatch");
    assert_eq!(err.code, "step_type_mismatch", "{err}");

    // Recipe without Pi runs normally when the Pi binary is absent (covered by happy path);
    // parser still exposes typed recipe accessors.
    let parsed = parse_recipe(&llm_docs_recipe()).unwrap();
    assert_eq!(parsed.name, "llm-docs");
    assert!(parsed.auto_merge);
    assert!(!parsed.pi_enabled);
}

#[test]
fn artifact_mismatch_on_resume_fails_step() {
    let _guard = serial();
    let stack = TestStack::start();
    let (job_id, token) = stack.create_job("llm-docs", "input-artifact", None);
    let workspace = temp_workspace("artifact");
    // Complete fails once so the job stays running with all six steps saved.
    let fail_complete = Arc::new(AtomicBool::new(true));
    let flag = fail_complete.clone();
    let (proxy_addr, _proxy) = start_forward_proxy(stack.orch_addr, move |req| {
        if req.method == "POST"
            && req.path.ends_with("/complete")
            && flag.swap(false, Ordering::SeqCst)
        {
            return Some((
                503,
                json!({"error":{"code":"upstream_unavailable","message":"injected complete failure","retryable":true,"retry_after_ms":500}}),
            ));
        }
        None
    });
    let mut config = stack.engine_config(&job_id, &token, &workspace);
    config.orchestrator_url = format!("http://{proxy_addr}");
    let err = run_recipe(&llm_docs_recipe(), config).expect_err("complete failure");
    assert_eq!(err.code, "upstream_unavailable", "{err}");
    let trace = stack.trace(&job_id);
    assert_eq!(trace["steps"].as_array().unwrap().len(), 6);
    assert_eq!(job_row(&job_id)["status"], "running");
    // Corrupt the verify artifact content in PostgreSQL; resume must reject it.
    let mut client = db_client();
    let verify_ref: Value = trace["steps"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["name"] == "verify")
        .unwrap()["artifact_refs"][0]
        .clone();
    let artifact_id = verify_ref["artifact_id"].as_str().unwrap().to_string();
    client
        .execute(
            "UPDATE core.artifacts SET content = decode('636f72727570746564','hex'), size_bytes = 9 WHERE id=($1::text)::uuid",
            &[&artifact_id],
        )
        .unwrap();
    let config = stack.engine_config(&job_id, &token, &workspace);
    let err = run_recipe(&llm_docs_recipe(), config).expect_err("artifact mismatch fails resume");
    assert_eq!(err.code, "artifact_mismatch", "{err}");
    assert_eq!(job_row(&job_id)["error"]["code"], "artifact_mismatch");
    let _ = std::fs::remove_dir_all(&workspace);
}

#[test]
fn runner_error_mapping_keeps_typed_retry_flags() {
    let err = RunnerError::from_envelope(
        &json!({"error":{"code":"lease_lost","message":"lease lost","retryable":false,"retry_after_ms":0}}),
        409,
    )
    .unwrap();
    assert_eq!(err.code, "lease_lost");
    assert!(!err.retryable);
    assert_eq!(err.status, Some(409));
    let body = err.to_fail_body();
    assert_eq!(body["code"], "lease_lost");
    assert_eq!(body["retryable"], false);
}
