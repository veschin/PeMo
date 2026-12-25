use base64::Engine as _;
use pemo_connector_sdk::http;
use pemo_runner::{run_recipe, RunOutcome};
use serde_json::json;
use std::time::Duration;

mod support;

use support::{db_client, temp_workspace, TestStack, FIXTURE_TOKEN};

struct LanguageCase {
    language: &'static str,
    project: &'static str,
    service: &'static str,
    source_path: &'static str,
    source_snippet: &'static str,
    recipe: &'static str,
}

const CASES: [LanguageCase; 6] = [
    LanguageCase {
        language: "python",
        project: "101",
        service: "orders-service",
        source_path: "src/app.py",
        source_snippet: "def total",
        recipe: include_str!("../../../recipes/llm-docs-python.yaml"),
    },
    LanguageCase {
        language: "java",
        project: "102",
        service: "payments-api",
        source_path: "src/main/java/com/demo/Payments.java",
        source_snippet: "class Payments",
        recipe: include_str!("../../../recipes/llm-docs-java.yaml"),
    },
    LanguageCase {
        language: "js-ts",
        project: "103",
        service: "web-console",
        source_path: "src/index.ts",
        source_snippet: "formatOrder",
        recipe: include_str!("../../../recipes/llm-docs-js-ts.yaml"),
    },
    LanguageCase {
        language: "rust",
        project: "104",
        service: "ledger-core",
        source_path: "src/lib.rs",
        source_snippet: "fn balance",
        recipe: include_str!("../../../recipes/llm-docs-rust.yaml"),
    },
    LanguageCase {
        language: "go",
        project: "105",
        service: "inventory-api",
        source_path: "main.go",
        source_snippet: "func Total",
        recipe: include_str!("../../../recipes/llm-docs-go.yaml"),
    },
    LanguageCase {
        language: "ruby",
        project: "106",
        service: "billing-gem",
        source_path: "lib/billing.rb",
        source_snippet: "module Billing",
        recipe: include_str!("../../../recipes/llm-docs-ruby.yaml"),
    },
];

fn run_for(
    stack: &TestStack,
    case: &LanguageCase,
    input_version: &str,
    recipe: &str,
) -> Result<RunOutcome, pemo_runner::RunnerError> {
    let (job_id, token) = stack.create_job_for_target(
        &format!("llm-docs-{}", case.language),
        json!({
            "type": "repository",
            "key": case.project,
            "service": case.service,
            "language": case.language
        }),
        input_version,
        None,
    );
    let workspace = temp_workspace(&format!("{}-{input_version}", case.language));
    let config = stack.engine_config(&job_id, &token, &workspace);
    let outcome = run_recipe(recipe, config);
    let _ = job_id;
    outcome
}

fn mock_file(stack: &TestStack, project: &str, branch: &str, path: &str) -> String {
    let encoded = path.replace('/', "%2F");
    let (status, body) = stack.gitlab_get(&format!(
        "/api/v4/projects/{project}/repository/files/{encoded}?ref={branch}"
    ));
    assert_eq!(status, 200, "fetch {path} from {project}@{branch}: {body}");
    let raw = body["content"].as_str().expect("content");
    String::from_utf8(
        base64::engine::general_purpose::STANDARD
            .decode(raw)
            .expect("base64 content"),
    )
    .expect("utf8 content")
}

#[test]
fn six_language_recipes_read_one_snapshot_send_content_and_publish_once_each() {
    let _guard = support::serial();
    let stack = TestStack::start();
    for case in &CASES {
        let input_version = format!("input-{}", case.language);
        let outcome = run_for(&stack, case, &input_version, case.recipe)
            .unwrap_or_else(|err| panic!("{} failed: {err}", case.language));
        assert_eq!(outcome.status, "succeeded", "{}", case.language);
        assert_eq!(outcome.steps_executed, 6, "{}", case.language);
        assert_eq!(outcome.usage.turns, 1, "{}", case.language);

        let prompt = stack.llm_control.last_prompt.lock().unwrap().clone();
        assert!(
            prompt.contains(case.source_snippet),
            "{} prompt must include actual source content, got: {prompt}",
            case.language
        );
        assert!(
            prompt.contains("PEMO_LLM_DOCS_FIXTURE"),
            "{} prompt fixture marker",
            case.language
        );

        let project: u64 = case.project.parse().unwrap();
        let mrs = stack.all_mrs(project);
        assert_eq!(mrs.len(), 1, "{}: {mrs:?}", case.language);
        assert_eq!(mrs[0]["state"], "merged", "{}", case.language);
        assert!(
            mrs[0]["source_branch"]
                .as_str()
                .unwrap()
                .starts_with(&format!("pemo/llm-docs-{}-", case.language)),
            "{}: {:?}",
            case.language,
            mrs[0]
        );
        let docs = mock_file(&stack, case.project, "main", "docs/llm/overview.md");
        assert!(
            docs.contains("# Orders service"),
            "{} docs: {docs}",
            case.language
        );
        let source = mock_file(&stack, case.project, "main", case.source_path);
        assert!(
            source.contains(case.source_snippet),
            "{} source changed unexpectedly: {source}",
            case.language
        );
    }
    let mut client = db_client();
    let actions: i64 = client
        .query_one(
            "SELECT count(*) FROM core.actions WHERE operation IN ('create_commit','create_merge_request','merge_merge_request')",
            &[],
        )
        .expect("count actions")
        .get(0);
    assert_eq!(actions, 18, "six repos x commit/MR/merge");
}

#[test]
fn language_docs_bad_paths_block_before_any_mr_or_merge() {
    let _guard = support::serial();
    let stack = TestStack::start();
    let case = &CASES[0];
    let base_recipe = case.recipe;

    let scope_recipe = base_recipe.replace("PEMO_LLM_DOCS_FIXTURE", "CANDIDATE_OUTSIDE_SCOPE");
    let scope_err = run_for(&stack, case, "input-scope", &scope_recipe).expect_err("scope error");
    assert_eq!(scope_err.code, "docs_only_violated", "{scope_err}");
    assert_eq!(stack.all_mrs(101).len(), 0);

    let check_recipe = base_recipe.replace("PEMO_LLM_DOCS_FIXTURE", "CANDIDATE_FAILS_CHECK");
    let check_err = run_for(&stack, case, "input-check", &check_recipe).expect_err("check error");
    assert_eq!(check_err.code, "verification_failed", "{check_err}");
    assert_eq!(stack.all_mrs(101).len(), 0);

    let malformed_recipe = base_recipe.replace("PEMO_LLM_DOCS_FIXTURE", "MALFORMED_LLM_OUTPUT");
    let malformed_err =
        run_for(&stack, case, "input-malformed", &malformed_recipe).expect_err("malformed error");
    assert_eq!(malformed_err.code, "invalid_llm_output", "{malformed_err}");
    assert_eq!(stack.all_mrs(101).len(), 0);
    let mut client = db_client();
    let mutation_actions: i64 = client
        .query_one(
            "SELECT count(*) FROM core.actions WHERE operation IN ('create_commit','create_merge_request','merge_merge_request')",
            &[],
        )
        .expect("count actions")
        .get(0);
    assert_eq!(mutation_actions, 0);
}

#[test]
fn snapshot_failure_is_typed_and_creates_no_mutation() {
    let _guard = support::serial();
    let stack = TestStack::start();
    let response = http::request_with_host(
        "POST",
        &format!("http://{}/_admin/injection", stack.mock.addr),
        Some("mock-gitlab"),
        &[
            ("Authorization".into(), format!("Bearer {FIXTURE_TOKEN}")),
            ("Content-Type".into(), "application/json".into()),
        ],
        Some(
            &serde_json::to_vec(
                &json!({"fail": {"host": "mock-gitlab", "count": 1, "status": 503}}),
            )
            .unwrap(),
        ),
        Duration::from_secs(5),
    )
    .expect("inject failure");
    assert_eq!(response.status, 200);
    let err = run_for(&stack, &CASES[0], "input-snapshot-outage", CASES[0].recipe)
        .expect_err("snapshot outage");
    assert_eq!(err.code, "upstream_unavailable", "{err}");
    assert!(err.retryable, "{err}");
    assert_eq!(stack.all_mrs(101).len(), 0);
}
