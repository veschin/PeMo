use chrono::Utc;
use pemo_connector_example::{connector_spec, GitlabHooks, GitlabSync, MANIFEST_YAML};
use pemo_connector_sdk::http::{self, HttpServer};
use pemo_connector_sdk::server::ConnectorConfig;
use pemo_connector_sdk::{
    start_connector, ConnectorHandle, ConnectorSpec, FactRecord, SdkError, SyncClient, SyncContext,
    SyncItem, SyncSource,
};
use pemo_core::{mint_jwt, Claims};
use postgres::Client;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant};

static SERIAL: Mutex<()> = Mutex::new(());

fn serial() -> MutexGuard<'static, ()> {
    SERIAL.lock().unwrap_or_else(|e| e.into_inner())
}

fn db_url() -> String {
    std::env::var("PEMO_TEST_DATABASE_URL")
        .unwrap_or_else(|_| "postgres://pemo:pemo@127.0.0.1:55432/pemo_test".to_string())
}

fn db_client() -> Client {
    Client::connect(&db_url(), postgres::NoTls).expect("connect test database")
}

fn reset_db() {
    let mut client = db_client();
    client
        .batch_execute("DROP SCHEMA IF EXISTS core CASCADE; DROP SCHEMA IF EXISTS facts CASCADE;")
        .expect("reset database");
}

fn psql_scalar(sql: &str) -> String {
    let mut client = db_client();
    let row = client.query_one(sql, &[]).expect("query");
    pemo_connector_sdk::store::row_scalar_text(&row, 0)
}

fn test_config() -> ConnectorConfig {
    ConnectorConfig {
        addr: "127.0.0.1:0".into(),
        db_url: db_url(),
        secret: "pemo-dev-secret".into(),
        trigger_token: "pemo-trigger-token".into(),
        upstream_token: "pemo-fixture-token".into(),
        upstream_host: None,
        base_url: None,
        action_lease_secs: 30,
        max_concurrent: 8,
        endpoint_timeout: Duration::from_secs(5),
        telemetry_file: None,
        telemetry_disabled: false,
    }
}

fn start_gitlab_mock() -> (pemo_mocks::MockServer, ConnectorHandle) {
    start_gitlab_mock_with(false, None)
}

fn start_gitlab_mock_with(
    telemetry_disabled: bool,
    telemetry_file: Option<String>,
) -> (pemo_mocks::MockServer, ConnectorHandle) {
    let mock = pemo_mocks::MockServer::start("127.0.0.1:0", None).expect("mock server");
    let mut config = test_config();
    config.base_url = Some(format!("http://{}", mock.addr));
    config.upstream_host = Some("mock-gitlab".into());
    config.telemetry_disabled = telemetry_disabled;
    config.telemetry_file = telemetry_file;
    let handle = start_connector(connector_spec(None), config).expect("start gitlab connector");
    (mock, handle)
}

fn claims(recipe: &str, target: Value) -> Claims {
    Claims {
        iss: "pemo-orchestrator".into(),
        sub: "runner-test-a1".into(),
        job_id: uuid::Uuid::new_v4().to_string(),
        recipe: recipe.into(),
        target,
        exp: (Utc::now() + chrono::Duration::hours(1)).timestamp() as u64,
    }
}

fn repo_target() -> Value {
    json!({"type":"repository","key":"101","service":"orders-service"})
}

fn token_for(recipe: &str, target: Value) -> String {
    let job_id = uuid::Uuid::new_v4();
    let target_type = target["type"].as_str().unwrap_or("repository");
    let target_key = format!("{target_type}:{}", target["key"].as_str().unwrap_or(""));
    let input_version = job_id.to_string();
    let mut client = db_client();
    client
        .execute(
            "INSERT INTO core.jobs (id, recipe, target_type, target_key, target, input_version, observed_at, source, status, attempt, max_attempts, image, limits, budget, trace_id, executor, deadline_at)              VALUES ($1,$2,$3,$4,$5,$6,now(),'manual','succeeded',1,3,'img','{}'::jsonb,'{}'::jsonb,'t','local',now() + interval '1 hour')",
            &[&job_id, &recipe, &target_type, &target_key, &target, &input_version],
        )
        .expect("insert test job");
    let mut claims = claims(recipe, target);
    claims.job_id = job_id.to_string();
    mint_jwt("pemo-dev-secret", &claims).expect("mint")
}

fn call(
    addr: SocketAddr,
    method: &str,
    path: &str,
    token: Option<&str>,
    body: Option<&Value>,
    extra_headers: &[(&str, &str)],
) -> (u16, Value, std::collections::HashMap<String, String>) {
    let mut headers: Vec<(String, String)> = Vec::new();
    if let Some(token) = token {
        headers.push(("Authorization".into(), format!("Bearer {token}")));
    }
    for (k, v) in extra_headers {
        headers.push(((*k).into(), (*v).into()));
    }
    let body_bytes = body.map(|b| serde_json::to_vec(b).unwrap());
    let response = http::request(
        method,
        &format!("http://{addr}{path}"),
        &headers,
        body_bytes.as_deref(),
        Duration::from_secs(10),
    )
    .expect("http request");
    let value = if response.body.is_empty() {
        json!({})
    } else {
        serde_json::from_slice(&response.body)
            .unwrap_or_else(|_| json!({"raw": String::from_utf8_lossy(&response.body).to_string()}))
    };
    (response.status, value, response.headers)
}

fn call_json(
    addr: SocketAddr,
    method: &str,
    path: &str,
    token: Option<&str>,
    body: Option<&Value>,
) -> (u16, Value) {
    let (status, value, _) = call(addr, method, path, token, body, &[]);
    (status, value)
}

fn op_body(target: Value, input: Value) -> Value {
    json!({"target": target, "input": input})
}

fn push_sync(handle: &ConnectorHandle) -> (u16, Value) {
    call_json(
        handle.addr,
        "POST",
        "/v1/sync",
        Some("pemo-trigger-token"),
        Some(&json!({})),
    )
}

fn mock_count(mock: &pemo_mocks::MockServer, path: &str) -> usize {
    let response = http::request_with_host(
        "GET",
        &format!("http://{}{}", mock.addr, path),
        Some("mock-gitlab"),
        &[
            ("Authorization".into(), "Bearer pemo-fixture-token".into()),
            ("PRIVATE-TOKEN".into(), "pemo-fixture-token".into()),
        ],
        None,
        Duration::from_secs(5),
    )
    .expect("mock list");
    let value: Value = serde_json::from_slice(&response.body).unwrap_or(json!([]));
    value.as_array().map(|v| v.len()).unwrap_or(0)
}

struct StagedSource {
    items: Vec<SyncItem>,
    fail: Option<String>,
}

impl SyncSource for StagedSource {
    fn fetch(&self, _client: &SyncClient, ctx: &mut SyncContext) -> Result<(), SdkError> {
        if let Some(message) = &self.fail {
            return Err(SdkError::sync_failed(message.clone()));
        }
        for item in &self.items {
            match item {
                SyncItem::Upsert { entity, payload } => ctx.upsert(
                    entity,
                    FactRecord {
                        entity: entity.clone(),
                        stable_key: BTreeMap::new(),
                        record_version: None,
                        payload: payload.clone(),
                        content_hash: None,
                    },
                )?,
                SyncItem::Cursor(c) => ctx.set_cursor(c.clone()),
                SyncItem::Event(e) => ctx.log(e.clone()),
                SyncItem::Remove { entity, keys } => ctx.remove(entity, keys)?,
            }
        }
        // Upload the staged context to the runtime for commit.
        ctx.set_cursor(ctx.cursor().unwrap_or("v1:eyJwYWdlIjoyfQ").to_string());
        Ok(())
    }
}

const TEST_MANIFEST: &str = r#"
manifest_version: 1
name: testconn
contract_version: 1.0.0
base_url: http://127.0.0.1:1
sync:
  mode: full
  allow_empty_full_snapshot: false
  page_size: 10
  targets:
    - {type: repository, key: "77", service: "test-service"}
entities:
  - name: item
    stable_key: [id]
    fields:
      id: {type: string, required: true}
      value: {type: string, required: true}
operations:
  - name: list_items
    kind: read
    method: GET
    path: /items
    target_scope: global
    permissions: [system:read]
    input: {}
    output: {entity: item, list: true}
  - name: create_item
    kind: mutation
    method: POST
    path: /items
    target_scope: global
    permissions: [system:read]
    external_id_field: id
    idempotency:
      required: true
      header: X-Idempotency-Key
      request_hash: canonical_json
    input:
      id: {type: string, required: true}
      value: {type: string, required: true}
    output: {entity: item}
"#;

fn start_test_connector(
    manifest: &str,
    source: Arc<dyn SyncSource>,
    base_url: Option<String>,
    max_concurrent: usize,
    timeout: Duration,
) -> ConnectorHandle {
    start_test_connector_with(
        manifest,
        source,
        base_url,
        max_concurrent,
        timeout,
        false,
        None,
    )
}

#[allow(clippy::too_many_arguments)]
fn start_test_connector_with(
    manifest: &str,
    source: Arc<dyn SyncSource>,
    base_url: Option<String>,
    max_concurrent: usize,
    timeout: Duration,
    telemetry_disabled: bool,
    telemetry_file: Option<String>,
) -> ConnectorHandle {
    let value: Value = serde_yaml::from_str(manifest).expect("manifest yaml");
    let parsed = pemo_connector_build::parse_manifest(&value).expect("valid manifest");
    let files = pemo_connector_build::generate_all(&parsed).expect("generate artifacts");
    let ddl = files["ddl.sql"].clone();
    let manifest_owned = manifest.to_string();
    let mut config = test_config();
    config.base_url = base_url;
    config.max_concurrent = max_concurrent;
    config.endpoint_timeout = timeout;
    config.telemetry_disabled = telemetry_disabled;
    config.telemetry_file = telemetry_file;
    start_connector(
        ConnectorSpec {
            manifest_yaml: manifest_owned,
            ddl_sql: ddl,
            hooks: Arc::new(GitlabHooks),
            sync_source: source,
            base_url: None,
        },
        config,
    )
    .expect("start test connector")
}

fn upsert_item(id: &str, value: &str) -> SyncItem {
    SyncItem::Upsert {
        entity: "item".into(),
        payload: json!({"id": id, "value": value}),
    }
}

#[test]
fn sync_is_atomic_idempotent_and_reads_views() {
    let _guard = serial();
    reset_db();
    let (mock, handle) = start_gitlab_mock();

    let (status, body) = push_sync(&handle);
    assert_eq!(status, 200, "{body}");
    let runs = body["runs"].as_array().expect("runs array");
    assert_eq!(runs.len(), 2, "one run per sync target");
    assert_eq!(runs[0]["target_key"], "repository:101");
    assert_eq!(runs[1]["target_key"], "repository:102");
    assert_eq!(runs[0]["counts"]["new"], 2, "project + main branch");
    assert!(runs[0]["cursor_after"].is_null());

    let token = token_for("llm-docs", repo_target());
    let (status, facts) = call_json(
        handle.addr,
        "GET",
        "/v1/facts/project?target=repository:101",
        Some(&token),
        None,
    );
    assert_eq!(status, 200, "{facts}");
    let items = facts["items"].as_array().unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["id"], 101);
    assert_eq!(items[0]["change_kind"], "new");
    assert_eq!(items[0]["is_missing"], false);
    assert_eq!(items[0]["target_key"], "repository:101");
    for meta in [
        "entity_key",
        "target_key",
        "record_version",
        "content_hash",
        "first_seen_at",
        "last_seen_at",
        "changed_at",
        "missing_since",
        "change_kind",
        "is_missing",
    ] {
        assert!(
            items[0].get(meta).is_some(),
            "missing metadata column {meta}"
        );
    }

    let (status, branch_facts) = call_json(
        handle.addr,
        "GET",
        "/v1/facts/branch?target=repository:102",
        Some(&token),
        None,
    );
    assert_eq!(status, 200, "{branch_facts}");
    assert_eq!(branch_facts["items"][0]["name"], "main");

    // Second identical sync: zero new/changed rows, same keys.
    let (status, body2) = push_sync(&handle);
    assert_eq!(status, 200, "{body2}");
    let second = body2["runs"].as_array().unwrap();
    assert_eq!(second[0]["counts"]["new"], 0);
    assert_eq!(second[0]["counts"]["changed"], 0);
    assert_eq!(second[0]["counts"]["seen"], 2);

    let before_hash = psql_scalar("SELECT content_hash FROM facts.gitlab_project WHERE entity_key=(SELECT entity_key FROM facts.gitlab_project LIMIT 1)");
    let (status, body3) = push_sync(&handle);
    assert_eq!(status, 200, "{body3}");
    let after_hash = psql_scalar("SELECT content_hash FROM facts.gitlab_project WHERE entity_key=(SELECT entity_key FROM facts.gitlab_project LIMIT 1)");
    assert_eq!(before_hash, after_hash);
    assert!(mock_count(&mock, "/api/v4/projects/101/merge_requests?state=opened") == 0);

    // Run log recorded for every target.
    let runs_count = psql_scalar("SELECT count(*)::text FROM core.connector_runs WHERE connector='gitlab' AND status='succeeded'");
    assert_eq!(runs_count, "6");
}

#[test]
fn failed_sync_rolls_back_facts_and_records_failure() {
    let _guard = serial();
    reset_db();
    let (_mock, handle) = start_gitlab_mock();
    let (status, _) = push_sync(&handle);
    assert_eq!(status, 200);
    let project_count_before = psql_scalar("SELECT count(*)::text FROM facts.gitlab_project");
    let hash_before =
        psql_scalar("SELECT content_hash FROM facts.gitlab_project ORDER BY entity_key LIMIT 1");

    // Point a connector at a dead upstream: every external call fails.
    let dead = pemo_connector_sdk::http::HttpServer::start("127.0.0.1:0", |_req| {
        pemo_connector_sdk::http::Response::json(503, json!({"message":"503 Service Unavailable"}))
    })
    .unwrap();
    let mut config = test_config();
    config.base_url = Some(format!("http://{}", dead.addr));
    config.upstream_host = Some("mock-gitlab".into());
    let failing = start_connector(connector_spec(None), config).unwrap();
    let (status, body) = push_sync(&failing);
    assert_eq!(status, 503, "{body}");
    assert_eq!(body["error"]["code"], "upstream_unavailable");
    assert_eq!(body["error"]["retryable"], true);

    let project_count_after = psql_scalar("SELECT count(*)::text FROM facts.gitlab_project");
    let hash_after =
        psql_scalar("SELECT content_hash FROM facts.gitlab_project ORDER BY entity_key LIMIT 1");
    assert_eq!(project_count_before, project_count_after);
    assert_eq!(hash_before, hash_after);
    let failed_runs = psql_scalar("SELECT count(*)::text FROM core.connector_runs WHERE connector='gitlab' AND status='failed'");
    assert!(failed_runs.parse::<i64>().unwrap() >= 1);
    let cursor_rows =
        psql_scalar("SELECT count(*)::text FROM facts.sync_state WHERE connector='gitlab'");
    assert_eq!(cursor_rows, "2", "no extra sync state from the failed run");
}

#[test]
fn sync_duplicate_conflict_empty_snapshot_and_crash_commit_nothing() {
    let _guard = serial();
    reset_db();

    // Seed good data with a valid source.
    let seed_source = Arc::new(StagedSource {
        items: vec![upsert_item("1", "one")],
        fail: None,
    });
    let seed = start_test_connector(TEST_MANIFEST, seed_source, None, 8, Duration::from_secs(2));
    let (status, body) = push_sync(&seed);
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["runs"][0]["counts"]["new"], 1);
    let hash_before = psql_scalar("SELECT content_hash FROM facts.testconn_item");
    let run_success_before = psql_scalar("SELECT count(*)::text FROM core.connector_runs WHERE connector='testconn' AND status='succeeded'");

    // Duplicate key with conflicting content in one batch.
    let conflict = start_test_connector(
        TEST_MANIFEST,
        Arc::new(StagedSource {
            items: vec![upsert_item("1", "one"), upsert_item("1", "two")],
            fail: None,
        }),
        None,
        8,
        Duration::from_secs(2),
    );
    let (status, body) = push_sync(&conflict);
    assert_eq!(status, 409, "{body}");
    assert_eq!(body["error"]["code"], "duplicate_key_conflict");
    assert_eq!(
        psql_scalar("SELECT content_hash FROM facts.testconn_item"),
        hash_before
    );
    assert_eq!(
        psql_scalar("SELECT count(*)::text FROM facts.testconn_item"),
        "1"
    );

    // Empty full snapshot.
    let empty = start_test_connector(
        TEST_MANIFEST,
        Arc::new(StagedSource {
            items: vec![],
            fail: None,
        }),
        None,
        8,
        Duration::from_secs(2),
    );
    let (status, body) = push_sync(&empty);
    assert_eq!(status, 422, "{body}");
    assert_eq!(body["error"]["code"], "empty_snapshot");
    assert_eq!(
        psql_scalar("SELECT missing_since IS NULL FROM facts.testconn_item"),
        "true"
    );

    // Crash before commit: staged writes never become visible.
    let crash = start_test_connector(
        TEST_MANIFEST,
        Arc::new(StagedSource {
            items: vec![upsert_item("2", "two")],
            fail: Some("simulated crash before commit".into()),
        }),
        None,
        8,
        Duration::from_secs(2),
    );
    let (status, body) = push_sync(&crash);
    assert_eq!(status, 422, "{body}");
    assert_eq!(body["error"]["code"], "sync_failed");
    assert_eq!(
        psql_scalar("SELECT count(*)::text FROM facts.testconn_item"),
        "1"
    );
    assert_eq!(
        psql_scalar("SELECT count(*)::text FROM core.connector_runs WHERE connector='testconn' AND status='succeeded'"),
        run_success_before
    );
    let failed = psql_scalar("SELECT count(*)::text FROM core.connector_runs WHERE connector='testconn' AND status='failed'");
    assert!(failed.parse::<i64>().unwrap() >= 2);
}

#[test]
fn cursor_invalid_and_abandoned_runs() {
    let _guard = serial();
    reset_db();
    let source = Arc::new(StagedSource {
        items: vec![upsert_item("1", "one")],
        fail: None,
    });
    let handle = start_test_connector(TEST_MANIFEST, source, None, 8, Duration::from_secs(2));
    let (status, _) = push_sync(&handle);
    assert_eq!(status, 200);

    // Valid cursor was produced by the test source (v1:...). Replace with malformed.
    let cursor_now = psql_scalar("SELECT cursor FROM facts.sync_state WHERE connector='testconn'");
    assert!(cursor_now.starts_with("v1:"), "{cursor_now}");
    let mut client = db_client();
    client
        .execute(
            "UPDATE facts.sync_state SET cursor='garbage' WHERE connector='testconn'",
            &[],
        )
        .unwrap();
    let (status, body) = push_sync(&handle);
    assert_eq!(status, 422, "{body}");
    assert_eq!(body["error"]["code"], "cursor_invalid");
    assert_eq!(
        psql_scalar("SELECT count(*)::text FROM facts.testconn_item"),
        "1"
    );

    // Abandoned running run older than five minutes becomes failed.
    client
        .execute(
            "UPDATE facts.sync_state SET cursor='v1:eyJwYWdlIjoyfQ' WHERE connector='testconn'",
            &[],
        )
        .unwrap();
    client
        .execute(
            "INSERT INTO core.connector_runs (connector, status, started_at, counts_json) \
             VALUES ('testconn','running', now() - interval '10 minutes', '{}'::jsonb)",
            &[],
        )
        .unwrap();
    let (status, body) = push_sync(&handle);
    assert_eq!(status, 200, "{body}");
    let abandoned = psql_scalar(
        "SELECT count(*)::text FROM core.connector_runs WHERE connector='testconn' AND status='failed' AND error_json->>'code'='abandoned'",
    );
    assert_eq!(abandoned, "1");
}

#[test]
fn full_sync_marks_absent_rows_missing_and_reappearance_changed() {
    let _guard = serial();
    reset_db();
    let source = Arc::new(StagedSource {
        items: vec![upsert_item("1", "one"), upsert_item("2", "two")],
        fail: None,
    });
    let handle = start_test_connector(TEST_MANIFEST, source, None, 8, Duration::from_secs(2));
    assert_eq!(push_sync(&handle).0, 200);

    // Second sync only contains item 1: item 2 becomes missing.
    let handle2 = start_test_connector(
        TEST_MANIFEST,
        Arc::new(StagedSource {
            items: vec![upsert_item("1", "one")],
            fail: None,
        }),
        None,
        8,
        Duration::from_secs(2),
    );
    let (status, body) = push_sync(&handle2);
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["runs"][0]["counts"]["missing"], 1);
    let token = token_for("llm-docs", repo_target());
    let (status, facts) = call_json(
        handle2.addr,
        "GET",
        "/v1/facts/item?change_kind=missing",
        Some(&token),
        None,
    );
    assert_eq!(status, 200, "{facts}");
    assert_eq!(facts["items"].as_array().unwrap().len(), 1);
    assert_eq!(facts["items"][0]["id"], "2");
    assert_eq!(facts["items"][0]["is_missing"], true);

    // Item 2 reappears with the same content: missing cleared and counted changed.
    let (status, body) = push_sync(&handle);
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["runs"][0]["counts"]["changed"], 1);
    let (status, facts) = call_json(
        handle.addr,
        "GET",
        "/v1/facts/item?change_kind=changed",
        Some(&token),
        None,
    );
    assert_eq!(status, 200, "{facts}");
    let changed = facts["items"].as_array().unwrap();
    assert!(changed
        .iter()
        .any(|i| i["id"] == "2" && i["is_missing"] == false));
}

#[test]
fn operations_read_mapping_and_permissions() {
    let _guard = serial();
    reset_db();
    let (_mock, handle) = start_gitlab_mock();
    let token = token_for("llm-docs", repo_target());

    // Unauthenticated is rejected.
    let (status, body) = call_json(handle.addr, "GET", "/v1/operations", None, None);
    assert_eq!(status, 401, "{body}");
    assert_eq!(body["error"]["code"], "unauthorized");

    let (status, body) = call_json(handle.addr, "GET", "/v1/operations", Some(&token), None);
    assert_eq!(status, 200, "{body}");
    let names: Vec<&str> = body["operations"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|o| o["name"].as_str())
        .collect();
    for required in [
        "version",
        "list_projects",
        "get_project",
        "get_branch",
        "get_file",
        "create_commit",
        "create_merge_request",
        "list_merge_requests",
        "merge_merge_request",
    ] {
        assert!(names.contains(&required), "operation {required} missing");
    }

    let (status, body) = call_json(
        handle.addr,
        "POST",
        "/v1/operations/version",
        Some(&token),
        Some(&op_body(repo_target(), json!({}))),
    );
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["data"]["version"], "18.11.15");
    assert_eq!(body["replayed"], false);

    let (status, body) = call_json(
        handle.addr,
        "POST",
        "/v1/operations/get_file",
        Some(&token),
        Some(&op_body(
            repo_target(),
            json!({"project_id":101,"file_path":"src/app.py"}),
        )),
    );
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["data"]["project_id"], 101);
    assert_eq!(body["data"]["ref"], "main");
    assert!(body["data"]["content"]
        .as_str()
        .unwrap()
        .contains("def total"));
    assert!(!body["data"]["content"]
        .as_str()
        .unwrap()
        .contains("ZGVmIHRvdGFs"));

    let (status, body) = call_json(
        handle.addr,
        "POST",
        "/v1/operations/list_projects",
        Some(&token),
        Some(&op_body(repo_target(), json!({}))),
    );
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["data"]["items"].as_array().unwrap().len(), 6);
    assert!(body["data"].get("next_cursor").is_some());

    // Unknown op and malformed input.
    let (status, body) = call_json(
        handle.addr,
        "POST",
        "/v1/operations/nope",
        Some(&token),
        Some(&op_body(repo_target(), json!({}))),
    );
    assert_eq!(status, 404, "{body}");
    assert_eq!(body["error"]["code"], "unknown_operation");

    let (status, body) = call_json(
        handle.addr,
        "POST",
        "/v1/operations/get_project",
        Some(&token),
        Some(&op_body(
            repo_target(),
            json!({"project_id":"not-a-number","extra":1}),
        )),
    );
    assert_eq!(status, 400, "{body}");
    assert_eq!(body["error"]["code"], "invalid_input");
    assert!(!body["error"]["details"].as_array().unwrap().is_empty());

    // Target binding mismatch rejects before any external call.
    let (status, body) = call_json(
        handle.addr,
        "POST",
        "/v1/operations/get_project",
        Some(&token),
        Some(&op_body(repo_target(), json!({"project_id":102}))),
    );
    assert_eq!(status, 422, "{body}");
    assert_eq!(body["error"]["code"], "target_mismatch");

    // Recipe policy denial.
    let denied = token_for("confluence-rag", json!({"type":"space","key":"DOCS"}));
    let (status, body) = call_json(
        handle.addr,
        "POST",
        "/v1/operations/get_project",
        Some(&denied),
        Some(&op_body(
            json!({"type":"space","key":"DOCS"}),
            json!({"project_id":101}),
        )),
    );
    assert_eq!(status, 403, "{body}");
    assert_eq!(body["error"]["code"], "forbidden");

    // Untrusted content cannot widen the target: request on 101 for 102 mapping.
    let wrong_target = token_for("llm-docs", repo_target());
    let (status, body) = call_json(
        handle.addr,
        "POST",
        "/v1/operations/get_project",
        Some(&wrong_target),
        Some(&op_body(
            json!({"type":"repository","key":"102","service":"payments-api"}),
            json!({"project_id":102}),
        )),
    );
    assert_eq!(status, 422, "{body}");
    assert_eq!(body["error"]["code"], "target_mismatch");
}

#[test]
fn mutation_idempotency_conflict_reconcile_and_audit() {
    let _guard = serial();
    reset_db();
    let (mock, handle) = start_gitlab_mock();
    let token = token_for("llm-docs", repo_target());
    let input = json!({
        "project_id": 101,
        "source_branch": "pemo/llm-docs-test",
        "target_branch": "main",
        "title": "Update docs",
        "description": "Automated"
    });

    // Missing idempotency key is rejected without external call or journal row.
    let (status, body) = call_json(
        handle.addr,
        "POST",
        "/v1/operations/create_merge_request",
        Some(&token),
        Some(&op_body(repo_target(), input.clone())),
    );
    assert_eq!(status, 400, "{body}");
    assert_eq!(body["error"]["code"], "idempotency_key_required");
    assert_eq!(
        mock_count(&mock, "/api/v4/projects/101/merge_requests?state=opened"),
        0
    );
    assert_eq!(psql_scalar("SELECT count(*)::text FROM core.actions"), "0");

    let (status, body, _headers) = call(
        handle.addr,
        "POST",
        "/v1/operations/create_merge_request",
        Some(&token),
        Some(&op_body(repo_target(), input.clone())),
        &[
            ("X-Idempotency-Key", "llm-docs:101:abc:mr"),
            (
                "traceparent",
                "00-0123456789abcdef0123456789abcdef-1111111111111111-01",
            ),
        ],
    );
    assert_eq!(status, 201, "{body}");
    assert_eq!(body["replayed"], false);
    assert_eq!(body["external_id"], "1");
    assert_eq!(body["data"]["iid"], 1);
    assert_eq!(body["data"]["project_id"], 101);
    assert_eq!(body["data"]["title"], "Update docs");
    assert_eq!(body["trace_id"], "0123456789abcdef0123456789abcdef");
    let audit_id = body["audit_id"].as_str().unwrap().to_string();
    assert_eq!(
        mock_count(&mock, "/api/v4/projects/101/merge_requests?state=opened"),
        1
    );
    assert_eq!(
        psql_scalar("SELECT count(*)::text FROM core.actions WHERE status='succeeded'"),
        "1"
    );
    let audit_connector =
        psql_scalar("SELECT connector FROM core.actions WHERE status='succeeded'");
    assert_eq!(audit_connector, "gitlab");

    // Same key + same input replays the stored response and one audit row.
    let (status, replay, _) = call(
        handle.addr,
        "POST",
        "/v1/operations/create_merge_request",
        Some(&token),
        Some(&op_body(repo_target(), input.clone())),
        &[("X-Idempotency-Key", "llm-docs:101:abc:mr")],
    );
    assert_eq!(status, 200, "{replay}");
    assert_eq!(replay["replayed"], true);
    assert_eq!(replay["external_id"], "1");
    assert_eq!(replay["audit_id"], audit_id.as_str());
    assert_eq!(
        mock_count(&mock, "/api/v4/projects/101/merge_requests?state=opened"),
        1
    );

    // Same key + different input is a conflict and leaves the MR unchanged.
    let mut changed = input.clone();
    changed["title"] = json!("Different title");
    let (status, conflict, _) = call(
        handle.addr,
        "POST",
        "/v1/operations/create_merge_request",
        Some(&token),
        Some(&op_body(repo_target(), changed)),
        &[("X-Idempotency-Key", "llm-docs:101:abc:mr")],
    );
    assert_eq!(status, 409, "{conflict}");
    assert_eq!(conflict["error"]["code"], "conflict");
    assert_eq!(
        mock_count(&mock, "/api/v4/projects/101/merge_requests?state=opened"),
        1
    );
    assert_eq!(psql_scalar("SELECT count(*)::text FROM core.actions"), "1");

    // Crash after external call before journal: existing MR is reconciled by lookup.
    let external = http::request_with_host(
        "POST",
        &format!("http://{}/api/v4/projects/101/merge_requests", mock.addr),
        Some("mock-gitlab"),
        &[
            ("Authorization".into(), "Bearer pemo-fixture-token".into()),
            ("X-Idempotency-Key".into(), "external-crash-key".into()),
        ],
        Some(
            serde_json::to_vec(&json!({
                "source_branch": "pemo/llm-docs-crash",
                "target_branch": "main",
                "title": "Crash MR",
                "description": ""
            }))
            .unwrap()
            .as_slice(),
        ),
        Duration::from_secs(5),
    )
    .unwrap();
    assert_eq!(external.status, 201);
    let crashed_iid: Value =
        serde_json::from_slice::<Value>(&external.body).unwrap()["iid"].clone();
    let (status, reconciled, _) = call(
        handle.addr,
        "POST",
        "/v1/operations/create_merge_request",
        Some(&token),
        Some(&op_body(
            repo_target(),
            json!({
                "project_id": 101,
                "source_branch": "pemo/llm-docs-crash",
                "target_branch": "main",
                "title": "Crash MR",
                "description": ""
            }),
        )),
        &[("X-Idempotency-Key", "llm-docs:101:crash:mr")],
    );
    assert_eq!(status, 200, "{reconciled}");
    assert_eq!(reconciled["replayed"], true);
    assert_eq!(reconciled["external_id"], crashed_iid.to_string());
    assert_eq!(
        mock_count(&mock, "/api/v4/projects/101/merge_requests?state=opened"),
        2
    );
    assert_eq!(
        psql_scalar("SELECT count(*)::text FROM core.actions WHERE status='succeeded'"),
        "2"
    );

    // Trace spans carry the required attributes.
    let (status, telemetry) = call_json(
        handle.addr,
        "GET",
        "/v1/_telemetry",
        Some("pemo-trigger-token"),
        None,
    );
    assert_eq!(status, 200);
    let spans = telemetry["spans"].as_array().unwrap();
    let mutation_span = spans
        .iter()
        .find(|s| s["name"] == "connector.mutation" && s["attributes"]["outcome"] == "success")
        .expect("mutation span");
    for attr in [
        "connector.name",
        "connector.operation",
        "target.type",
        "target.key",
        "idempotency.key",
        "request.hash",
        "external.id",
        "audit.id",
        "duration_ms",
        "outcome",
    ] {
        assert!(
            mutation_span["attributes"].get(attr).is_some(),
            "span missing {attr}"
        );
    }
    assert!(
        spans
            .iter()
            .any(|s| s["name"] == "connector.operation" && s["attributes"]["outcome"] == "error"),
        "error span expected"
    );
}

#[test]
fn merge_mutation_reconcile_and_failed_external_reports_typed_error() {
    let _guard = serial();
    reset_db();
    let (mock, handle) = start_gitlab_mock();
    let token = token_for("llm-docs", repo_target());

    // Create MR then merge it through the connector.
    let (status, created, _) = call(
        handle.addr,
        "POST",
        "/v1/operations/create_merge_request",
        Some(&token),
        Some(&op_body(
            repo_target(),
            json!({
                "project_id":101,"source_branch":"pemo/merge-1","target_branch":"main",
                "title":"Merge me","description":""
            }),
        )),
        &[("X-Idempotency-Key", "llm-docs:101:m1:mr")],
    );
    assert_eq!(status, 201, "{created}");
    let (status, merged, _) = call(
        handle.addr,
        "POST",
        "/v1/operations/merge_merge_request",
        Some(&token),
        Some(&op_body(
            repo_target(),
            json!({"project_id":101,"iid":created["data"]["iid"]}),
        )),
        &[("X-Idempotency-Key", "llm-docs:101:m1:merge")],
    );
    assert_eq!(status, 200, "{merged}");
    assert_eq!(merged["replayed"], false);
    assert_eq!(merged["external_id"], "1");
    assert_eq!(merged["data"]["state"], "merged");
    assert!(merged["data"]["merged_at"].as_str().is_some());

    // Replay merge returns the same merged result; reconcile after journal loss finds it.
    let (status, replay, _) = call(
        handle.addr,
        "POST",
        "/v1/operations/merge_merge_request",
        Some(&token),
        Some(&op_body(
            repo_target(),
            json!({"project_id":101,"iid":created["data"]["iid"]}),
        )),
        &[("X-Idempotency-Key", "llm-docs:101:m1:merge")],
    );
    assert_eq!(status, 200, "{replay}");
    assert_eq!(replay["replayed"], true);
    assert_eq!(replay["external_id"], "1");

    // Missing MR yields typed not_found, no false audit row.
    let actions_before = psql_scalar("SELECT count(*)::text FROM core.actions");
    let (status, body, _) = call(
        handle.addr,
        "POST",
        "/v1/operations/merge_merge_request",
        Some(&token),
        Some(&op_body(repo_target(), json!({"project_id":101,"iid":999}))),
        &[("X-Idempotency-Key", "llm-docs:101:missing:merge")],
    );
    assert_eq!(status, 404, "{body}");
    assert_eq!(body["error"]["code"], "not_found");
    assert_eq!(body["error"]["retryable"], false);
    let succeeded_after =
        psql_scalar("SELECT count(*)::text FROM core.actions WHERE status='succeeded'");
    let succeeded_before: i64 = actions_before.parse().unwrap();
    let succeeded_after: i64 = succeeded_after.parse().unwrap();
    assert_eq!(succeeded_before, succeeded_after);
    let failed_for_key = psql_scalar(
        "SELECT count(*)::text FROM core.actions WHERE idempotency_key='llm-docs:101:missing:merge' AND status='failed'",
    );
    assert_eq!(failed_for_key, "1");
    assert_eq!(
        mock_count(&mock, "/api/v4/projects/101/merge_requests?state=opened"),
        0
    );
}

#[test]
fn concurrent_identical_keys_serialize_and_one_object_exists() {
    let _guard = serial();
    reset_db();
    let (mock, handle) = start_gitlab_mock();
    let token = token_for("llm-docs", repo_target());
    let mut handles = Vec::new();
    for _ in 0..4 {
        let addr = handle.addr;
        let token = token.clone();
        handles.push(thread::spawn(move || {
            call(
                addr,
                "POST",
                "/v1/operations/create_merge_request",
                Some(&token),
                Some(&op_body(
                    repo_target(),
                    json!({
                        "project_id":101,
                        "source_branch":"pemo/concurrent",
                        "target_branch":"main",
                        "title":"Concurrent",
                        "description":""
                    }),
                )),
                &[("X-Idempotency-Key", "llm-docs:101:conc:mr")],
            )
        }));
    }
    let mut external_ids = Vec::new();
    let mut audit_ids = Vec::new();
    for handle in handles {
        let (status, body, _) = handle.join().unwrap();
        assert!(status == 200 || status == 201, "{status} {body}");
        external_ids.push(body["external_id"].as_str().unwrap().to_string());
        audit_ids.push(body["audit_id"].as_str().unwrap().to_string());
    }
    external_ids.sort();
    external_ids.dedup();
    assert_eq!(external_ids.len(), 1);
    audit_ids.sort();
    audit_ids.dedup();
    assert_eq!(audit_ids.len(), 1);
    assert_eq!(
        mock_count(&mock, "/api/v4/projects/101/merge_requests?state=opened"),
        1
    );
    assert_eq!(
        psql_scalar("SELECT count(*)::text FROM core.actions WHERE status='succeeded'"),
        "1"
    );
}

#[test]
fn upstream_timeout_is_typed_retryable_and_keeps_pending() {
    let _guard = serial();
    reset_db();
    let slow = HttpServer::start("127.0.0.1:0", |_req| {
        thread::sleep(Duration::from_millis(800));
        pemo_connector_sdk::http::Response::json(201, json!({"id":"s1","value":"slow"}))
    })
    .unwrap();
    let handle = start_test_connector(
        TEST_MANIFEST,
        Arc::new(StagedSource {
            items: vec![],
            fail: None,
        }),
        Some(format!("http://{}", slow.addr)),
        8,
        Duration::from_millis(200),
    );
    let token = token_for("llm-docs", repo_target());
    let (status, body, _) = call(
        handle.addr,
        "POST",
        "/v1/operations/create_item",
        Some(&token),
        Some(&op_body(repo_target(), json!({"id":"s1","value":"slow"}))),
        &[("X-Idempotency-Key", "test-key-timeout")],
    );
    assert_eq!(status, 504, "{body}");
    assert_eq!(body["error"]["code"], "upstream_timeout");
    assert_eq!(body["error"]["retryable"], true);
    assert_eq!(
        psql_scalar("SELECT status FROM core.actions WHERE idempotency_key='test-key-timeout'"),
        "pending"
    );
    assert_eq!(
        psql_scalar("SELECT count(*)::text FROM core.actions WHERE status='succeeded'"),
        "0"
    );
    let _ = slow;
}

#[test]
fn concurrency_limit_queues_and_bounds_inflight_calls() {
    let _guard = serial();
    reset_db();
    let active = Arc::new(AtomicUsize::new(0));
    let max_active = Arc::new(AtomicUsize::new(0));
    let active_handler = active.clone();
    let max_handler = max_active.clone();
    let slow = HttpServer::start("127.0.0.1:0", move |req| {
        let now = active_handler.fetch_add(1, Ordering::SeqCst) + 1;
        max_handler.fetch_max(now, Ordering::SeqCst);
        thread::sleep(Duration::from_millis(120));
        active_handler.fetch_sub(1, Ordering::SeqCst);
        let body: Value = serde_json::from_slice(&req.body).unwrap_or(json!({}));
        pemo_connector_sdk::http::Response::json(
            201,
            json!({"id": body.get("id").cloned().unwrap_or(json!("x")), "value": "v"}),
        )
    })
    .unwrap();
    let handle = start_test_connector(
        TEST_MANIFEST,
        Arc::new(StagedSource {
            items: vec![],
            fail: None,
        }),
        Some(format!("http://{}", slow.addr)),
        2,
        Duration::from_secs(5),
    );
    let token = token_for("llm-docs", repo_target());
    let mut threads = Vec::new();
    for i in 0..6 {
        let addr = handle.addr;
        let token = token.clone();
        let key = format!("key-{i}");
        threads.push(thread::spawn(move || {
            call(
                addr,
                "POST",
                "/v1/operations/create_item",
                Some(&token),
                Some(&op_body(repo_target(), json!({"id": key, "value": "v"}))),
                &[("X-Idempotency-Key", key.as_str())],
            )
        }));
    }
    for thread in threads {
        let (status, body, _) = thread.join().unwrap();
        assert_eq!(status, 201, "{body}");
    }
    assert!(
        max_active.load(Ordering::SeqCst) <= 2,
        "in-flight calls bounded by max_concurrent: {}",
        max_active.load(Ordering::SeqCst)
    );
    let (status, telemetry) = call_json(
        handle.addr,
        "GET",
        "/v1/_telemetry",
        Some("pemo-trigger-token"),
        None,
    );
    assert_eq!(status, 200);
    let metrics = &telemetry["metrics"];
    assert!(metrics
        .as_object()
        .unwrap()
        .keys()
        .any(|k| k.starts_with("connector_operation_duration_ms")));
}

#[test]
fn upstream_wrong_shape_returns_upstream_response_invalid() {
    let _guard = serial();
    reset_db();
    let wrong = HttpServer::start("127.0.0.1:0", |_req| {
        pemo_connector_sdk::http::Response::json(200, json!({"items":[{"id":"1"}]}))
    })
    .unwrap();
    let handle = start_test_connector(
        TEST_MANIFEST,
        Arc::new(StagedSource {
            items: vec![],
            fail: None,
        }),
        Some(format!("http://{}", wrong.addr)),
        8,
        Duration::from_secs(2),
    );
    let token = token_for("llm-docs", repo_target());
    let (status, body) = call_json(
        handle.addr,
        "POST",
        "/v1/operations/list_items",
        Some(&token),
        Some(&op_body(repo_target(), json!({}))),
    );
    assert_eq!(status, 502, "{body}");
    assert_eq!(body["error"]["code"], "upstream_response_invalid");
    assert_eq!(body["error"]["retryable"], false);
}

#[test]
fn links_endpoint_is_read_only_and_typed() {
    let _guard = serial();
    reset_db();
    let (_mock, handle) = start_gitlab_mock();
    let token = token_for("llm-docs", repo_target());
    let mut client = db_client();
    client
        .execute(
            "INSERT INTO core.entity_links (from_type, from_id, link_type, to_type, to_id) \
             VALUES ('service','orders-service','service_repository','gitlab_project','101')",
            &[],
        )
        .unwrap();

    let (status, body) = call_json(handle.addr, "GET", "/v1/links", Some(&token), None);
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["items"].as_array().unwrap().len(), 1);
    assert_eq!(body["items"][0]["to_id"], "101");

    let (status, body) = call_json(
        handle.addr,
        "GET",
        "/v1/links?from_type=service&from_id=orders-service&link_type=service_repository",
        Some(&token),
        None,
    );
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["items"].as_array().unwrap().len(), 1);

    let (status, body) = call_json(
        handle.addr,
        "GET",
        "/v1/links?from_type=service&from_id=missing",
        Some(&token),
        None,
    );
    assert_eq!(status, 404, "{body}");
    assert_eq!(body["error"]["code"], "not_found");

    let (status, body) = call_json(
        handle.addr,
        "GET",
        "/v1/links?link_type=not_a_link",
        Some(&token),
        None,
    );
    assert_eq!(status, 404, "{body}");

    let (status, body) = call_json(
        handle.addr,
        "GET",
        "/v1/links?limit=abc",
        Some(&token),
        None,
    );
    assert_eq!(status, 400, "{body}");
    assert_eq!(body["error"]["code"], "invalid_input");
}

#[test]
fn reference_connector_uses_only_sdk_and_generated_contract() {
    let source = include_str!("../src/connector.rs");
    for forbidden in [
        "postgres::",
        "std::net",
        "TcpStream",
        "reqwest",
        "ureq",
        "hyper",
        "Client::connect",
    ] {
        assert!(
            !source.contains(forbidden),
            "reference connector bypasses the SDK: {forbidden}"
        );
    }
    assert!(source.contains("pemo_connector_sdk"));
    assert!(source.contains("crate::types"));
    assert!(MANIFEST_YAML.contains("name: gitlab"));
    let _ = GitlabSync;
    let _ = GitlabHooks;
}

fn inject_mock_failure(mock: &pemo_mocks::MockServer, count: u32, status: u16) {
    let body = json!({"fail": {"host": "mock-gitlab", "count": count, "status": status}});
    let response = http::request_with_host(
        "POST",
        &format!("http://{}/_admin/injection", mock.addr),
        Some("mock-gitlab"),
        &[
            ("Content-Type".into(), "application/json".into()),
            ("Authorization".into(), "Bearer pemo-fixture-token".into()),
        ],
        Some(&serde_json::to_vec(&body).unwrap()),
        Duration::from_secs(5),
    )
    .expect("admin injection");
    assert_eq!(response.status, 200);
}

fn assert_error_span_attrs(
    span: &Value,
    operation: &str,
    kind: &str,
    target_key: &str,
    code: &str,
    retryable: bool,
) {
    assert_eq!(span["name"], "connector.operation", "{span}");
    let attrs = &span["attributes"];
    assert_eq!(attrs["connector.name"], "gitlab", "{span}");
    assert_eq!(attrs["connector.operation"], operation, "{span}");
    assert_eq!(attrs["connector.kind"], kind, "{span}");
    assert_eq!(attrs["target.type"], "repository", "{span}");
    assert_eq!(attrs["target.key"], target_key, "{span}");
    assert_eq!(attrs["outcome"], "error", "{span}");
    assert_eq!(attrs["error.code"], code, "{span}");
    assert_eq!(attrs["error.retryable"], retryable, "{span}");
    assert!(attrs["duration_ms"].is_number(), "{span}");
    assert!(attrs["job.id"].is_string(), "{span}");
}

#[test]
fn telemetry_error_spans_and_disabled_equivalence_and_overhead() {
    let _guard = serial();
    reset_db();

    // Sync error span preserves connector, target and error attributes.
    let crash = start_test_connector_with(
        TEST_MANIFEST,
        Arc::new(StagedSource {
            items: vec![upsert_item("2", "two")],
            fail: Some("simulated crash before commit".into()),
        }),
        None,
        8,
        Duration::from_secs(2),
        false,
        None,
    );
    let (status, _) = push_sync(&crash);
    assert_eq!(status, 422);
    let (status, telemetry) = call_json(
        crash.addr,
        "GET",
        "/v1/_telemetry",
        Some("pemo-trigger-token"),
        None,
    );
    assert_eq!(status, 200);
    let sync_span = telemetry["spans"]
        .as_array()
        .unwrap()
        .iter()
        .find(|span| span["name"] == "connector.sync" && span["attributes"]["outcome"] == "error")
        .expect("sync error span");
    for (attr, expected) in [
        ("connector.name", json!("testconn")),
        ("connector.operation", json!("sync")),
        ("connector.kind", json!("sync")),
        ("target.type", json!("repository")),
        ("target.key", json!("77")),
        ("outcome", json!("error")),
        ("error.code", json!("sync_failed")),
        ("error.retryable", json!(false)),
    ] {
        assert_eq!(sync_span["attributes"][attr], expected, "{sync_span}");
    }
    assert!(sync_span["attributes"]["duration_ms"].is_number());
    assert!(
        sync_span["attributes"]["run.id"].is_string()
            || sync_span["attributes"]["run.id"].is_number()
    );

    // Read and mutation errors record complete operation/mutation/external spans.
    let (mock, handle) = start_gitlab_mock();
    let token = token_for("llm-docs", repo_target());
    inject_mock_failure(&mock, 1, 503);
    let (status, body) = call_json(
        handle.addr,
        "POST",
        "/v1/operations/list_projects",
        Some(&token),
        Some(&op_body(repo_target(), json!({}))),
    );
    assert!(status >= 400, "{body}");
    let read_code = body["error"]["code"]
        .as_str()
        .expect("read error code")
        .to_string();
    let read_retryable = body["error"]["retryable"]
        .as_bool()
        .expect("read retryable");
    let (status, telemetry) = call_json(
        handle.addr,
        "GET",
        "/v1/_telemetry",
        Some("pemo-trigger-token"),
        None,
    );
    assert_eq!(status, 200);
    let spans = telemetry["spans"].as_array().unwrap();
    let read_span = spans
        .iter()
        .rev()
        .find(|span| {
            span["name"] == "connector.operation"
                && span["attributes"]["connector.operation"] == "list_projects"
                && span["attributes"]["outcome"] == "error"
        })
        .expect("read error span");
    assert_error_span_attrs(
        read_span,
        "list_projects",
        "read",
        "101",
        &read_code,
        read_retryable,
    );
    let external_span = spans
        .iter()
        .rev()
        .find(|span| {
            span["name"] == "connector.external"
                && span["attributes"]["connector.operation"] == "list_projects"
        })
        .expect("external error span");
    assert_eq!(external_span["attributes"]["outcome"], "error");
    assert_eq!(
        external_span["attributes"]["error.code"],
        read_code.as_str()
    );
    assert_eq!(external_span["attributes"]["upstream.status"], 503);

    inject_mock_failure(&mock, 1, 503);
    let (status, body, _) = call(
        handle.addr,
        "POST",
        "/v1/operations/create_merge_request",
        Some(&token),
        Some(&op_body(
            repo_target(),
            json!({
                "project_id": 101,
                "source_branch": "pemo/telemetry-error",
                "target_branch": "main",
                "title": "Telemetry error",
                "description": ""
            }),
        )),
        &[("X-Idempotency-Key", "llm-docs:101:telemetry-error:mr")],
    );
    assert!(status >= 400, "{body}");
    let mutation_code = body["error"]["code"]
        .as_str()
        .expect("mutation error code")
        .to_string();
    let mutation_retryable = body["error"]["retryable"]
        .as_bool()
        .expect("mutation retryable");
    let (_, telemetry) = call_json(
        handle.addr,
        "GET",
        "/v1/_telemetry",
        Some("pemo-trigger-token"),
        None,
    );
    let spans = telemetry["spans"].as_array().unwrap();
    let mutation_span = spans
        .iter()
        .rev()
        .find(|span| {
            span["name"] == "connector.operation"
                && span["attributes"]["connector.operation"] == "create_merge_request"
                && span["attributes"]["outcome"] == "error"
        })
        .expect("mutation error span");
    assert_error_span_attrs(
        mutation_span,
        "create_merge_request",
        "mutation",
        "101",
        &mutation_code,
        mutation_retryable,
    );
    let journal_span = spans
        .iter()
        .rev()
        .find(|span| {
            span["name"] == "connector.mutation"
                && span["attributes"]["connector.operation"] == "create_merge_request"
                && span["attributes"]["outcome"] == "error"
        })
        .expect("mutation journal error span");
    for attr in [
        "connector.name",
        "connector.operation",
        "connector.kind",
        "target.type",
        "target.key",
        "idempotency.key",
        "request.hash",
        "outcome",
        "error.code",
        "error.retryable",
        "duration_ms",
    ] {
        assert!(
            journal_span["attributes"].get(attr).is_some(),
            "missing {attr}: {journal_span}"
        );
    }
    assert_eq!(
        psql_scalar("SELECT count(*)::text FROM core.actions WHERE status='succeeded'"),
        "0"
    );

    // Validation error (invalid input) also records an error span.
    let (status, body) = call_json(
        handle.addr,
        "POST",
        "/v1/operations/get_project",
        Some(&token),
        Some(&op_body(
            repo_target(),
            json!({"project_id": "not-a-number"}),
        )),
    );
    assert_eq!(status, 400, "{body}");
    let (_, telemetry) = call_json(
        handle.addr,
        "GET",
        "/v1/_telemetry",
        Some("pemo-trigger-token"),
        None,
    );
    let validation_span = telemetry["spans"]
        .as_array()
        .unwrap()
        .iter()
        .rev()
        .find(|span| {
            span["name"] == "connector.operation"
                && span["attributes"]["connector.operation"] == "get_project"
                && span["attributes"]["outcome"] == "error"
        })
        .expect("validation error span");
    assert_error_span_attrs(
        validation_span,
        "get_project",
        "read",
        "101",
        "invalid_input",
        false,
    );

    // Telemetry on/off: identical sync outcomes and facts.
    let run_sync = |disabled: bool| -> (Value, String, String, Value) {
        reset_db();
        let handle = start_test_connector_with(
            TEST_MANIFEST,
            Arc::new(StagedSource {
                items: vec![upsert_item("1", "one"), upsert_item("2", "two")],
                fail: None,
            }),
            None,
            8,
            Duration::from_secs(2),
            disabled,
            None,
        );
        let (status, body) = push_sync(&handle);
        assert_eq!(status, 200, "{body}");
        let runs = body["runs"].clone();
        let hash = psql_scalar("SELECT string_agg(entity_key || ':' || content_hash, ',' ORDER BY entity_key) FROM facts.testconn_item");
        let count = psql_scalar("SELECT count(*)::text FROM core.connector_runs WHERE connector='testconn' AND status='succeeded'");
        let (_, telemetry) = call_json(
            handle.addr,
            "GET",
            "/v1/_telemetry",
            Some("pemo-trigger-token"),
            None,
        );
        (runs, hash, count, telemetry)
    };
    let (runs_enabled, hash_enabled, count_enabled, telemetry_enabled) = run_sync(false);
    let (runs_disabled, hash_disabled, count_disabled, telemetry_disabled_snapshot) =
        run_sync(true);
    assert_eq!(runs_enabled, runs_disabled, "sync results identical");
    assert_eq!(hash_enabled, hash_disabled, "fact hashes identical");
    assert_eq!(count_enabled, count_disabled);
    assert!(!telemetry_enabled["spans"].as_array().unwrap().is_empty());
    assert_eq!(telemetry_disabled_snapshot["spans"], json!([]));
    assert_eq!(telemetry_disabled_snapshot["metrics"], json!({}));

    // Telemetry on/off: identical mutation outcome and replay semantics.
    let run_mutation = |disabled: bool| -> (Value, Value, bool, Value, i64) {
        reset_db();
        let (mock, handle) = start_gitlab_mock_with(disabled, None);
        let token = token_for("llm-docs", repo_target());
        let body = op_body(
            repo_target(),
            json!({
                "project_id": 101,
                "source_branch": "pemo/equivalence",
                "target_branch": "main",
                "title": "Equivalence",
                "description": ""
            }),
        );
        let (status, created, _) = call(
            handle.addr,
            "POST",
            "/v1/operations/create_merge_request",
            Some(&token),
            Some(&body),
            &[("X-Idempotency-Key", "llm-docs:101:equivalence:mr")],
        );
        assert_eq!(status, 201, "{created}");
        let (status, replay, _) = call(
            handle.addr,
            "POST",
            "/v1/operations/create_merge_request",
            Some(&token),
            Some(&body),
            &[("X-Idempotency-Key", "llm-docs:101:equivalence:mr")],
        );
        assert_eq!(status, 200, "{replay}");
        let mock_mrs = mock_count(&mock, "/api/v4/projects/101/merge_requests?state=opened");
        let actions: i64 =
            psql_scalar("SELECT count(*)::text FROM core.actions WHERE status='succeeded'")
                .parse()
                .unwrap();
        (
            created["data"].clone(),
            replay["data"].clone(),
            replay["replayed"].as_bool().unwrap(),
            json!(mock_mrs),
            actions,
        )
    };
    let (data_enabled, replay_enabled, replay_flag_enabled, mrs_enabled, actions_enabled) =
        run_mutation(false);
    let (data_disabled, replay_disabled, replay_flag_disabled, mrs_disabled, actions_disabled) =
        run_mutation(true);
    assert_eq!(data_enabled, data_disabled, "mutation data identical");
    assert_eq!(replay_enabled, replay_disabled, "replay data identical");
    assert!(replay_flag_enabled && replay_flag_disabled);
    assert_eq!(mrs_enabled, mrs_disabled);
    assert_eq!(actions_enabled, 1);
    assert_eq!(actions_disabled, 1);

    // Overhead measurement on read operations against the mock.
    let measure = |disabled: bool| -> (f64, usize, Value) {
        reset_db();
        let (_mock, handle) = start_gitlab_mock_with(disabled, None);
        let token = token_for("llm-docs", repo_target());
        for _ in 0..2 {
            let (status, _) = call_json(
                handle.addr,
                "POST",
                "/v1/operations/list_projects",
                Some(&token),
                Some(&op_body(repo_target(), json!({}))),
            );
            assert_eq!(status, 200);
        }
        let operations = 30u32;
        let started = Instant::now();
        let mut sample = json!({});
        for _ in 0..operations {
            let (status, body) = call_json(
                handle.addr,
                "POST",
                "/v1/operations/list_projects",
                Some(&token),
                Some(&op_body(repo_target(), json!({}))),
            );
            assert_eq!(status, 200);
            sample = body["data"].clone();
        }
        let avg_ms = started.elapsed().as_secs_f64() * 1000.0 / f64::from(operations);
        let (_, telemetry) = call_json(
            handle.addr,
            "GET",
            "/v1/_telemetry",
            Some("pemo-trigger-token"),
            None,
        );
        (
            avg_ms,
            telemetry["spans"].as_array().map(Vec::len).unwrap_or(0),
            sample,
        )
    };
    let (enabled_avg_ms, enabled_spans, enabled_sample) = measure(false);
    let (disabled_avg_ms, disabled_spans, disabled_sample) = measure(true);
    assert_eq!(enabled_sample, disabled_sample, "read results identical");
    assert!(enabled_spans >= 30);
    assert_eq!(disabled_spans, 0);
    let overhead_pct = if disabled_avg_ms > 0.0 {
        (enabled_avg_ms - disabled_avg_ms) / disabled_avg_ms * 100.0
    } else {
        0.0
    };
    println!(
        "telemetry_overhead enabled_avg_ms={enabled_avg_ms:.3} disabled_avg_ms={disabled_avg_ms:.3} overhead_pct={overhead_pct:.1}"
    );
    assert!(
        enabled_avg_ms < 100.0,
        "telemetry read avg {enabled_avg_ms}ms must stay within latency budget"
    );
}
