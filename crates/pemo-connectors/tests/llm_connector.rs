use chrono::Utc;
use pemo_connector_sdk::http::{self, HttpServer};
use pemo_connector_sdk::server::{ConnectorConfig, ConnectorHandle};
use pemo_connector_sdk::start_connector;
use pemo_connectors::llm_spec;
use pemo_core::{mint_jwt, Claims};
use postgres::Client;
use serde_json::{json, Value};
use std::net::SocketAddr;
use std::sync::{Mutex, MutexGuard};
use std::thread;
use std::time::Duration;

static SERIAL: Mutex<()> = Mutex::new(());

fn serial() -> MutexGuard<'static, ()> {
    SERIAL.lock().unwrap_or_else(|e| e.into_inner())
}

fn db_url() -> String {
    std::env::var("PEMO_TEST_DATABASE_URL")
        .unwrap_or_else(|_| "postgres://pemo:pemo@127.0.0.1:55432/pemo_test".to_string())
}

fn reset_db() {
    let mut client = Client::connect(&db_url(), postgres::NoTls).expect("connect db");
    client
        .batch_execute("DROP SCHEMA IF EXISTS core CASCADE; DROP SCHEMA IF EXISTS facts CASCADE;")
        .expect("reset db");
}

fn config(base_url: Option<String>, timeout_ms: u64) -> ConnectorConfig {
    ConnectorConfig {
        addr: "127.0.0.1:0".into(),
        db_url: db_url(),
        secret: "pemo-dev-secret".into(),
        trigger_token: "pemo-trigger-token".into(),
        upstream_token: "pemo-fixture-token".into(),
        upstream_host: Some("mock-llm".into()),
        base_url,
        action_lease_secs: 30,
        max_concurrent: 8,
        endpoint_timeout: Duration::from_millis(timeout_ms),
        telemetry_file: None,
        telemetry_disabled: false,
    }
}

fn start_llm(base_url: Option<String>, timeout_ms: u64) -> ConnectorHandle {
    start_connector(llm_spec(None), config(base_url, timeout_ms)).expect("start connector-llm")
}

fn start_with_mock() -> (pemo_mocks::MockServer, ConnectorHandle) {
    reset_db();
    let mock = pemo_mocks::MockServer::start("127.0.0.1:0", None).expect("mock");
    let handle = start_llm(Some(format!("http://{}", mock.addr)), 3000);
    (mock, handle)
}

fn mint(recipe: &str, target: Value) -> String {
    let claims = Claims {
        iss: "pemo-orchestrator".into(),
        sub: "runner-llm-test-a1".into(),
        job_id: uuid::Uuid::new_v4().to_string(),
        recipe: recipe.into(),
        target,
        exp: (Utc::now() + chrono::Duration::hours(1)).timestamp() as u64,
    };
    mint_jwt("pemo-dev-secret", &claims).expect("mint")
}

fn repo101() -> Value {
    json!({"type":"repository","key":"101","service":"orders-service"})
}

fn space() -> Value {
    json!({"type":"space","key":"DOCS"})
}

fn call(
    addr: SocketAddr,
    token: Option<&str>,
    op: &str,
    target: Value,
    input: Value,
) -> (u16, Value) {
    let mut headers = Vec::new();
    if let Some(token) = token {
        headers.push(("Authorization".to_string(), format!("Bearer {token}")));
    }
    let body = json!({"target": target, "input": input});
    let response = http::request(
        "POST",
        &format!("http://{addr}/v1/operations/{op}"),
        &headers,
        Some(&serde_json::to_vec(&body).unwrap()),
        Duration::from_secs(10),
    )
    .expect("http");
    (
        response.status,
        serde_json::from_slice(&response.body).unwrap_or_else(|_| json!({})),
    )
}

#[test]
fn chat_completions_fixture_tools_reasoning_and_embeddings() {
    let _guard = serial();
    let (mock, handle) = start_with_mock();
    let token = mint("llm-docs", repo101());

    let (status, body) = call(
        handle.addr,
        Some(&token),
        "chat_completions",
        repo101(),
        json!({
            "model": "pemo-chat",
            "messages": [{"role": "user", "content": "PEMO_LLM_DOCS_FIXTURE"}]
        }),
    );
    assert_eq!(status, 200, "{body}");
    let content = body["data"]["choices"][0]["message"]["content"]
        .as_str()
        .unwrap();
    let parsed: Value = serde_json::from_str(content).expect("fixture JSON content");
    assert_eq!(parsed["summary"], "fixture docs patch");
    assert_eq!(
        body["data"]["choices"][0]["message"]["reasoning_content"],
        "Fixture reasoning for llm-docs."
    );
    assert!(body["data"]["usage"]["total_tokens"].as_u64().unwrap() > 0);
    assert!(body["data"]["id"]
        .as_str()
        .unwrap()
        .starts_with("chatcmpl-"));

    // Tools pass through the connector and return tool_calls.
    let (status, body) = call(
        handle.addr,
        Some(&token),
        "chat_completions",
        repo101(),
        json!({
            "model": "pemo-chat",
            "messages": [{"role": "user", "content": "use a tool"}],
            "tools": [{"type": "function", "function": {"name": "read_file"}}]
        }),
    );
    assert_eq!(status, 200, "{body}");
    assert_eq!(
        body["data"]["choices"][0]["message"]["tool_calls"][0]["function"]["name"],
        "read_file"
    );
    assert!(body["data"]["choices"][0]["message"]["reasoning_content"]
        .as_str()
        .unwrap()
        .contains("tool call"));

    // Models list.
    let (status, body) = call(handle.addr, Some(&token), "models", repo101(), json!({}));
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["data"]["object"], "list");
    assert_eq!(body["data"]["data"][0]["id"], "pemo-chat");

    // Embeddings allowed for confluence-rag space, denied for llm-docs.
    let rag = mint("confluence-rag", space());
    let (status, body) = call(
        handle.addr,
        Some(&rag),
        "embeddings",
        space(),
        json!({"model": "pemo-chat", "input": ["alpha", "beta"]}),
    );
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["data"]["data"].as_array().unwrap().len(), 2);
    let (status, body) = call(
        handle.addr,
        Some(&token),
        "embeddings",
        repo101(),
        json!({"model": "pemo-chat", "input": ["alpha"]}),
    );
    assert_eq!(status, 403, "{body}");
    assert_eq!(body["error"]["code"], "forbidden");

    // Direct access without a token is rejected.
    let (status, body) = call(
        handle.addr,
        None,
        "chat_completions",
        repo101(),
        json!({"model":"pemo-chat","messages":[{"role":"user","content":"hi"}]}),
    );
    assert_eq!(status, 401, "{body}");
    assert_eq!(body["error"]["code"], "unauthorized");
    let _ = mock;
}

#[test]
fn medium_reasoning_effort_is_rejected_without_counting_completion() {
    let _guard = serial();
    let (mock, handle) = start_with_mock();
    let token = mint("llm-docs", repo101());
    let before = mock
        .state
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .llm
        .completions;
    let (status, body) = call(
        handle.addr,
        Some(&token),
        "chat_completions",
        repo101(),
        json!({
            "model": "pemo-chat",
            "messages": [{"role": "user", "content": "hi"}],
            "chat_template_kwargs": {"reasoning_effort": "medium"}
        }),
    );
    assert_eq!(status, 400, "{body}");
    assert_eq!(body["error"]["code"], "invalid_input");
    assert_eq!(body["error"]["retryable"], false);
    assert!(
        body["error"]["message"]
            .as_str()
            .unwrap()
            .contains("low, high, xhigh, off"),
        "{body}"
    );
    let after = mock
        .state
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .llm
        .completions;
    assert_eq!(before, after, "invalid effort must not count a completion");
}

#[test]
fn upstream_failure_and_timeout_map_to_typed_retryable_errors() {
    let _guard = serial();
    reset_db();
    // Upstream 503: typed upstream_unavailable, retryable.
    let failing = HttpServer::start("127.0.0.1:0", |_req| {
        pemo_connector_sdk::http::Response::json(
            503,
            json!({"error":{"message":"down","type":"server_error"}}),
        )
    })
    .unwrap();
    let handle = start_llm(Some(format!("http://{}", failing.addr)), 3000);
    let token = mint("llm-docs", repo101());
    let (status, body) = call(
        handle.addr,
        Some(&token),
        "chat_completions",
        repo101(),
        json!({"model":"pemo-chat","messages":[{"role":"user","content":"hi"}]}),
    );
    assert_eq!(status, 503, "{body}");
    assert_eq!(body["error"]["code"], "upstream_unavailable");
    assert_eq!(body["error"]["retryable"], true);

    // Upstream timeout: typed upstream_timeout, retryable.
    let slow = HttpServer::start("127.0.0.1:0", |_req| {
        thread::sleep(Duration::from_millis(800));
        pemo_connector_sdk::http::Response::json(200, json!({"id":"x","choices":[],"usage":{}}))
    })
    .unwrap();
    let handle = start_llm(Some(format!("http://{}", slow.addr)), 200);
    let (status, body) = call(
        handle.addr,
        Some(&token),
        "chat_completions",
        repo101(),
        json!({"model":"pemo-chat","messages":[{"role":"user","content":"hi"}]}),
    );
    assert_eq!(status, 504, "{body}");
    assert_eq!(body["error"]["code"], "upstream_timeout");
    assert_eq!(body["error"]["retryable"], true);
    let _ = slow;
    let _ = failing;
}

#[test]
fn target_policy_and_permission_checks() {
    let _guard = serial();
    let (_mock, handle) = start_with_mock();
    // Wrong repository mapping for llm-docs recipe.
    let wrong_target = mint(
        "llm-docs",
        json!({"type":"repository","key":"102","service":"payments-api"}),
    );
    let (status, body) = call(
        handle.addr,
        Some(&wrong_target),
        "chat_completions",
        json!({"type":"repository","key":"102","service":"payments-api"}),
        json!({"model":"pemo-chat","messages":[{"role":"user","content":"hi"}]}),
    );
    assert_eq!(status, 422, "{body}");
    assert_eq!(body["error"]["code"], "target_mismatch");
    // A recipe without llm:invoke cannot call the model.
    let admin = mint("admin-sync", json!({"type":"global","key":"global"}));
    let (status, body) = call(
        handle.addr,
        Some(&admin),
        "chat_completions",
        json!({"type":"global","key":"global"}),
        json!({"model":"pemo-chat","messages":[{"role":"user","content":"hi"}]}),
    );
    assert_eq!(status, 403, "{body}");
    assert_eq!(body["error"]["code"], "forbidden");
}
