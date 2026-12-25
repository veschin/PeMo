use pemo_connector_sdk::http::{HttpServer, Request, Response};
use pemo_runner::recipe::parse_recipe;
use serde_json::{json, Value};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

fn source_version_for_key(key: &str) -> String {
    format!("{key:0>64}")
}

fn fixture_app() -> String {
    std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/llm-docs/src/app.py"),
    )
    .expect("fixture app.py")
}

fn recipe_yaml() -> String {
    std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../recipes/unit-tests.yaml"),
    )
    .expect("unit-tests recipe")
}

struct Harness {
    connector_requests: Arc<Mutex<Vec<Value>>>,
    orchestrator_requests: Arc<Mutex<Vec<Value>>>,
    connector_addr: std::net::SocketAddr,
    orchestrator_addr: std::net::SocketAddr,
    _connector: HttpServer,
    _orchestrator: HttpServer,
}

fn start_harness(connector_status: u16) -> Harness {
    let connector_requests: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));
    let captured = connector_requests.clone();
    let app = fixture_app();
    let connector = HttpServer::start("127.0.0.1:0", move |req: &Request| {
        let body: Value = serde_json::from_slice(&req.body).unwrap_or(json!({}));
        captured.lock().unwrap().push(json!({
            "path": req.path,
            "body": body,
        }));
        if connector_status != 200 {
            return Response::json(
                connector_status,
                json!({"error": {
                    "code": if connector_status == 403 { "forbidden" } else { "not_found" },
                    "message": "target outside recipe policy mapping",
                    "retryable": false,
                    "retry_after_ms": 0
                }}),
            );
        }
        if req.path == "/v1/operations/get_source_version" {
            let key = body["target"]["key"].as_str().unwrap_or("");
            return Response::json(
                200,
                json!({"data": {
                    "ref": "main",
                    "base_sha": "1".repeat(40),
                    "source_version": source_version_for_key(key)
                }}),
            );
        }
        Response::json(
            200,
            json!({"data": {
                "project_id": 101,
                "file_path": "src/app.py",
                "ref": "main",
                "content": app,
                "last_commit_id": "1".repeat(40)
            }}),
        )
    })
    .expect("start fake connector");
    let connector_addr = connector.addr;

    let orchestrator_requests: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));
    let captured = orchestrator_requests.clone();
    let request_seq = Arc::new(AtomicUsize::new(0));
    let sequence = request_seq.clone();
    let orchestrator = HttpServer::start("127.0.0.1:0", move |req: &Request| {
        let body: Value = serde_json::from_slice(&req.body).unwrap_or(json!({}));
        captured.lock().unwrap().push(json!({
            "path": req.path,
            "authorization": req.header("authorization").unwrap_or("").to_string(),
            "body": body,
        }));
        let index = sequence.fetch_add(1, Ordering::SeqCst);
        Response::json(
            201,
            json!({
                "job_id": format!("11111111-1111-4111-8111-11111111111{index}"),
                "deduped": false,
                "status": "queued",
                "trace_id": format!("trace-unit-tests-{index}"),
            }),
        )
    })
    .expect("start fake orchestrator");
    let orchestrator_addr = orchestrator.addr;
    Harness {
        connector_requests,
        orchestrator_requests,
        connector_addr,
        orchestrator_addr,
        _connector: connector,
        _orchestrator: orchestrator,
    }
}

struct Run {
    status: Option<i32>,
    summary: Value,
    stderr: String,
}

fn run_trigger_env(harness: &Harness, envs: &[(&str, &str)]) -> Run {
    let mut command = Command::new(env!("CARGO_BIN_EXE_pemo-trigger"));
    command.arg("--once").env_clear();
    let orchestrator_url = format!("http://{}", harness.orchestrator_addr);
    let connector_url = format!("http://{}", harness.connector_addr);
    let mut merged: Vec<(&str, String)> = vec![
        ("PEMO_RECIPE", "unit-tests".to_string()),
        ("PEMO_TARGET_SERVICE", "orders-service".to_string()),
        (
            "PEMO_SERVICE_MAPPINGS",
            "orders-service=101,payments-api=102".to_string(),
        ),
        ("PEMO_ORCHESTRATOR_URL", orchestrator_url),
        ("PEMO_CONNECTOR_GITLAB_URL", connector_url),
        ("PEMO_INTERNAL_SECRET", "pemo-dev-secret".to_string()),
        ("PEMO_TRIGGER_TOKEN", "pemo-trigger-token".to_string()),
    ];
    for (key, value) in envs {
        if let Some(existing) = merged.iter_mut().find(|(name, _)| *name == *key) {
            existing.1 = (*value).to_string();
        } else {
            merged.push((key, (*value).to_string()));
        }
    }
    for (key, value) in &merged {
        command.env(key, value);
    }
    let output = command.output().expect("spawn pemo-trigger");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let line = stdout
        .lines()
        .rev()
        .find(|line| line.trim_start().starts_with('{'))
        .unwrap_or("{}");
    Run {
        status: output.status.code(),
        summary: serde_json::from_str(line).unwrap_or(json!({})),
        stderr: String::from_utf8_lossy(&output.stderr).to_string(),
    }
}

fn run_trigger(harness: &Harness, service: &str, mappings: &str) -> Run {
    run_trigger_env(
        harness,
        &[
            ("PEMO_TARGET_SERVICE", service),
            ("PEMO_SERVICE_MAPPINGS", mappings),
        ],
    )
}

#[test]
fn unit_tests_trigger_computes_src_input_version_and_creates_job() {
    let harness = start_harness(200);
    let run = run_trigger(
        &harness,
        "orders-service",
        "orders-service=101,payments-api=102",
    );
    assert_eq!(run.status, Some(0), "{}", run.stderr);
    let recipe = parse_recipe(&recipe_yaml()).expect("unit-tests recipe parses");
    let expected_version = source_version_for_key("101");
    assert_eq!(run.summary["recipe"], "unit-tests");
    assert_eq!(run.summary["input_version"], expected_version);
    assert_eq!(
        run.summary["job_id"],
        "11111111-1111-4111-8111-111111111110"
    );
    assert_eq!(run.summary["deduped"], false);
    assert_eq!(run.summary["status"], "queued");

    let connector = harness.connector_requests.lock().unwrap();
    assert_eq!(connector.len(), 1, "{connector:?}");
    assert_eq!(connector[0]["path"], "/v1/operations/get_source_version");
    assert_eq!(connector[0]["body"]["target"]["key"], "101");
    assert_eq!(connector[0]["body"]["target"]["service"], "orders-service");
    assert_eq!(connector[0]["body"]["input"]["paths"], "src/**");
    assert_eq!(connector[0]["body"]["input"]["exclude"], "tests/**");
    assert_eq!(connector[0]["body"]["input"]["ref"], "main");
    drop(connector);

    let orchestrator = harness.orchestrator_requests.lock().unwrap();
    assert_eq!(orchestrator.len(), 1, "{orchestrator:?}");
    assert_eq!(orchestrator[0]["path"], "/v1/jobs");
    assert_eq!(
        orchestrator[0]["authorization"],
        "Bearer pemo-trigger-token"
    );
    let body = &orchestrator[0]["body"];
    assert_eq!(body["recipe"], "unit-tests");
    assert_eq!(
        body["target"],
        json!({"type": "repository", "key": "101", "service": "orders-service"})
    );
    assert_eq!(body["input_version"], expected_version);
    assert_eq!(body["image"], "pemo/runner-unit-tests:dev");
    assert_eq!(
        body["budget"],
        json!({"max_turns":4,"max_tokens":40000,"max_cost_usd":1.0,"deadline_sec":600})
    );
    assert_eq!(body["source"], "schedule");
    assert_eq!(recipe.steps.len(), 6);
    assert_eq!(recipe.input_version.paths, vec!["src/**"]);
    assert_eq!(recipe.input_version.output_paths, vec!["tests/**"]);
    assert!(recipe.auto_merge);
}

#[test]
fn missing_or_stale_service_mapping_is_skipped_with_recorded_reason_no_job() {
    // Missing mapping for unknown service.
    let harness = start_harness(200);
    let run = run_trigger(
        &harness,
        "unknown-service",
        "orders-service=101,payments-api=102",
    );
    assert_eq!(run.status, Some(0), "{}", run.stderr);
    assert_eq!(run.summary["recipe"], "unit-tests");
    assert_eq!(run.summary["skipped"], true);
    assert_eq!(run.summary["reason"], "service_mapping_missing");
    assert_eq!(run.summary["service"], "unknown-service");
    assert_eq!(run.summary["status"], "skipped");
    assert!(harness.connector_requests.lock().unwrap().is_empty());
    assert!(harness.orchestrator_requests.lock().unwrap().is_empty());

    // Empty mapped key is treated as missing.
    let harness = start_harness(200);
    let run = run_trigger(&harness, "orders-service", "orders-service=");
    assert_eq!(run.status, Some(0), "{}", run.stderr);
    assert_eq!(run.summary["skipped"], true);
    assert_eq!(run.summary["reason"], "service_mapping_missing");
    assert!(harness.orchestrator_requests.lock().unwrap().is_empty());

    // Mapping points to repository outside the recipe policy -> stale mapping skipped.
    let harness = start_harness(403);
    let run = run_trigger(&harness, "orders-service", "orders-service=102");
    assert_eq!(run.status, Some(0), "{}", run.stderr);
    assert_eq!(run.summary["recipe"], "unit-tests");
    assert_eq!(run.summary["skipped"], true);
    assert_eq!(run.summary["reason"], "service_mapping_stale");
    assert_eq!(run.summary["service"], "orders-service");
    assert_eq!(run.summary["status"], 403);
    {
        let connector = harness.connector_requests.lock().unwrap();
        assert_eq!(connector.len(), 1);
        assert_eq!(connector[0]["path"], "/v1/operations/get_source_version");
        assert_eq!(connector[0]["body"]["target"]["key"], "102");
    }
    assert!(harness.orchestrator_requests.lock().unwrap().is_empty());
    // Give the fake servers a moment to drain any accidental follow-up requests.
    std::thread::sleep(Duration::from_millis(20));
    assert_eq!(harness.connector_requests.lock().unwrap().len(), 1);
    assert!(harness.orchestrator_requests.lock().unwrap().is_empty());
}

#[test]
fn batch_repos_route_languages_and_isolate_bad_entries() {
    let harness = start_harness(200);
    let repos = json!([
        {"project_id": 101, "service": "orders-service", "language": "python"},
        {"project_id": 102, "service": "payments-api", "language": "java"},
        {"project_id": 103, "service": "web-console", "language": "perl"},
        {"project_id": 104, "service": "ledger-core"},
        {"project_id": "105", "service": "inventory-api", "language": "go"},
        {"project_id": 106, "service": "billing-gem", "language": "ruby"}
    ]);
    let run = run_trigger_env(
        &harness,
        &[
            ("PEMO_RECIPE", "llm-docs"),
            ("PEMO_REPOS", &repos.to_string()),
        ],
    );
    assert_eq!(run.status, Some(0), "{}", run.stderr);
    let jobs = run.summary["jobs"].as_array().expect("batch jobs");
    assert_eq!(jobs.len(), 4, "{}", run.summary);
    assert_eq!(
        run.summary["errors"].as_array().unwrap().len(),
        2,
        "{}",
        run.summary
    );
    let languages: Vec<&str> = jobs
        .iter()
        .map(|job| job["language"].as_str().unwrap())
        .collect();
    assert_eq!(languages, vec!["python", "java", "go", "ruby"]);
    for (job, project, service, language) in [
        (&jobs[0], "101", "orders-service", "python"),
        (&jobs[1], "102", "payments-api", "java"),
        (&jobs[2], "105", "inventory-api", "go"),
        (&jobs[3], "106", "billing-gem", "ruby"),
    ] {
        assert_eq!(job["recipe"], format!("llm-docs-{language}"));
        assert_eq!(job["project"], project);
        assert_eq!(job["service"], service);
        assert_eq!(job["language"], language);
        assert_eq!(job["input_version"], source_version_for_key(project));
        assert_eq!(job["target"]["type"], "repository");
        assert_eq!(job["target"]["key"], project);
        assert_eq!(job["target"]["service"], service);
        assert_eq!(job["target"]["language"], language);
    }
    let connector = harness.connector_requests.lock().unwrap();
    assert_eq!(connector.len(), 4, "{connector:?}");
    assert!(connector
        .iter()
        .all(|req| req["path"] == "/v1/operations/get_source_version"));
    assert!(connector
        .iter()
        .all(|req| req["body"]["input"]["file_path"].is_null()));
    let orchestrator = harness.orchestrator_requests.lock().unwrap();
    assert_eq!(orchestrator.len(), 4, "{orchestrator:?}");
    let recipes: Vec<&str> = orchestrator
        .iter()
        .map(|req| req["body"]["recipe"].as_str().unwrap())
        .collect();
    assert_eq!(
        recipes,
        vec![
            "llm-docs-python",
            "llm-docs-java",
            "llm-docs-go",
            "llm-docs-ruby"
        ]
    );
    let images: Vec<&str> = orchestrator
        .iter()
        .map(|req| req["body"]["image"].as_str().unwrap())
        .collect();
    assert_eq!(
        images,
        vec![
            "pemo/runner-llm-docs-python:dev",
            "pemo/runner-llm-docs-java:dev",
            "pemo/runner-llm-docs-go:dev",
            "pemo/runner-llm-docs-ruby:dev"
        ]
    );
    let mut ids: Vec<String> = jobs
        .iter()
        .map(|job| job["job_id"].as_str().unwrap().to_string())
        .collect();
    ids.sort();
    ids.dedup();
    assert_eq!(ids.len(), 4, "each repo gets an independent job id");
}

#[test]
fn malformed_or_empty_batch_fails_before_any_request() {
    let harness = start_harness(200);
    for batch in ["[", "[]", "   "] {
        let run = run_trigger_env(
            &harness,
            &[("PEMO_RECIPE", "llm-docs"), ("PEMO_REPOS", batch)],
        );
        assert_ne!(run.status, Some(0), "batch {batch:?} must fail");
    }
    assert!(harness.connector_requests.lock().unwrap().is_empty());
    assert!(harness.orchestrator_requests.lock().unwrap().is_empty());
}
