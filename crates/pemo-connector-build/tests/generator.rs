use pemo_connector_build::ddl::render_ddl;
use pemo_connector_build::{
    check_drift, generate_all, generate_to_dir, parse_manifest, BuildError,
};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

fn manifest_path() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("manifests/gitlab.yaml")
}

fn manifest_value() -> Value {
    let text = std::fs::read_to_string(manifest_path()).expect("read worked manifest");
    serde_yaml::from_str(&text).expect("parse YAML value")
}

fn temp_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "pemo-connector-build-{label}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

fn expect_error(value: Value, detail: &str) {
    let error: BuildError = parse_manifest(&value).expect_err("expected manifest error");
    assert_eq!(error.code, "manifest_invalid", "{error}");
    assert_eq!(error.detail(), detail, "{error}");
}

fn find_operation_mut<'a>(value: &'a mut Value, name: &str) -> &'a mut Value {
    value["operations"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|op| op["name"] == name)
        .expect("operation")
}

#[test]
fn valid_gitlab_manifest_generates_deterministic_full_artifact_set() {
    let manifest = parse_manifest(&manifest_value()).expect("valid manifest");
    let first = generate_all(&manifest).expect("generate");
    let second = generate_all(&manifest).expect("generate again");
    assert_eq!(first, second);
    let expected: Vec<&str> = vec![
        "client.rs",
        "contract_tests.rs",
        "ddl.sql",
        "fixtures.json",
        "manifest.json",
        "schema.json",
        "types.rs",
    ];
    assert_eq!(
        first.keys().map(String::as_str).collect::<Vec<_>>(),
        expected
    );
    let dir_a = temp_dir("a");
    let dir_b = temp_dir("b");
    let files_a = generate_to_dir(&manifest, &dir_a).expect("write a");
    let files_b = generate_to_dir(&manifest, &dir_b).expect("write b");
    assert_eq!(files_a, files_b);
    for name in &files_a {
        assert_eq!(
            std::fs::read(dir_a.join(name)).unwrap(),
            std::fs::read(dir_b.join(name)).unwrap(),
            "artifact {name} must be byte-identical"
        );
    }
    check_drift(&manifest, &dir_a).expect("fresh artifacts match manifest");
    let _ = std::fs::remove_dir_all(dir_a);
    let _ = std::fs::remove_dir_all(dir_b);
}

#[test]
fn invalid_manifests_return_typed_errors_and_write_nothing() {
    let mut unknown = manifest_value();
    unknown
        .as_object_mut()
        .unwrap()
        .insert("bogus".into(), json!(true));
    expect_error(unknown, "unknown_field");

    let mut version = manifest_value();
    version["manifest_version"] = json!(2);
    expect_error(version, "unsupported_version");

    let mut no_entity = manifest_value();
    no_entity.as_object_mut().unwrap().remove("entities");
    expect_error(no_entity, "manifest_invalid");

    let mut bad_output = manifest_value();
    bad_output["operations"][0]["output"] = json!({});
    expect_error(bad_output, "invalid_output");

    let mut unkeyed = manifest_value();
    find_operation_mut(&mut unkeyed, "create_commit")
        .as_object_mut()
        .unwrap()
        .remove("idempotency");
    expect_error(unkeyed.clone(), "unkeyed_mutation_forbidden");

    let mut bad_type = manifest_value();
    bad_type["entities"][0]["fields"]["archived"]["type"] = json!("uuid");
    expect_error(bad_type, "unknown_type");

    let mut duplicate = manifest_value();
    let first_op = duplicate["operations"][0].clone();
    duplicate["operations"]
        .as_array_mut()
        .unwrap()
        .push(first_op);
    expect_error(duplicate, "duplicate_name");

    let mut missing_key = manifest_value();
    missing_key["entities"][0]["stable_key"] = json!(["does_not_exist"]);
    expect_error(missing_key, "manifest_invalid");

    let mut missing_sync_input = manifest_value();
    missing_sync_input["sync"]["inputs"]
        .as_object_mut()
        .unwrap()
        .remove("ref");
    expect_error(missing_sync_input, "missing_field");

    let mut missing_targets = manifest_value();
    missing_targets["sync"]
        .as_object_mut()
        .unwrap()
        .remove("targets");
    expect_error(missing_targets, "manifest_invalid");

    // Validation failures never reach artifact writing; an existing output dir is untouched.
    let out = temp_dir("invalid");
    std::fs::write(out.join("sentinel.txt"), "keep").unwrap();
    let error = parse_manifest(&unkeyed).unwrap_err();
    assert_eq!(error.code, "manifest_invalid");
    assert_eq!(error.detail(), "unkeyed_mutation_forbidden");
    let entries: Vec<String> = std::fs::read_dir(&out)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().to_string())
        .collect();
    assert_eq!(entries, vec!["sentinel.txt".to_string()]);
    let _ = std::fs::remove_dir_all(out);
}

#[test]
fn drift_check_detects_manifest_change_and_tampering() {
    let manifest = parse_manifest(&manifest_value()).unwrap();
    let out = temp_dir("drift");
    generate_to_dir(&manifest, &out).unwrap();
    check_drift(&manifest, &out).unwrap();

    let mut changed_value = manifest_value();
    changed_value["entities"][0]["fields"]["description"] =
        json!({"type": "string", "required": false});
    let changed = parse_manifest(&changed_value).unwrap();
    let error = check_drift(&changed, &out).unwrap_err();
    assert_eq!(error.code, "artifact_drift");

    generate_to_dir(&changed, &out).unwrap();
    check_drift(&changed, &out).unwrap();
    std::fs::write(out.join("types.rs"), "// tampered\n").unwrap();
    let error = check_drift(&changed, &out).unwrap_err();
    assert_eq!(error.code, "artifact_drift");
    let _ = std::fs::remove_dir_all(out);
}

#[test]
fn generated_ddl_exposes_all_entity_fields_and_metadata() {
    let manifest = parse_manifest(&manifest_value()).unwrap();
    let ddl = render_ddl(&manifest);
    assert!(!ddl.contains("DROP "));
    assert!(!ddl.contains("TRUNCATE"));
    assert!(ddl.contains("CREATE SCHEMA IF NOT EXISTS facts;"));
    assert!(ddl.contains("CREATE TABLE IF NOT EXISTS facts.sync_state"));
    let metadata = [
        "entity_key",
        "target_key",
        "record_version",
        "content_hash",
        "first_seen_at",
        "last_seen_at",
        "changed_at",
        "missing_since",
        "is_missing",
        "change_kind",
    ];
    for entity in &manifest.entities {
        let view = format!("facts.{}_{}_v1", manifest.name, entity.name);
        let start = ddl
            .find(&format!("CREATE OR REPLACE VIEW {view} AS SELECT "))
            .unwrap_or_else(|| panic!("view {view} missing"));
        let end = ddl[start..].find(';').map(|pos| start + pos).unwrap();
        let view_sql = &ddl[start..end];
        for field in entity.fields.keys() {
            assert!(
                view_sql.contains(&format!("AS \"{field}\"")),
                "view {view} missing field {field}: {view_sql}"
            );
        }
        for column in metadata {
            assert!(
                view_sql.contains(column),
                "view {view} missing metadata {column}"
            );
        }
        assert!(view_sql.contains("JOIN facts.sync_state s"));
    }
}

#[test]
fn generated_client_requires_idempotency_key_for_every_mutation() {
    let manifest = parse_manifest(&manifest_value()).unwrap();
    let files = generate_all(&manifest).unwrap();
    let client = &files["client.rs"];
    for mutation in manifest
        .operations
        .iter()
        .filter(|op| op.kind == "mutation")
    {
        let signature_start = format!("pub fn {}(", mutation.name);
        let index = client.find(&signature_start).expect("mutation method");
        let line_end = client[index..].find(')').map(|pos| index + pos).unwrap();
        let signature = &client[index..=line_end];
        assert!(
            signature.contains("idempotency_key: IdempotencyKey"),
            "mutation {} lacks IdempotencyKey: {signature}",
            mutation.name
        );
    }
    for read in manifest.operations.iter().filter(|op| op.kind == "read") {
        let signature_start = format!("pub fn {}(", read.name);
        let index = client.find(&signature_start).expect("read method");
        let line_end = client[index..].find(')').map(|pos| index + pos).unwrap();
        let signature = &client[index..=line_end];
        assert!(
            !signature.contains("idempotency_key"),
            "read {} must not require idempotency key: {signature}",
            read.name
        );
    }
    let types = &files["types.rs"];
    assert!(types.contains("pub struct ProjectKey"));
    assert!(types.contains("pub struct MergeRequestKey"));
    assert!(types.contains("pub enum MergeRequestState"));
    assert!(types.contains("Opened"));
    assert!(types.contains("#[serde(rename = \"opened\")]"));
    assert!(!types.contains("rename_all = \"snake_case\""));
    let schema: Value = serde_json::from_str(&files["schema.json"]).unwrap();
    assert_eq!(
        schema["$schema"],
        "https://json-schema.org/draft/2020-12/schema"
    );
    assert_eq!(
        schema["$defs"]["merge_request"]["properties"]["iid"]["type"],
        "integer"
    );
    assert_eq!(
        schema["$defs"]["merge_request"]["properties"]["state"]["type"],
        "string"
    );
    assert_eq!(
        schema["$defs"]["merge_request"]["properties"]["merged_at"]["type"],
        "string"
    );
    assert_eq!(
        schema["$defs"]["merge_request"]["properties"]["merged_at"]["format"],
        "date-time"
    );
    let fixtures: Value = serde_json::from_str(&files["fixtures.json"]).unwrap();
    assert!(fixtures["entities"]["project"]["id"].is_number());
}

#[test]
fn strict_manifest_validation_rejects_bad_values() {
    // LLM block validation.
    let mut llm = manifest_value();
    llm["name"] = json!("llm");
    llm["llm"] = json!({
        "provider": "llm", "model": "pemo-chat",
        "base_url": "http://mock-llm:8080/v1",
        "quotas": {"max_concurrent": 8, "max_tokens_per_job": 200000, "max_cost_usd": 2.0, "deadline_sec": 900},
        "budget_source": "job"
    });
    parse_manifest(&llm).expect("valid llm manifest");
    let mut bad_llm = llm.clone();
    bad_llm["llm"]["budget_source"] = json!("other");
    expect_error(bad_llm, "manifest_invalid");
    let mut bad_llm = llm.clone();
    bad_llm["llm"]["quotas"]["max_concurrent"] = json!("eight");
    expect_error(bad_llm, "manifest_invalid");
    let mut bad_llm = llm.clone();
    bad_llm["llm"]["quotas"]["max_concurrent"] = json!(-1);
    expect_error(bad_llm, "manifest_invalid");
    let mut bad_llm = llm.clone();
    bad_llm["llm"]["quotas"]["max_cost_usd"] = json!(-0.1);
    expect_error(bad_llm, "manifest_invalid");

    // Reconcile grammar.
    let mut bad_reconcile = manifest_value();
    find_operation_mut(&mut bad_reconcile, "create_merge_request")["reconcile"]["result_field"] =
        json!("missing");
    expect_error(bad_reconcile, "invalid_reconcile");
    let mut bad_reconcile = manifest_value();
    find_operation_mut(&mut bad_reconcile, "create_merge_request")["reconcile"]["keys"] =
        json!(["missing"]);
    expect_error(bad_reconcile, "invalid_reconcile");
    let mut bad_reconcile = manifest_value();
    find_operation_mut(&mut bad_reconcile, "create_merge_request")["reconcile"]["lookup_input"] =
        json!({"bogus": "x"});
    expect_error(bad_reconcile, "invalid_reconcile");
    let mut bad_reconcile = manifest_value();
    find_operation_mut(&mut bad_reconcile, "create_commit")["reconcile"]["lookup_key_map"] =
        json!({"name": "missing"});
    expect_error(bad_reconcile, "invalid_reconcile");
    let mut bad_reconcile = manifest_value();
    find_operation_mut(&mut bad_reconcile, "create_merge_request")["reconcile"]["unique"] =
        json!("yes");
    expect_error(bad_reconcile, "invalid_reconcile");
    let mut bad_reconcile = manifest_value();
    find_operation_mut(&mut bad_reconcile, "create_merge_request")["reconcile"]
        ["lookup_operation"] = json!("missing_op");
    expect_error(bad_reconcile, "invalid_reconcile");

    // Operation limits.
    for limits in [
        json!({"max_concurrency": 0}),
        json!({"max_concurrency": "x"}),
        json!({"bogus": 1}),
        json!({"burst": 0}),
    ] {
        let mut bad_limits = manifest_value();
        find_operation_mut(&mut bad_limits, "create_merge_request")["limits"] = limits.clone();
        let detail = if limits.get("bogus").is_some() {
            "unknown_field"
        } else {
            "manifest_invalid"
        };
        expect_error(bad_limits, detail);
    }

    // record_version.
    let mut rv = manifest_value();
    rv["entities"][0]["record_version"] = json!({"field": "id", "fallback": "content_hash"});
    let manifest = parse_manifest(&rv).expect("record_version valid");
    assert_eq!(
        manifest.to_normalized_json()["entities"][0]["record_version"]["fallback"],
        "content_hash"
    );
    let mut bad_rv = manifest_value();
    bad_rv["entities"][0]["record_version"] = json!({"field": "nope"});
    expect_error(bad_rv, "manifest_invalid");
    let mut bad_rv = manifest_value();
    bad_rv["entities"][0]["record_version"] = json!({"fallback": "beta"});
    expect_error(bad_rv, "manifest_invalid");
    let mut bad_rv = manifest_value();
    bad_rv["entities"][0]["record_version"] = json!({"field": "id", "bogus": 1});
    expect_error(bad_rv, "unknown_field");

    // sync.targets[].inputs and sync.inputs types/keys.
    let mut bad_input = manifest_value();
    bad_input["sync"]["targets"][0]["inputs"]["ref"] = json!(5);
    expect_error(bad_input, "manifest_invalid");
    let mut bad_input = manifest_value();
    bad_input["sync"]["targets"][0]["inputs"]["unknown"] = json!("x");
    expect_error(bad_input, "manifest_invalid");
    let mut bad_input = manifest_value();
    bad_input["sync"]["inputs"]["ref"] = json!(null);
    expect_error(bad_input, "manifest_invalid");

    // Strict scalar/list types.
    let mut bad_sync = manifest_value();
    bad_sync["sync"]["page_size"] = json!("big");
    expect_error(bad_sync, "manifest_invalid");
    let mut bad_sync = manifest_value();
    bad_sync["sync"]["allow_empty_full_snapshot"] = json!("yes");
    expect_error(bad_sync, "manifest_invalid");
    let mut bad_list = manifest_value();
    find_operation_mut(&mut bad_list, "list_projects")["output"]["list"] = json!("yes");
    expect_error(bad_list, "invalid_output");
    let mut bad_env = manifest_value();
    find_operation_mut(&mut bad_env, "list_projects")["output"]["envelope_field"] = json!(123);
    expect_error(bad_env, "invalid_output");
    let mut bad_schedule = manifest_value();
    bad_schedule["schedule"] = json!(5);
    expect_error(bad_schedule, "manifest_invalid");
    let mut bad_url = manifest_value();
    bad_url["base_url"] = json!(5);
    expect_error(bad_url, "manifest_invalid");

    // Stable keys: unique and scalar.
    let mut dup_key = manifest_value();
    dup_key["entities"][0]["stable_key"] = json!(["id", "id"]);
    expect_error(dup_key, "manifest_invalid");
    let mut non_scalar = manifest_value();
    non_scalar["entities"][0]["stable_key"] = json!(["id", "actions"]);
    expect_error(non_scalar, "manifest_invalid");

    // Unknown permission.
    let mut bad_permission = manifest_value();
    bad_permission["operations"][0]["permissions"] = json!(["totally_bogus"]);
    expect_error(bad_permission, "unknown_permission");
}

#[test]
fn symbol_collisions_are_rejected() {
    let mut entity_collision = manifest_value();
    let project = entity_collision["entities"][0].clone();
    let mut first = project.clone();
    first["name"] = json!("foo_bar");
    let mut second = project;
    second["name"] = json!("foo__bar");
    entity_collision["entities"]
        .as_array_mut()
        .unwrap()
        .push(first);
    entity_collision["entities"]
        .as_array_mut()
        .unwrap()
        .push(second);
    expect_error(entity_collision, "symbol_collision");

    let mut operation_collision = manifest_value();
    let op = find_operation_mut(&mut operation_collision, "get_project").clone();
    let mut cloned = op;
    cloned["name"] = json!("get__project");
    operation_collision["operations"]
        .as_array_mut()
        .unwrap()
        .push(cloned);
    expect_error(operation_collision, "symbol_collision");
}

#[test]
fn enum_key_and_envelope_field_generation() {
    let mut value = manifest_value();
    value["entities"][3]["stable_key"] = json!(["project_id", "state"]);
    let manifest = parse_manifest(&value).expect("enum stable key valid");
    let files = generate_all(&manifest).unwrap();
    assert!(files["types.rs"].contains("pub state: MergeRequestState"));
    assert!(files["contract_tests.rs"].contains("MergeRequestState::Opened"));

    let mut envelope_value = manifest_value();
    find_operation_mut(&mut envelope_value, "list_projects")["output"]["envelope_field"] =
        json!("projects");
    let manifest = parse_manifest(&envelope_value).expect("envelope field valid");
    let files = generate_all(&manifest).unwrap();
    assert!(files["client.rs"].contains(".get(\"projects\")"));
}

#[test]
fn enum_values_array_schema_and_query_helper_rules() {
    let mut bad_enum = manifest_value();
    bad_enum["entities"][3]["fields"]["state"]["values"] = json!(["in-progress"]);
    expect_error(bad_enum, "manifest_invalid");
    let mut colliding_enum = manifest_value();
    colliding_enum["entities"][3]["fields"]["state"]["values"] = json!(["foo_bar", "foo__bar"]);
    expect_error(colliding_enum, "symbol_collision");

    let mut array_value = manifest_value();
    array_value["entities"][0]["fields"]["tags"] =
        json!({"type": "array<string>", "required": false});
    let array_manifest = parse_manifest(&array_value).expect("array field valid");
    let files = generate_all(&array_manifest).unwrap();
    let schema: Value = serde_json::from_str(&files["schema.json"]).unwrap();
    assert_eq!(
        schema["$defs"]["project"]["properties"]["tags"]["type"],
        "array"
    );
    assert_eq!(
        schema["$defs"]["project"]["properties"]["tags"]["items"]["type"],
        "string"
    );

    let mut path_only = manifest_value();
    find_operation_mut(&mut path_only, "list_merge_requests")["path"] =
        json!("/api/v4/projects/{project_id}/merge_requests?state={state}");
    find_operation_mut(&mut path_only, "get_file")["path"] =
        json!("/api/v4/projects/{project_id}/repository/files/{file_path}?ref={ref}");
    let path_manifest = parse_manifest(&path_only).expect("path-only GET manifest valid");
    let files = generate_all(&path_manifest).unwrap();
    assert!(files["client.rs"].contains("fn query_value"));
}

#[test]
fn sync_input_json_values_and_read_external_id_are_checked() {
    let mut json_input = manifest_value();
    json_input["entities"][2]["fields"]["labels"] =
        json!({"type": "array<string>", "required": false, "source": "input"});
    find_operation_mut(&mut json_input, "get_file")["input"]["labels"] =
        json!({"type": "array<string>", "required": false});
    json_input["sync"]["inputs"]["labels"] = json!(["main"]);
    json_input["sync"]["targets"][0]["inputs"]["labels"] = json!(["override"]);
    parse_manifest(&json_input).expect("array sync input valid");
    let mut bad_json_input = json_input.clone();
    bad_json_input["sync"]["targets"][0]["inputs"]["labels"] = json!("not-array");
    expect_error(bad_json_input, "manifest_invalid");

    let mut read_external = manifest_value();
    find_operation_mut(&mut read_external, "version")["external_id_field"] = json!("version");
    expect_error(read_external, "invalid_output");
    let mut read_external_number = manifest_value();
    find_operation_mut(&mut read_external_number, "version")["external_id_field"] = json!(123);
    expect_error(read_external_number, "invalid_output");
    let mut read_external_null = manifest_value();
    find_operation_mut(&mut read_external_null, "version")["external_id_field"] = json!(null);
    expect_error(read_external_null, "invalid_output");
}

#[test]
fn generated_contract_tests_roundtrip_non_snake_enum_values() {
    let mut value = manifest_value();
    value["entities"][3]["fields"]["state"]["values"] = json!(["opened", "inProgress"]);
    let manifest = parse_manifest(&value).expect("non-snake enum accepted with explicit rename");
    let files = generate_all(&manifest).unwrap();
    assert!(files["types.rs"].contains("#[serde(rename = \"inProgress\")]"));
    assert!(files["contract_tests.rs"]
        .contains("serde_json::to_string(&MergeRequestState::InProgress)"));
    assert!(files["contract_tests.rs"].contains("r###\"\"inProgress\"\"###"));

    let out = temp_dir("non-snake-enum");
    let src = out.join("src");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(src.join("types.rs"), &files["types.rs"]).unwrap();
    std::fs::write(src.join("client.rs"), &files["client.rs"]).unwrap();
    std::fs::write(src.join("contract_tests.rs"), &files["contract_tests.rs"]).unwrap();
    std::fs::write(
        src.join("lib.rs"),
        "pub mod types { include!(\"types.rs\"); }\npub mod client { include!(\"client.rs\"); }\n#[cfg(test)]\nmod contract_tests { include!(\"contract_tests.rs\"); }\n",
    )
    .unwrap();
    std::fs::write(
        out.join("Cargo.toml"),
        "[package]\nname = \"pemo-generated-enum-check\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[dependencies]\nserde = { version = \"1\", features = [\"derive\"] }\nserde_json = \"1\"\n",
    )
    .unwrap();
    let output = std::process::Command::new("cargo")
        .args(["test", "--offline", "--quiet"])
        .current_dir(&out)
        .env("CARGO_TARGET_DIR", out.join("target"))
        .output()
        .expect("run generated contract tests");
    assert!(
        output.status.success(),
        "generated contract tests failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let _ = std::fs::remove_dir_all(out);
}
