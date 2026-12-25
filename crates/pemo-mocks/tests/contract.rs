use pemo_mocks::MockServer;
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::net::TcpStream;
use std::thread;

const TOKEN: &str = "pemo-fixture-token";

struct Resp {
    status: u16,
    _headers: String,
    body: String,
}

impl Resp {
    fn json(&self) -> Value {
        serde_json::from_str(&self.body).unwrap_or_else(|_| json!({"_raw": self.body}))
    }
}

fn request(
    server: &MockServer,
    host: &str,
    method: &str,
    path: &str,
    token: Option<&str>,
    key: Option<&str>,
    body: Option<&str>,
) -> Resp {
    let mut stream = TcpStream::connect(server.addr).expect("connect");
    let body_str = body.unwrap_or("");
    let mut req = format!("{method} {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n");
    if let Some(t) = token {
        req.push_str(&format!("Authorization: Bearer {t}\r\n"));
    }
    if let Some(k) = key {
        req.push_str(&format!("X-Idempotency-Key: {k}\r\n"));
    }
    if body.is_some() {
        req.push_str("Content-Type: application/json\r\n");
        req.push_str(&format!("Content-Length: {}\r\n", body_str.len()));
    }
    req.push_str("\r\n");
    req.push_str(body_str);
    stream.write_all(req.as_bytes()).expect("write");
    let mut raw = String::new();
    stream.read_to_string(&mut raw).expect("read");
    let (head, body) = raw.split_once("\r\n\r\n").unwrap_or((&raw, ""));
    let status = head
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    Resp {
        status,
        _headers: head.to_string(),
        body: body.to_string(),
    }
}

fn auth_req(
    server: &MockServer,
    host: &str,
    method: &str,
    path: &str,
    body: Option<Value>,
) -> Resp {
    let body = body.map(|v| v.to_string());
    request(
        server,
        host,
        method,
        path,
        Some(TOKEN),
        None,
        body.as_deref(),
    )
}

#[test]
fn reset_restores_fixture_state_and_is_idempotent() {
    let server = MockServer::start_default().unwrap();
    // Mutate several independent mocks.
    let mr = request(
        &server,
        "mock-gitlab",
        "POST",
        "/api/v4/projects/101/merge_requests",
        Some(TOKEN),
        Some("reset-k1"),
        Some(r#"{"source_branch":"feature","target_branch":"main","title":"t","description":"d"}"#),
    );
    assert_eq!(mr.status, 201);
    let put = auth_req(
        &server,
        "mock-confluence",
        "PUT",
        "/rest/api/content/1001",
        Some(json!({"version": {"number": 6}, "body": {"storage": {"value": "<p>changed</p>"}}})),
    );
    assert_eq!(put.status, 200);
    let rag = request(
        &server,
        "mock-rag",
        "PUT",
        "/api/v1/documents/1002",
        Some(TOKEN),
        Some("rag-k1"),
        Some(r#"{"version":1,"chunks":[{"id":"c1","text":"t","embedding":[0.1,0.2,0.3]}]}"#),
    );
    assert_eq!(rag.status, 200);
    let _ = auth_req(
        &server,
        "mock-jira",
        "POST",
        "/rest/api/2/issue/PAY-101/transitions",
        Some(json!({"transition": {"id": "11"}})),
    );

    let reset = request(
        &server,
        "mock-gitlab",
        "POST",
        "/_admin/reset",
        Some(TOKEN),
        None,
        None,
    );
    assert_eq!(reset.status, 200);
    assert_eq!(reset.json(), json!({"ok": true}));
    let reset2 = request(
        &server,
        "mock-llm",
        "POST",
        "/_admin/reset",
        Some(TOKEN),
        None,
        None,
    );
    assert_eq!(reset2.status, 200);

    let mrs = auth_req(
        &server,
        "mock-gitlab",
        "GET",
        "/api/v4/projects/101/merge_requests?state=opened",
        None,
    );
    assert_eq!(mrs.status, 200);
    assert_eq!(mrs.json().as_array().unwrap().len(), 0);
    let page = auth_req(
        &server,
        "mock-confluence",
        "GET",
        "/rest/api/content/1001?expand=version,body.storage,space",
        None,
    );
    assert_eq!(page.json()["version"]["number"], 5);
    assert_eq!(
        page.json()["body"]["storage"]["value"],
        "<p>Initial page</p>"
    );
    let docs = auth_req(&server, "mock-rag", "GET", "/api/v1/documents", None);
    assert_eq!(docs.json()["documents"].as_array().unwrap().len(), 0);
    let issue = auth_req(
        &server,
        "mock-jira",
        "GET",
        "/rest/api/2/issue/PAY-101",
        None,
    );
    assert_eq!(issue.json()["fields"]["status"]["name"], "Ready");
    let token_ok = auth_req(&server, "mock-gitlab", "GET", "/api/v4/projects", None);
    assert_eq!(token_ok.status, 200);
}

#[test]
fn missing_token_is_rejected_without_state_change() {
    let server = MockServer::start_default().unwrap();
    let before = auth_req(&server, "mock-gitlab", "GET", "/api/v4/projects", None);
    let missing = request(
        &server,
        "mock-gitlab",
        "GET",
        "/api/v4/projects",
        None,
        None,
        None,
    );
    assert_eq!(missing.status, 401);
    assert_eq!(missing.json(), json!({"message": "401 Unauthorized"}));
    let invalid = request(
        &server,
        "mock-gitlab",
        "GET",
        "/api/v4/projects",
        Some("wrong"),
        None,
        None,
    );
    assert_eq!(invalid.status, 401);
    let after = auth_req(&server, "mock-gitlab", "GET", "/api/v4/projects", None);
    assert_eq!(before.body, after.body);
    // PRIVATE-TOKEN is accepted for GitLab.
    let private = request(
        &server,
        "mock-gitlab",
        "GET",
        "/api/v4/projects",
        None,
        None,
        None,
    );
    assert_eq!(private.status, 401);
    let mut stream = TcpStream::connect(server.addr).unwrap();
    let req = format!("GET /api/v4/version HTTP/1.1\r\nHost: mock-gitlab\r\nPRIVATE-TOKEN: {TOKEN}\r\nConnection: close\r\n\r\n");
    stream.write_all(req.as_bytes()).unwrap();
    let mut raw = String::new();
    stream.read_to_string(&mut raw).unwrap();
    assert!(raw.starts_with("HTTP/1.1 200"));
}

#[test]
fn stale_confluence_update_returns_409_and_keeps_page() {
    let server = MockServer::start_default().unwrap();
    let before = auth_req(
        &server,
        "mock-confluence",
        "GET",
        "/rest/api/content/1001?expand=version,body.storage,space",
        None,
    );
    assert_eq!(before.json()["version"]["number"], 5);
    let stale = auth_req(
        &server,
        "mock-confluence",
        "PUT",
        "/rest/api/content/1001",
        Some(
            json!({"version": {"number": 4}, "title": "Changed", "body": {"storage": {"value": "<p>bad</p>"}}}),
        ),
    );
    assert_eq!(stale.status, 409);
    assert_eq!(stale.json()["message"], "Version must be incremented");
    let after = auth_req(
        &server,
        "mock-confluence",
        "GET",
        "/rest/api/content/1001",
        None,
    );
    assert_eq!(after.json()["version"]["number"], 5);
    assert_eq!(
        after.json()["body"]["storage"]["value"],
        "<p>Initial page</p>"
    );
    assert_eq!(after.json()["title"], "Orders Service");
}

#[test]
fn llm_rejects_reasoning_effort_medium_without_state_change() {
    let server = MockServer::start_default().unwrap();
    let invalid = auth_req(
        &server,
        "mock-llm",
        "POST",
        "/v1/chat/completions",
        Some(json!({
            "model": "pemo-chat",
            "messages": [{"role": "user", "content": "hi"}],
            "chat_template_kwargs": {"reasoning_effort": "medium"}
        })),
    );
    assert_eq!(invalid.status, 400);
    let value = invalid.json();
    let message = value["error"]["message"].as_str().unwrap_or("");
    assert!(
        message.contains("low")
            && message.contains("high")
            && message.contains("xhigh")
            && message.contains("off")
    );
    assert_eq!(value["error"]["code"], "invalid_reasoning_effort");
    assert!(value.get("choices").is_none());
    {
        let state = server.state.lock().unwrap();
        assert_eq!(state.llm.completions, 0);
        assert_eq!(state.llm.prompt_tokens, 0);
        assert_eq!(state.llm.cost_usd, 0.0);
    }
    let valid = auth_req(
        &server,
        "mock-llm",
        "POST",
        "/v1/chat/completions",
        Some(
            json!({"model": "pemo-chat", "messages": [{"role": "user", "content": "hi"}]}),
        ),
    );
    assert_eq!(valid.status, 200);
    assert!(valid.json()["choices"][0]["message"]["content"].is_string());
    let state = server.state.lock().unwrap();
    assert_eq!(state.llm.completions, 1);
}

#[test]
fn gitlab_idempotency_key_returns_one_mr_and_conflicts_on_different_input() {
    let server = MockServer::start_default().unwrap();
    let body =
        r#"{"source_branch":"feature/a","target_branch":"main","title":"Docs","description":"d"}"#;
    let first = request(
        &server,
        "mock-gitlab",
        "POST",
        "/api/v4/projects/101/merge_requests",
        Some(TOKEN),
        Some("K"),
        Some(body),
    );
    assert_eq!(first.status, 201);
    assert_eq!(first.json()["id"], 5001);
    assert_eq!(first.json()["iid"], 1);
    let second = request(
        &server,
        "mock-gitlab",
        "POST",
        "/api/v4/projects/101/merge_requests",
        Some(TOKEN),
        Some("K"),
        Some(body),
    );
    assert_eq!(second.status, 201);
    assert_eq!(first.json(), second.json());
    let different = request(
        &server,
        "mock-gitlab",
        "POST",
        "/api/v4/projects/101/merge_requests",
        Some(TOKEN),
        Some("K"),
        Some(
            r#"{"source_branch":"feature/b","target_branch":"main","title":"Other","description":"d"}"#,
        ),
    );
    assert_eq!(different.status, 409);
    assert_eq!(different.json(), json!({"message": "409 Conflict"}));
    let list = auth_req(
        &server,
        "mock-gitlab",
        "GET",
        "/api/v4/projects/101/merge_requests?state=opened",
        None,
    );
    assert_eq!(list.json().as_array().unwrap().len(), 1);
}

#[test]
fn concurrent_duplicate_mutation_creates_one_object() {
    let server = MockServer::start_default().unwrap();
    let body = r#"{"source_branch":"feature/c","target_branch":"main","title":"Concurrent","description":"d"}"#;
    let a = request(
        &server,
        "mock-gitlab",
        "POST",
        "/api/v4/projects/101/merge_requests",
        Some(TOKEN),
        Some("race-K"),
        Some(body),
    );
    // Sequential replay plus concurrent fresh key on another project.
    let b = request(
        &server,
        "mock-gitlab",
        "POST",
        "/api/v4/projects/101/merge_requests",
        Some(TOKEN),
        Some("race-K"),
        Some(body),
    );
    assert_eq!(a.status, 201);
    assert_eq!(a.json(), b.json());
    drop(server);

    let server = MockServer::start_default().unwrap();
    let addr = server.addr;
    let mut handles = Vec::new();
    for _ in 0..2 {
        let body = body.to_string();
        handles.push(thread::spawn(move || {
            let mut stream = TcpStream::connect(addr).unwrap();
            let req = format!(
                "POST /api/v4/projects/101/merge_requests HTTP/1.1\r\nHost: mock-gitlab\r\nAuthorization: Bearer {TOKEN}\r\nX-Idempotency-Key: concurrent-K\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(), body
            );
            stream.write_all(req.as_bytes()).unwrap();
            let mut raw = String::new();
            stream.read_to_string(&mut raw).unwrap();
            let (head, resp_body) = raw.split_once("\r\n\r\n").unwrap();
            let status: u16 = head.lines().next().unwrap().split_whitespace().nth(1).unwrap().parse().unwrap();
            (status, resp_body.to_string())
        }));
    }
    let results: Vec<(u16, String)> = handles.into_iter().map(|h| h.join().unwrap()).collect();
    assert_eq!(results[0].0, 201);
    assert_eq!(results[1].0, 201);
    assert_eq!(results[0].1, results[1].1);
    let list = auth_req(
        &server,
        "mock-gitlab",
        "GET",
        "/api/v4/projects/101/merge_requests?state=opened",
        None,
    );
    assert_eq!(list.json().as_array().unwrap().len(), 1);
}

#[test]
fn unauthorized_unknown_host_path_and_method_do_not_change_state() {
    let server = MockServer::start_default().unwrap();
    let unauth = request(
        &server,
        "mock-gitlab",
        "POST",
        "/api/v4/projects/101/merge_requests",
        None,
        Some("K"),
        Some(r#"{"source_branch":"f","target_branch":"main","title":"t","description":"d"}"#),
    );
    assert_eq!(unauth.status, 401);
    let bad_token = request(
        &server,
        "mock-gitlab",
        "POST",
        "/api/v4/projects/101/merge_requests",
        Some("bad"),
        Some("K"),
        Some(r#"{"source_branch":"f","target_branch":"main","title":"t","description":"d"}"#),
    );
    assert_eq!(bad_token.status, 401);
    let unknown_host = request(
        &server,
        "mock-nope",
        "GET",
        "/api/v4/version",
        Some(TOKEN),
        None,
        None,
    );
    assert_eq!(unknown_host.status, 404);
    let unknown_path = auth_req(&server, "mock-gitlab", "GET", "/api/v4/nope", None);
    assert_eq!(unknown_path.status, 404);
    let wrong_method = auth_req(&server, "mock-gitlab", "POST", "/api/v4/version", None);
    assert_eq!(wrong_method.status, 405);
    let list = auth_req(
        &server,
        "mock-gitlab",
        "GET",
        "/api/v4/projects/101/merge_requests",
        None,
    );
    assert_eq!(list.json().as_array().unwrap().len(), 0);
}

#[test]
fn malformed_and_unknown_input_returns_typed_statuses_without_state_change() {
    let server = MockServer::start_default().unwrap();
    let malformed = request(
        &server,
        "mock-gitlab",
        "POST",
        "/api/v4/projects/101/repository/commits",
        Some(TOKEN),
        Some("bad-json"),
        Some("{not-json"),
    );
    assert_eq!(malformed.status, 400);
    let malformed_jira = auth_req(
        &server,
        "mock-jira",
        "POST",
        "/rest/api/2/search",
        Some(json!({"jql": "this is not jql"})),
    );
    assert_eq!(malformed_jira.status, 400);
    let unknown_issue = auth_req(
        &server,
        "mock-jira",
        "GET",
        "/rest/api/2/issue/PAY-999",
        None,
    );
    assert_eq!(unknown_issue.status, 404);
    let invalid_transition = auth_req(
        &server,
        "mock-jira",
        "POST",
        "/rest/api/2/issue/PAY-101/transitions",
        Some(json!({"transition": {"id": "999"}})),
    );
    assert_eq!(invalid_transition.status, 400);
    let issue = auth_req(
        &server,
        "mock-jira",
        "GET",
        "/rest/api/2/issue/PAY-101",
        None,
    );
    assert_eq!(issue.json()["fields"]["status"]["name"], "Ready");
    let unknown_mr = auth_req(
        &server,
        "mock-gitlab",
        "PUT",
        "/api/v4/projects/101/merge_requests/99/merge",
        None,
    );
    assert_eq!(unknown_mr.status, 404);
    let unknown_page = auth_req(
        &server,
        "mock-confluence",
        "GET",
        "/rest/api/content/999",
        None,
    );
    assert_eq!(unknown_page.status, 404);
    let unknown_rag = auth_req(&server, "mock-rag", "GET", "/api/v1/documents/nope", None);
    assert_eq!(unknown_rag.status, 404);
}

#[test]
fn reset_after_partial_mutation_restores_file_and_branch_state() {
    let server = MockServer::start_default().unwrap();
    let commit_body = json!({
        "branch": "main", "start_branch": "main", "commit_message": "change",
        "actions": [{"action": "update", "file_path": "docs/llm/overview.md", "content": "changed"}]
    });
    let commit = auth_req(
        &server,
        "mock-gitlab",
        "POST",
        "/api/v4/projects/101/repository/commits",
        Some(commit_body),
    );
    assert_eq!(commit.status, 201);
    let changed = auth_req(
        &server,
        "mock-gitlab",
        "GET",
        "/api/v4/projects/101/repository/files/docs%2Fllm%2Foverview.md?ref=main",
        None,
    );
    use base64::Engine as _;
    let decoded = base64::engine::general_purpose::STANDARD
        .decode(changed.json()["content"].as_str().unwrap())
        .unwrap();
    assert_eq!(String::from_utf8(decoded).unwrap(), "changed");
    let reset = request(
        &server,
        "mock-gitlab",
        "POST",
        "/_admin/reset",
        Some(TOKEN),
        None,
        None,
    );
    assert_eq!(reset.status, 200);
    let restored = auth_req(
        &server,
        "mock-gitlab",
        "GET",
        "/api/v4/projects/101/repository/files/docs%2Fllm%2Foverview.md?ref=main",
        None,
    );
    let decoded = base64::engine::general_purpose::STANDARD
        .decode(restored.json()["content"].as_str().unwrap())
        .unwrap();
    let text = String::from_utf8(decoded).unwrap();
    assert!(text.contains("Initial placeholder documentation."));
    let branch = auth_req(
        &server,
        "mock-gitlab",
        "GET",
        "/api/v4/projects/101/repository/branches/main",
        None,
    );
    assert_eq!(branch.json()["commit"]["id"], "1".repeat(40));
}
