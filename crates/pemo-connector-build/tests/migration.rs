use pemo_connector_build::diff::{diff_manifests, render_migration};
use pemo_connector_build::{ddl, parse_manifest, Manifest};
use postgres::{Client, NoTls};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::process::Command;
use std::sync::Mutex;

static SERIAL: Mutex<()> = Mutex::new(());

fn gitlab_value() -> Value {
    let text = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/manifests/gitlab.yaml"
    ))
    .expect("gitlab manifest");
    serde_yaml::from_str(&text).expect("yaml")
}

fn manifest(value: &Value) -> Manifest {
    parse_manifest(value).expect("valid manifest")
}

fn db_url() -> String {
    std::env::var("PEMO_TEST_DATABASE_URL")
        .unwrap_or_else(|_| "postgres://pemo:pemo@127.0.0.1:55432/pemo_test".to_string())
}

fn entity_mut<'a>(value: &'a mut Value, name: &str) -> &'a mut Value {
    value["entities"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|entity| entity["name"] == name)
        .expect("entity present")
}

fn operation_mut<'a>(value: &'a mut Value, name: &str) -> &'a mut Value {
    value["operations"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|operation| operation["name"] == name)
        .expect("operation present")
}

fn field<'a>(value: &'a mut Value, entity: &str, name: &str) -> &'a mut Value {
    entity_mut(value, entity)["fields"]
        .as_object_mut()
        .unwrap()
        .get_mut(name)
        .expect("field present")
}

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "pemo-build-{tag}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn write_yaml(dir: &std::path::Path, name: &str, value: &Value) -> PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, serde_yaml::to_string(value).unwrap()).unwrap();
    path
}

#[test]
fn diff_detects_compatible_and_incompatible_manifest_changes() {
    let old_value = gitlab_value();
    let old = manifest(&old_value);

    // Compatible additions: optional field, enum value, new operation, new entity.
    let mut new_value = old_value.clone();
    entity_mut(&mut new_value, "project")["fields"]["stars"] =
        json!({"type": "int64", "required": false});
    entity_mut(&mut new_value, "merge_request")["fields"]["state"]["values"] =
        json!(["opened", "merged", "closed", "locked"]);
    let mut new_op = operation_mut(&mut new_value, "list_projects").clone();
    new_op["name"] = json!("list_projects_extra");
    new_value["operations"].as_array_mut().unwrap().push(new_op);
    new_value["entities"].as_array_mut().unwrap().push(json!({
        "name": "tag",
        "stable_key": ["project_id", "name"],
        "fields": {
            "project_id": {"type": "int64", "required": true},
            "name": {"type": "string", "required": true}
        }
    }));
    let new = manifest(&new_value);
    let report = diff_manifests(&old, &new);
    assert!(report.compatible, "{}", report.to_json());
    assert!(!report.breaking);
    assert_eq!(report.old_version, old.contract_version);
    let codes: Vec<&str> = report.changes.iter().map(|c| c.code.as_str()).collect();
    assert!(codes.contains(&"field_added"), "{codes:?}");
    assert!(codes.contains(&"enum_values_added"), "{codes:?}");
    assert!(codes.contains(&"operation_added"), "{codes:?}");
    assert!(codes.contains(&"entity_added"), "{codes:?}");
    assert!(report
        .changes
        .iter()
        .filter(|c| c.code == "field_added")
        .all(|c| c.kind == "compatible"));

    // Breaking field type, required without default, enum narrowing,
    // stable key, operation contract and removal changes.
    let mut breaking_value = old_value.clone();
    field(&mut breaking_value, "project", "id")["type"] = json!("string");
    entity_mut(&mut breaking_value, "project")["fields"]["required_new"] =
        json!({"type": "string", "required": true});
    entity_mut(&mut breaking_value, "merge_request")["fields"]["state"]["values"] =
        json!(["opened", "closed"]);
    entity_mut(&mut breaking_value, "branch")["stable_key"] = json!(["project_id", "sha"]);
    operation_mut(&mut breaking_value, "list_projects")["path"] = json!("/api/v4/projects2");
    operation_mut(&mut breaking_value, "version")["input"]["extra"] =
        json!({"type": "string", "required": true});
    operation_mut(&mut breaking_value, "version")["output"]["schema"]["version"]["type"] =
        json!("int64");
    breaking_value["operations"]
        .as_array_mut()
        .unwrap()
        .retain(|operation| {
            !matches!(
                operation["name"].as_str(),
                Some("get_project" | "create_commit")
            )
        });
    breaking_value["entities"]
        .as_array_mut()
        .unwrap()
        .retain(|entity| entity["name"] != "commit");
    let breaking = manifest(&breaking_value);
    let report = diff_manifests(&old, &breaking);
    assert!(!report.compatible);
    assert!(report.breaking);
    let codes: Vec<&str> = report.changes.iter().map(|c| c.code.as_str()).collect();
    for expected in [
        "field_type_changed",
        "enum_values_removed",
        "stable_key_changed",
        "operation_path_changed",
        "operation_output_changed",
        "operation_removed",
        "entity_removed",
    ] {
        assert!(codes.contains(&expected), "missing {expected}: {codes:?}");
    }
    assert!(
        report.changes.iter().any(|c| c.code == "field_added"
            && c.kind == "breaking"
            && c.path.ends_with("required_new")),
        "{:?}",
        report.changes
    );

    // Idempotency contract change is reported.
    let mut idem_value = old_value.clone();
    operation_mut(&mut idem_value, "create_merge_request")["idempotency"]["header"] =
        json!("X-Idempotency-Key2");
    let idem = manifest(&idem_value);
    let report = diff_manifests(&old, &idem);
    assert!(report.breaking);
    assert!(report
        .changes
        .iter()
        .any(|c| c.code == "operation_idempotency_changed"));

    // Major bump allows a breaking change in the report.
    let mut major_value = breaking_value.clone();
    major_value["contract_version"] = json!("2.0.0");
    let major = manifest(&major_value);
    let report = diff_manifests(&old, &major);
    assert!(report.major_bumped);
    assert!(report.compatible, "{}", report.to_json());
    assert!(report.breaking);
    assert!(report
        .changes
        .iter()
        .any(|c| c.code == "major_version_bump"));
}

#[test]
fn cli_diff_gate_and_migration_output_are_deterministic_and_never_partial() {
    let _guard = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let dir = temp_dir("cli");
    let old_value = gitlab_value();
    let old_path = write_yaml(&dir, "old.yaml", &old_value);

    let mut compatible_value = old_value.clone();
    entity_mut(&mut compatible_value, "project")["fields"]["stars"] =
        json!({"type": "int64", "required": false});
    let compatible_path = write_yaml(&dir, "compatible.yaml", &compatible_value);
    let mut breaking_value = compatible_value.clone();
    field(&mut breaking_value, "project", "id")["type"] = json!("string");
    let breaking_path = write_yaml(&dir, "breaking.yaml", &breaking_value);
    let mut major_value = breaking_value.clone();
    major_value["contract_version"] = json!("2.0.0");
    let major_path = write_yaml(&dir, "major.yaml", &major_value);

    let binary = env!("CARGO_BIN_EXE_pemo-connector-build");

    let output = Command::new(binary)
        .args([
            "diff",
            "--old",
            old_path.to_str().unwrap(),
            "--new",
            compatible_path.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["compatible"], true);
    assert!(report["changes"]
        .as_array()
        .unwrap()
        .iter()
        .any(|c| c["code"] == "field_added"));

    let output = Command::new(binary)
        .args([
            "diff",
            "--old",
            old_path.to_str().unwrap(),
            "--new",
            breaking_path.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert_eq!(
        output.status.code(),
        Some(1),
        "incompatible diff must fail the gate"
    );
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["compatible"], false);
    assert!(report["changes"]
        .as_array()
        .unwrap()
        .iter()
        .any(|c| c["code"] == "field_type_changed"));

    // Incompatible migration without major bump is rejected and writes nothing.
    let rejected_path = dir.join("rejected.sql");
    let output = Command::new(binary)
        .args([
            "migrate",
            "--old",
            old_path.to_str().unwrap(),
            "--new",
            breaking_path.to_str().unwrap(),
            "--out",
            rejected_path.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert!(
        !rejected_path.exists(),
        "no partial migration output on failure"
    );
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("incompatible_change_requires_major_bump")
    );

    // Existing output file is not truncated on failure.
    let sentinel = dir.join("existing.sql");
    std::fs::write(&sentinel, "-- previous migration\n").unwrap();
    let output = Command::new(binary)
        .args([
            "migrate",
            "--old",
            old_path.to_str().unwrap(),
            "--new",
            breaking_path.to_str().unwrap(),
            "--out",
            sentinel.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(
        std::fs::read_to_string(&sentinel).unwrap(),
        "-- previous migration\n"
    );

    // Deterministic migration output and major-bump migration succeeds.
    let out_a = dir.join("a.sql");
    let out_b = dir.join("b.sql");
    for out in [&out_a, &out_b] {
        let output = Command::new(binary)
            .args([
                "migrate",
                "--old",
                old_path.to_str().unwrap(),
                "--new",
                major_path.to_str().unwrap(),
                "--out",
                out.to_str().unwrap(),
            ])
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    let sql_a = std::fs::read(&out_a).unwrap();
    let sql_b = std::fs::read(&out_b).unwrap();
    assert_eq!(sql_a, sql_b, "migration output must be byte-deterministic");
    let text = String::from_utf8(sql_a).unwrap();
    assert!(text.contains("CREATE OR REPLACE VIEW facts.gitlab_project_v2"));
    assert!(text.contains("BEGIN;") && text.contains("COMMIT;"));

    // Stdout mode emits identical bytes.
    let output = Command::new(binary)
        .args([
            "migrate",
            "--old",
            old_path.to_str().unwrap(),
            "--new",
            major_path.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(output.status.success());
    assert_eq!(output.stdout, std::fs::read(&out_a).unwrap());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn migration_applies_cleanly_preserves_unrelated_schema_and_rolls_back_partial() {
    let _guard = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut client = Client::connect(&db_url(), NoTls).expect("connect test database");
    client
        .batch_execute(
            "DROP SCHEMA IF EXISTS facts CASCADE; DROP TABLE IF EXISTS public.pemo_unrelated_keep;",
        )
        .unwrap();
    client
        .batch_execute(
            "CREATE TABLE public.pemo_unrelated_keep (id int PRIMARY KEY); INSERT INTO public.pemo_unrelated_keep VALUES (42);",
        )
        .unwrap();

    let old_value = gitlab_value();
    let old = manifest(&old_value);
    client.batch_execute(&ddl::render_ddl(&old)).unwrap();
    client
        .batch_execute(
            "INSERT INTO facts.gitlab_project (entity_key, target_key, record_version, content_hash, payload) \
             VALUES ('101','repository:101','1','hash','{\"id\":101,\"name\":\"orders\",\"path_with_namespace\":\"demo/orders\",\"default_branch\":\"main\",\"web_url\":\"u\",\"archived\":false}'::jsonb); \
             INSERT INTO facts.sync_state (connector, target_key, last_success_run_id, last_success_at, snapshot_complete) \
             VALUES ('gitlab','repository:101',1,now(),true);",
        )
        .unwrap();
    let row = client
        .query_one(
            "SELECT id, name FROM facts.gitlab_project_v1 WHERE entity_key='101'",
            &[],
        )
        .unwrap();
    let id: i64 = row.get(0);
    assert_eq!(id, 101);

    // Compatible change migration adds the optional column via CREATE OR REPLACE VIEW.
    let mut compatible_value = old_value.clone();
    entity_mut(&mut compatible_value, "project")["fields"]["stars"] =
        json!({"type": "int64", "required": false});
    let compatible = manifest(&compatible_value);
    assert!(diff_manifests(&old, &compatible).compatible);
    let migration = render_migration(&old, &compatible).unwrap();
    assert_eq!(migration, render_migration(&old, &compatible).unwrap());
    client.batch_execute(&migration).unwrap();
    let stars: Option<i64> = client
        .query_one(
            "SELECT stars FROM facts.gitlab_project_v1 WHERE entity_key='101'",
            &[],
        )
        .unwrap()
        .get(0);
    assert_eq!(stars, None);
    client.batch_execute(&migration).unwrap();
    assert_eq!(
        client
            .query_one(
                "SELECT count(*) FROM facts.gitlab_project WHERE entity_key='101'",
                &[]
            )
            .unwrap()
            .get::<_, i64>(0),
        1
    );
    assert_eq!(
        client
            .query_one("SELECT id FROM public.pemo_unrelated_keep", &[])
            .unwrap()
            .get::<_, i32>(0),
        42
    );

    // Incompatible change without major bump is refused before SQL output.
    let mut breaking_value = compatible_value.clone();
    field(&mut breaking_value, "project", "id")["type"] = json!("string");
    let breaking = manifest(&breaking_value);
    let error = render_migration(&compatible, &breaking).unwrap_err();
    assert_eq!(error.code, "incompatible_change_requires_major_bump");

    // Major bump with breaking project change and entity removal:
    // creates new v2 view over same base table, retains old v1 view and removed entity table.
    let mut major_value = breaking_value.clone();
    major_value["contract_version"] = json!("2.0.0");
    major_value["entities"]
        .as_array_mut()
        .unwrap()
        .retain(|entity| entity["name"] != "branch");
    major_value["operations"]
        .as_array_mut()
        .unwrap()
        .retain(|operation| {
            !matches!(
                operation["name"].as_str(),
                Some("get_branch" | "create_commit")
            )
        });
    let major = manifest(&major_value);
    let migration = render_migration(&compatible, &major).unwrap();
    assert_eq!(migration, render_migration(&compatible, &major).unwrap());
    client.batch_execute(&migration).unwrap();
    client.batch_execute(&migration).unwrap();
    let base_tables = client
        .query_one(
            "SELECT count(*) FROM information_schema.tables WHERE table_schema='facts' AND table_name='gitlab_project'",
            &[],
        )
        .unwrap()
        .get::<_, i64>(0);
    assert_eq!(base_tables, 1, "no duplicate base table");
    let base_rows = client
        .query_one("SELECT count(*) FROM facts.gitlab_project", &[])
        .unwrap()
        .get::<_, i64>(0);
    assert_eq!(base_rows, 1);
    let v1_type: String = client
        .query_one(
            "SELECT data_type FROM information_schema.columns WHERE table_schema='facts' AND table_name='gitlab_project_v1' AND column_name='id'",
            &[],
        )
        .unwrap()
        .get(0);
    let v2_type: String = client
        .query_one(
            "SELECT data_type FROM information_schema.columns WHERE table_schema='facts' AND table_name='gitlab_project_v2' AND column_name='id'",
            &[],
        )
        .unwrap()
        .get(0);
    assert_eq!(v1_type, "bigint");
    assert_eq!(v2_type, "text");
    let v2_id: String = client
        .query_one(
            "SELECT id FROM facts.gitlab_project_v2 WHERE entity_key='101'",
            &[],
        )
        .unwrap()
        .get(0);
    assert_eq!(v2_id, "101");
    let removed_view = client
        .query_one(
            "SELECT count(*) FROM information_schema.views WHERE table_schema='facts' AND table_name='gitlab_branch_v1'",
            &[],
        )
        .unwrap()
        .get::<_, i64>(0);
    assert_eq!(removed_view, 1, "removed entity historical view retained");
    assert_eq!(
        client
            .query_one("SELECT id FROM public.pemo_unrelated_keep", &[])
            .unwrap()
            .get::<_, i32>(0),
        42
    );

    // Partial failure rollback: new entity aaa is created before the blocker for tag.
    let mut added_value = old_value.clone();
    for name in ["aaa", "tag"] {
        added_value["entities"].as_array_mut().unwrap().push(json!({
            "name": name,
            "stable_key": ["id"],
            "fields": {"id": {"type": "string", "required": true}}
        }));
    }
    let added = manifest(&added_value);
    let migration = render_migration(&old, &added).unwrap();
    client
        .batch_execute("CREATE VIEW facts.gitlab_tag_v1 AS SELECT 1 AS blocker;")
        .unwrap();
    // Rename the existing view out of the way is not needed: CREATE OR REPLACE VIEW
    // with a different column list fails after aaa table/indexes/view were created.
    let failed = client.batch_execute(&migration);
    assert!(
        failed.is_err(),
        "migration must fail at conflicting tag view"
    );
    drop(client);
    let mut check = Client::connect(&db_url(), NoTls).expect("reconnect");
    let leftover_aaa: i64 = check
        .query_one(
            "SELECT count(*) FROM information_schema.tables WHERE table_schema='facts' AND table_name IN ('gitlab_aaa','gitlab_tag')",
            &[],
        )
        .unwrap()
        .get(0);
    assert_eq!(leftover_aaa, 0, "rolled back new entity tables");
    let leftover_view: i64 = check
        .query_one(
            "SELECT count(*) FROM information_schema.views WHERE table_schema='facts' AND table_name='gitlab_aaa_v1'",
            &[],
        )
        .unwrap()
        .get(0);
    assert_eq!(leftover_view, 0, "rolled back new entity view");
    let project_rows: i64 = check
        .query_one("SELECT count(*) FROM facts.gitlab_project_v1", &[])
        .unwrap()
        .get(0);
    assert_eq!(project_rows, 1, "previous schema intact after rollback");
    assert_eq!(
        check
            .query_one("SELECT id FROM public.pemo_unrelated_keep", &[])
            .unwrap()
            .get::<_, i32>(0),
        42
    );
}
