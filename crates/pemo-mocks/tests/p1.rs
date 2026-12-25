use pemo_mocks::MockServer;
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::{Duration, Instant};

const TOKEN: &str = "pemo-fixture-token";

fn raw_request(
    server: &MockServer,
    host: &str,
    method: &str,
    path: &str,
    token: Option<&str>,
    body: Option<&Value>,
) -> (u16, Vec<(String, String)>, Value) {
    let mut stream = TcpStream::connect(server.addr).expect("connect");
    let body_str = body.map(|v| v.to_string()).unwrap_or_default();
    let mut req = format!("{method} {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n");
    if let Some(token) = token {
        req.push_str(&format!("Authorization: Bearer {token}\r\n"));
    }
    if body.is_some() {
        req.push_str("Content-Type: application/json\r\n");
        req.push_str(&format!("Content-Length: {}\r\n", body_str.len()));
    }
    req.push_str("\r\n");
    req.push_str(&body_str);
    stream.write_all(req.as_bytes()).unwrap();
    let mut raw = String::new();
    stream.read_to_string(&mut raw).unwrap();
    let (head, resp_body) = raw.split_once("\r\n\r\n").unwrap_or((&raw, ""));
    let mut lines = head.lines();
    let status = lines
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    let headers: Vec<(String, String)> = lines
        .filter_map(|line| line.split_once(':'))
        .map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim().to_string()))
        .collect();
    let value = serde_json::from_str(resp_body).unwrap_or_else(|_| json!({"_raw": resp_body}));
    (status, headers, value)
}

fn call(
    server: &MockServer,
    host: &str,
    method: &str,
    path: &str,
    body: Option<Value>,
) -> (u16, Value, Vec<(String, String)>) {
    let (status, headers, value) =
        raw_request(server, host, method, path, Some(TOKEN), body.as_ref());
    (status, value, headers)
}

fn admin(server: &MockServer, path: &str, body: Value) -> (u16, Value) {
    let (status, _, value) = raw_request(
        server,
        "mock-gitlab",
        "POST",
        path,
        Some(TOKEN),
        Some(&body),
    );
    (status, value)
}

fn counters(server: &MockServer) -> Value {
    let (status, value, _) = call(server, "mock-gitlab", "GET", "/_admin/counters", None);
    assert_eq!(status, 200, "{value}");
    value["counters"].clone()
}

fn request_ids(headers: &[(String, String)]) -> Vec<String> {
    headers
        .iter()
        .filter(|(k, _)| k == "x-request-id")
        .map(|(_, v)| v.clone())
        .collect()
}

#[test]
fn default_has_no_injection_and_every_response_has_one_request_id() {
    let server = MockServer::start_default().unwrap();
    let (status, _body, headers) = call(&server, "mock-gitlab", "GET", "/api/v4/projects", None);
    assert_eq!(status, 200);
    let ids = request_ids(&headers);
    assert_eq!(ids.len(), 1, "exactly one X-Request-Id header expected");
    assert!(!ids[0].is_empty());
    let first_id = ids[0].clone();
    let (status2, _, headers2) = call(&server, "mock-gitlab", "GET", "/api/v4/projects", None);
    assert_eq!(status2, 200);
    let ids2 = request_ids(&headers2);
    assert_eq!(ids2.len(), 1);
    assert_ne!(ids2[0], first_id, "request ids must be unique");

    // Missing token, unknown resource, wrong method and unknown host still carry exactly one ID.
    let (status, headers, _) = raw_request(
        &server,
        "mock-gitlab",
        "GET",
        "/api/v4/projects",
        None,
        None,
    );
    assert_eq!(status, 401);
    assert_eq!(request_ids(&headers).len(), 1);
    let (status, headers, _) = raw_request(
        &server,
        "mock-gitlab",
        "GET",
        "/api/v4/projects/999",
        Some(TOKEN),
        None,
    );
    assert_eq!(status, 404);
    assert_eq!(request_ids(&headers).len(), 1);
    let (status, headers, _) = raw_request(
        &server,
        "mock-gitlab",
        "DELETE",
        "/api/v4/projects",
        Some(TOKEN),
        None,
    );
    assert_eq!(status, 405);
    assert_eq!(request_ids(&headers).len(), 1);
    let (status, headers, _) = raw_request(&server, "mock-unknown", "GET", "/x", Some(TOKEN), None);
    assert_eq!(status, 404);
    assert_eq!(request_ids(&headers).len(), 1);

    let counts = counters(&server);
    assert_eq!(counts["mock-gitlab"]["injected_failures"], 0);
    assert_eq!(counts["mock-gitlab"]["rate_limited"], 0);
    assert_eq!(counts["mock-rag"]["total"], 0);
    // Normal requests were counted once each (admin endpoint itself excluded).
    assert_eq!(counts["mock-gitlab"]["total"], 5);
}

#[test]
fn injected_failure_recovers_and_never_mutates_state() {
    let server = MockServer::start_default().unwrap();
    let (status, before, _) = call(&server, "mock-gitlab", "GET", "/api/v4/projects", None);
    assert_eq!(status, 200);

    let (status, _) = admin(
        &server,
        "/_admin/injection",
        json!({"fail": {"host": "mock-gitlab", "count": 1, "status": 503}}),
    );
    assert_eq!(status, 200);
    let (status, body, _) = call(&server, "mock-gitlab", "GET", "/api/v4/projects", None);
    assert_eq!(status, 503, "{body}");
    assert_eq!(body, json!({"message": "503 Service Unavailable"}));
    let (status, after, _) = call(&server, "mock-gitlab", "GET", "/api/v4/projects", None);
    assert_eq!(status, 200);
    assert_eq!(
        after, before,
        "state must be unchanged by the injected failure"
    );

    // Timeout injection on a mutation: no object, no second object, no state change.
    let (status, _) = admin(
        &server,
        "/_admin/injection",
        json!({"fail": {"host": "mock-gitlab", "count": 1, "timeout_ms": 50}}),
    );
    assert_eq!(status, 200);
    let mr_body = json!({
        "source_branch": "fault-branch",
        "target_branch": "main",
        "title": "Fault MR",
        "description": ""
    });
    let (status, body, _) = call(
        &server,
        "mock-gitlab",
        "POST",
        "/api/v4/projects/101/merge_requests",
        Some(mr_body),
    );
    assert_eq!(status, 504, "{body}");
    assert_eq!(body, json!({"message": "504 Gateway Timeout"}));
    let (status, mrs, _) = call(
        &server,
        "mock-gitlab",
        "GET",
        "/api/v4/projects/101/merge_requests?state=opened",
        None,
    );
    assert_eq!(status, 200);
    assert_eq!(
        mrs.as_array().unwrap().len(),
        0,
        "injected timeout must not mutate state"
    );

    let counts = counters(&server);
    let gitlab = &counts["mock-gitlab"];
    assert_eq!(gitlab["injected_failures"], 2, "{gitlab}");
    assert_eq!(gitlab["by_status"]["503"], 1, "{gitlab}");
    assert_eq!(gitlab["by_status"]["504"], 1, "{gitlab}");
    // baseline projects request counted before injection was enabled.
    assert_eq!(gitlab["total"], 5, "{gitlab}");
    assert_eq!(gitlab["by_status"]["200"], 3, "{gitlab}");

    // reset clears injection config and counters.
    let (status, _) = admin(&server, "/_admin/reset", json!({}));
    assert_eq!(status, 200);
    let (status, _, _) = call(&server, "mock-gitlab", "GET", "/api/v4/projects", None);
    assert_eq!(status, 200);
    let counts = counters(&server);
    assert_eq!(counts["mock-gitlab"]["total"], 1);
    assert_eq!(counts["mock-gitlab"]["injected_failures"], 0);
}

#[test]
fn malformed_injection_and_rate_limit_config_are_rejected() {
    let server = MockServer::start_default().unwrap();
    for body in [
        json!({"fail": {"host": "unknown-host", "count": 1, "status": 503}}),
        json!({"fail": {"host": "mock-gitlab", "count": 0, "status": 503}}),
        json!({"fail": {"host": "mock-gitlab", "count": 1, "status": 503, "timeout_ms": 10}}),
        json!({"fail": {"host": "mock-gitlab", "count": 1}}),
        json!({"fail": {"host": "mock-gitlab", "count": 1, "status": 999}}),
        json!({"latency": {"host": "mock-gitlab", "delay_ms": 0, "count": 1}}),
        json!({"latency": {"host": "mock-gitlab", "delay_ms": 100, "count": 1, "extra": true}}),
        json!({"unknown": true}),
    ] {
        let (status, value) = admin(&server, "/_admin/injection", body.clone());
        assert_eq!(status, 400, "body {body} -> {value}");
        assert_eq!(value["error"]["code"], "invalid_input");
    }
    let (status, _, _) = call(&server, "mock-gitlab", "GET", "/api/v4/projects", None);
    assert_eq!(
        status, 200,
        "malformed config must not leave an active fault"
    );

    for body in [
        json!({"host": "unknown-host", "max_requests": 1, "window_ms": 1000}),
        json!({"host": "mock-gitlab", "max_requests": 0, "window_ms": 1000}),
        json!({"host": "mock-gitlab", "max_requests": 1, "window_ms": 0}),
        json!({"host": "mock-gitlab", "max_requests": 1}),
        json!({"host": "mock-gitlab", "max_requests": 1, "window_ms": 1000, "extra": 1}),
    ] {
        let (status, value) = admin(&server, "/_admin/rate_limit", body);
        assert_eq!(status, 400, "{value}");
    }
    for _ in 0..4 {
        let (status, _, _) = call(&server, "mock-gitlab", "GET", "/api/v4/projects", None);
        assert_eq!(status, 200, "rejected rate-limit config must not activate");
    }
    // Admin endpoints require the fixture token.
    let (status, _, _) = raw_request(
        &server,
        "mock-gitlab",
        "POST",
        "/_admin/injection",
        None,
        Some(&json!({"fail": {"host": "mock-gitlab", "count": 1, "status": 503}})),
    );
    assert_eq!(status, 401);
    let (status, _, _) = raw_request(
        &server,
        "mock-gitlab",
        "GET",
        "/_admin/counters",
        None,
        None,
    );
    assert_eq!(status, 401);
}

#[test]
fn latency_injection_is_opt_in_host_scoped_and_disables() {
    let server = MockServer::start_default().unwrap();
    let (status, _) = admin(
        &server,
        "/_admin/injection",
        json!({"latency": {"host": "mock-gitlab", "delay_ms": 150, "count": 1}}),
    );
    assert_eq!(status, 200);
    let started = Instant::now();
    let (status, _, _) = call(&server, "mock-gitlab", "GET", "/api/v4/projects", None);
    let delayed = started.elapsed();
    assert_eq!(status, 200);
    assert!(
        delayed >= Duration::from_millis(130),
        "delayed request took {delayed:?}"
    );
    let started = Instant::now();
    let (status, _, _) = call(&server, "mock-gitlab", "GET", "/api/v4/projects", None);
    let normal = started.elapsed();
    assert_eq!(status, 200);
    assert!(
        normal < Duration::from_millis(100),
        "latency must not persist: {normal:?}"
    );

    // Host isolation and explicit disable.
    let (status, _) = admin(
        &server,
        "/_admin/injection",
        json!({"latency": {"host": "mock-jira", "delay_ms": 150, "count": 5}}),
    );
    assert_eq!(status, 200);
    let started = Instant::now();
    let (status, _, _) = call(&server, "mock-gitlab", "GET", "/api/v4/projects", None);
    assert_eq!(status, 200);
    assert!(
        started.elapsed() < Duration::from_millis(100),
        "lag must not leak across hosts"
    );
    let started = Instant::now();
    let (status, _, _) = call(&server, "mock-jira", "GET", "/rest/api/2/myself", None);
    assert_eq!(status, 200);
    assert!(started.elapsed() >= Duration::from_millis(130));
    let (status, _) = admin(&server, "/_admin/injection", json!({"latency": null}));
    assert_eq!(status, 200);
    let started = Instant::now();
    let (status, _, _) = call(&server, "mock-jira", "GET", "/rest/api/2/myself", None);
    assert_eq!(status, 200);
    assert!(
        started.elapsed() < Duration::from_millis(100),
        "disable must restore baseline latency"
    );
}

#[test]
fn rate_limit_isolated_admin_and_health_exempt_and_counters_exact() {
    let server = MockServer::start_default().unwrap();
    let (status, _) = admin(
        &server,
        "/_admin/rate_limit",
        json!({"host": "mock-gitlab", "max_requests": 2, "window_ms": 60000}),
    );
    assert_eq!(status, 200);
    let (status, before, _) = call(&server, "mock-gitlab", "GET", "/api/v4/projects", None);
    assert_eq!(status, 200);
    let (status, _, _) = call(&server, "mock-gitlab", "GET", "/api/v4/projects", None);
    assert_eq!(status, 200);
    let (status, body, headers) = call(&server, "mock-gitlab", "GET", "/api/v4/projects", None);
    assert_eq!(status, 429, "{body}");
    assert_eq!(body, json!({"message": "429 Too Many Requests"}));
    assert!(headers
        .iter()
        .any(|(k, v)| k == "retry-after" && v.parse::<u64>().unwrap_or(0) >= 1));
    // State is unchanged while limited.
    let (status, _) = admin(&server, "/_admin/reset", json!({}));
    assert_eq!(status, 200);
    let (status, after, _) = call(&server, "mock-gitlab", "GET", "/api/v4/projects", None);
    assert_eq!(status, 200);
    assert_eq!(after, before);

    // Rate limiting one host never leaks to another host.
    let (status, _) = admin(
        &server,
        "/_admin/rate_limit",
        json!({"host": "mock-gitlab", "max_requests": 1, "window_ms": 60000}),
    );
    assert_eq!(status, 200);
    let (status, _, _) = call(&server, "mock-gitlab", "GET", "/api/v4/projects", None);
    assert_eq!(status, 200);
    let (status, _, _) = call(&server, "mock-gitlab", "GET", "/api/v4/projects", None);
    assert_eq!(status, 429);
    let (status, _, _) = call(&server, "mock-llm", "GET", "/v1/models", None);
    assert_eq!(status, 200, "limit must not leak to another mock host");

    // Reset and health stay available while a host is limited.
    let (status, _, _) = call(&server, "mock-gitlab", "GET", "/healthz", None);
    assert_eq!(status, 200);
    let (status, body) = admin(&server, "/_admin/reset", json!({}));
    assert_eq!(status, 200);
    assert_eq!(body, json!({"ok": true}));

    // Counters: every traffic request counted exactly once by outcome; admin/health excluded.
    let (status, _) = admin(
        &server,
        "/_admin/rate_limit",
        json!({"host": "mock-gitlab", "max_requests": 1, "window_ms": 60000}),
    );
    assert_eq!(status, 200);
    let (status, _, _) = call(&server, "mock-gitlab", "GET", "/api/v4/projects", None);
    assert_eq!(status, 200);
    let (status, _, _) = call(&server, "mock-gitlab", "GET", "/api/v4/projects", None);
    assert_eq!(status, 429);
    let (status, _, _) = call(&server, "mock-gitlab", "GET", "/healthz", None);
    assert_eq!(status, 200);
    let (status, _, _) = call(&server, "mock-gitlab", "GET", "/api/v4/projects", None);
    assert_eq!(status, 429);
    let counts = counters(&server);
    let gitlab = &counts["mock-gitlab"];
    assert_eq!(gitlab["total"], 3, "{gitlab}");
    assert_eq!(gitlab["by_status"]["200"], 1, "{gitlab}");
    assert_eq!(gitlab["by_status"]["429"], 2, "{gitlab}");
    assert_eq!(gitlab["rate_limited"], 2, "{gitlab}");
    let again = counters(&server);
    assert_eq!(again, counts, "reading counters must not change them");
}

#[test]
fn counters_cover_mixed_outcomes_without_double_count() {
    let server = MockServer::start_default().unwrap();
    let (status, _, _) = call(&server, "mock-gitlab", "GET", "/api/v4/projects", None);
    assert_eq!(status, 200);
    let (status, _, _) = raw_request(
        &server,
        "mock-gitlab",
        "GET",
        "/api/v4/projects",
        None,
        None,
    );
    assert_eq!(status, 401);
    let (status, _, _) = call(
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
    assert_eq!(status, 400);
    let completions_before = server
        .state
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .llm
        .completions;
    assert_eq!(
        completions_before, 0,
        "invalid effort must not count a completion"
    );
    let (status, _, _) = call(
        &server,
        "mock-llm",
        "POST",
        "/v1/chat/completions",
        Some(json!({
            "model": "pemo-chat",
            "messages": [{"role": "user", "content": "hi"}]
        })),
    );
    assert_eq!(status, 200);
    let counts = counters(&server);
    assert_eq!(counts["mock-gitlab"]["total"], 2, "{counts}");
    assert_eq!(
        counts["mock-gitlab"]["by_status"],
        json!({"200": 1, "401": 1})
    );
    assert_eq!(counts["mock-llm"]["total"], 2, "{counts}");
    assert_eq!(
        counts["mock-llm"]["by_status"],
        json!({"200": 1, "400": 1})
    );
    assert_eq!(counts["mock-jira"]["total"], 0, "{counts}");
    let completions_after = server
        .state
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .llm
        .completions;
    assert_eq!(completions_after, 1);
}
