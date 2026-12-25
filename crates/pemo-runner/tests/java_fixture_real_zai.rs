use base64::Engine as _;
use pemo_connector_sdk::server::{start_connector, ConnectorConfig};
use pemo_connectors::llm_spec;
use pemo_mocks::gitlab::BranchState;
use pemo_runner::run_recipe;
use serde_json::json;
use std::collections::BTreeMap;
use std::path::Path;
use std::time::Duration;

mod support;

use support::{db_url, serial, temp_workspace, TestStack, TRIGGER_TOKEN};

const DOCS_RECIPE: &str = include_str!("../../../recipes/llm-docs-java-real.yaml");
const TESTS_RECIPE: &str = include_str!("../../../recipes/unit-tests-java.yaml");

fn seed_java_fixture(stack: &TestStack) {
    let root = std::env::var("PEMO_SIGNATURE_REPO")
        .unwrap_or_else(|_| "fixtures/java-fixture".into());
    let mut files = BTreeMap::new();
    for (path, content) in read_text_files(Path::new(&root), "") {
        let include = path == "src/main/java/ru/atc/rkn/service/signature/api/dto/FileInfoDto.java"
            || path == "src/main/java/ru/atc/rkn/service/signature/api/dto/SignedTextDto.java"
            || path == "src/main/java/ru/atc/rkn/service/signature/api/dto/ValidationDto.java"
            || path == "src/main/java/ru/atc/rkn/service/signature/exception/FileException.java"
            || path == "src/main/java/ru/atc/rkn/service/signature/domain/jcp/RdnType.java";
        if include {
            files.insert(path, content);
        }
    }
    assert!(
        files.len() >= 5,
        "java-fixture snapshot too small: {}",
        files.len()
    );
    let mut guard = stack.mock.state.lock().unwrap_or_else(|e| e.into_inner());
    let project = guard.gitlab.projects.get_mut(&102).expect("project 102");
    project.name = "java-fixture".into();
    project.path_with_namespace = "demo/java-fixture".into();
    project.branches.clear();
    project.branches.insert(
        "main".into(),
        BranchState {
            sha: "c".repeat(40),
            files,
        },
    );
    project.main_history.clear();
    project.mrs.clear();
    project.next_iid = 1;
}

fn read_text_files(root: &Path, relative: &str) -> Vec<(String, String)> {
    let current = if relative.is_empty() {
        root.to_path_buf()
    } else {
        root.join(relative)
    };
    let mut out = Vec::new();
    let Ok(entries) = std::fs::read_dir(&current) else {
        return out;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if name == ".git" || name == "build" || name == "jcp-2.0.41940-A" {
            continue;
        }
        let path = if relative.is_empty() {
            name.clone()
        } else {
            format!("{relative}/{name}")
        };
        if entry.file_type().map(|t| t.is_dir()).unwrap_or(false) {
            out.extend(read_text_files(root, &path));
            continue;
        }
        let is_text = matches!(
            entry.path().extension().and_then(|e| e.to_str()),
            Some("java" | "gradle" | "properties" | "adoc" | "md")
        );
        if !is_text {
            continue;
        }
        if let Ok(content) = std::fs::read_to_string(entry.path()) {
            out.push((path, content));
        }
    }
    out
}

fn mock_file(stack: &TestStack, project: &str, branch: &str, path: &str) -> String {
    let encoded = path.replace('/', "%2F");
    let (status, body) = stack.gitlab_get(&format!(
        "/api/v4/projects/{project}/repository/files/{encoded}?ref={branch}"
    ));
    assert_eq!(status, 200, "fetch {path}: {body}");
    let raw = body["content"].as_str().expect("content");
    String::from_utf8(
        base64::engine::general_purpose::STANDARD
            .decode(raw)
            .expect("base64 content"),
    )
    .expect("utf8 content")
}

fn start_real_llm() -> pemo_connector_sdk::server::ConnectorHandle {
    let key = ["ZAI_API_KEY", "PEMO_LLM_API_KEY"]
        .iter()
        .filter_map(|name| std::env::var(name).ok())
        .find(|value| !value.trim().is_empty())
        .map(|value| value.trim().to_string())
        .unwrap_or_else(|| {
            if std::env::var("PEMO_REAL_ZAI").ok().as_deref() == Some("1") {
                panic!("PEMO_REAL_ZAI=1 requires ZAI_API_KEY or PEMO_LLM_API_KEY");
            }
            panic!("real ZAI credentials are required for this acceptance test");
        });
    let base_url = std::env::var("PEMO_LLM_BASE_URL")
        .unwrap_or_else(|_| "https://api.z.ai/api/coding/paas/v4".into());
    let config = ConnectorConfig {
        addr: "127.0.0.1:0".into(),
        db_url: db_url(),
        secret: "pemo-dev-secret".into(),
        trigger_token: TRIGGER_TOKEN.into(),
        upstream_token: key,
        upstream_host: None,
        base_url: Some(base_url.clone()),
        action_lease_secs: 30,
        max_concurrent: 8,
        endpoint_timeout: Duration::from_secs(120),
        telemetry_file: None,
        telemetry_disabled: true,
    };
    start_connector(llm_spec(Some(base_url)), config).expect("start real connector-llm")
}

fn real_zai_enabled() -> bool {
    matches!(
        std::env::var("PEMO_REAL_ZAI").ok().as_deref(),
        Some("1" | "true" | "yes" | "TRUE" | "YES")
    )
}

#[test]
fn real_zai_llm_docs_and_unit_tests_on_java_fixture() {
    if !real_zai_enabled() {
        eprintln!("skipping real ZAI acceptance; set PEMO_REAL_ZAI=1 with credentials");
        return;
    }
    let _guard = serial();
    let mut stack = TestStack::start();
    seed_java_fixture(&stack);
    let real_llm = start_real_llm();
    stack
        .connector_urls
        .insert("llm".into(), format!("http://{}", real_llm.addr));

    let target = json!({
        "type": "repository",
        "key": "102",
        "service": "java-fixture",
        "language": "java"
    });

    // Real llm-docs run from actual java-fixture Java sources.
    let (docs_job, docs_token) = stack.create_job_for_target(
        "llm-docs-java-real",
        target.clone(),
        "signature-docs-real-1",
        None,
    );
    let docs_workspace = temp_workspace("signature-docs-real");
    let mut docs_config = stack.engine_config(&docs_job, &docs_token, &docs_workspace);
    docs_config.heartbeat_interval = Duration::from_secs(5);
    let docs_outcome = run_recipe(DOCS_RECIPE, docs_config)
        .unwrap_or_else(|err| panic!("real docs run failed: {err:?}"));
    assert_eq!(docs_outcome.status, "succeeded");
    let docs = mock_file(&stack, "102", "main", "docs/llm/overview.md");
    assert!(
        docs.starts_with("# ") && docs.len() > 40,
        "real docs output: {docs:?}"
    );
    assert!(
        !docs.contains("PEMO_LLM_DOCS_FIXTURE") && !docs.contains("Orders service"),
        "mock content leaked into real docs: {docs:?}"
    );
    assert!(
        docs.contains("FileInfoDto")
            && docs.contains("SignedTextDto")
            && docs.contains("ValidationDto"),
        "generated docs must cover the supplied DTOs: {docs:?}"
    );
    assert!(
        docs.chars().count() <= 2500,
        "generated docs exceed concise quality limit: {} chars",
        docs.chars().count()
    );
    assert!(
        !docs.contains("Inferred interaction patterns"),
        "generated docs must not contain speculative sections: {docs:?}"
    );
    let mrs = stack.all_mrs(102);
    assert_eq!(mrs.len(), 1, "docs MRs: {mrs:?}");
    assert_eq!(mrs[0]["state"], "merged");
    assert_eq!(
        mock_file(
            &stack,
            "102",
            "main",
            "src/main/java/ru/atc/rkn/service/signature/domain/jcp/RdnType.java"
        ),
        read_repo_file("src/main/java/ru/atc/rkn/service/signature/domain/jcp/RdnType.java")
    );

    // Reset main history so the tests delta sees the selected source files.
    {
        let mut guard = stack.mock.state.lock().unwrap_or_else(|e| e.into_inner());
        let project = guard.gitlab.projects.get_mut(&102).expect("project 102");
        project.main_history.clear();
        project.mrs.clear();
        project.next_iid = 1;
        let docs_path = "docs/llm/overview.md";
        if let Some(branch) = project.branches.get_mut("main") {
            branch.files.remove(docs_path);
        }
    }

    let (tests_job, tests_token) =
        stack.create_job_for_target("unit-tests-java", target, "signature-tests-real-1", None);
    let tests_workspace = temp_workspace("signature-tests-real");
    let mut tests_config = stack.engine_config(&tests_job, &tests_token, &tests_workspace);
    tests_config.heartbeat_interval = Duration::from_secs(5);
    let tests_outcome = run_recipe(TESTS_RECIPE, tests_config)
        .unwrap_or_else(|err| panic!("real unit-tests run failed: {err:?}"));
    assert_eq!(tests_outcome.status, "succeeded");
    let test_file = mock_file(
        &stack,
        "102",
        "main",
        "src/test/java/ru/atc/rkn/service/signature/domain/jcp/RdnTypeTest.java",
    );
    assert!(test_file.contains("public static void main"), "{test_file}");
    assert!(
        test_file.contains("SUBJECT") && test_file.contains("AssertionError"),
        "generated test must contain concrete assertions: {test_file}"
    );
    assert_eq!(
        mock_file(
            &stack,
            "102",
            "main",
            "src/main/java/ru/atc/rkn/service/signature/domain/jcp/RdnType.java"
        ),
        read_repo_file("src/main/java/ru/atc/rkn/service/signature/domain/jcp/RdnType.java")
    );
    let mrs = stack.all_mrs(102);
    assert_eq!(mrs.len(), 1, "unit-test MRs: {mrs:?}");
    assert_eq!(mrs[0]["state"], "merged");
    let _ = (docs_workspace, tests_workspace);
}

fn read_repo_file(path: &str) -> String {
    let root = std::env::var("PEMO_SIGNATURE_REPO")
        .unwrap_or_else(|_| "fixtures/java-fixture".into());
    std::fs::read_to_string(Path::new(&root).join(path)).expect("read repo source")
}
