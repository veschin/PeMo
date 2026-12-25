use base64::Engine as _;
use pemo_mocks::MockServer;
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::net::TcpStream;

const TOKEN: &str = "pemo-fixture-token";

fn request(
    server: &MockServer,
    host: &str,
    method: &str,
    path: &str,
    token: Option<&str>,
    key: Option<&str>,
    body: Option<&str>,
) -> (u16, String, String) {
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
    stream.write_all(req.as_bytes()).unwrap();
    let mut raw = String::new();
    stream.read_to_string(&mut raw).unwrap();
    let (head, resp_body) = raw.split_once("\r\n\r\n").unwrap_or((&raw, ""));
    let status = head
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    (status, head.to_string(), resp_body.to_string())
}

fn call(
    server: &MockServer,
    host: &str,
    method: &str,
    path: &str,
    body: Option<Value>,
    key: Option<&str>,
) -> (u16, Value, String) {
    let body_str = body.map(|v| v.to_string());
    let (status, headers, raw) = request(
        server,
        host,
        method,
        path,
        Some(TOKEN),
        key,
        body_str.as_deref(),
    );
    let value = serde_json::from_str(&raw).unwrap_or_else(|_| json!({"_raw": raw}));
    (status, value, headers)
}

#[test]
fn gitlab_target_version_reads_and_commits() {
    let server = MockServer::start_default().unwrap();
    let (status, version, _) = call(&server, "mock-gitlab", "GET", "/api/v4/version", None, None);
    assert_eq!(status, 200);
    assert_eq!(
        version,
        json!({"version": "18.11.15", "revision": "9035cc7408a", "enterprise": false})
    );
    let (status, projects, _) = call(
        &server,
        "mock-gitlab",
        "GET",
        "/api/v4/projects",
        None,
        None,
    );
    assert_eq!(status, 200);
    let ids: Vec<u64> = projects
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["id"].as_u64().unwrap())
        .collect();
    assert_eq!(ids, vec![101, 102, 103, 104, 105, 106]);
    let (status, project, _) = call(
        &server,
        "mock-gitlab",
        "GET",
        "/api/v4/projects/101",
        None,
        None,
    );
    assert_eq!(status, 200);
    assert_eq!(project["path_with_namespace"], "demo/orders-service");
    let (status, branch, _) = call(
        &server,
        "mock-gitlab",
        "GET",
        "/api/v4/projects/101/repository/branches/main",
        None,
        None,
    );
    assert_eq!(status, 200);
    assert_eq!(branch["commit"]["id"], "1".repeat(40));
    assert_eq!(branch["commit"]["short_id"], "1111111");
    let (status, file, _) = call(
        &server,
        "mock-gitlab",
        "GET",
        "/api/v4/projects/101/repository/files/src%2Fapp.py?ref=main",
        None,
        None,
    );
    assert_eq!(status, 200);
    let decoded = base64::engine::general_purpose::STANDARD
        .decode(file["content"].as_str().unwrap())
        .unwrap();
    assert!(String::from_utf8(decoded).unwrap().contains("def total"));
    let (status, file102, _) = call(&server, "mock-gitlab", "GET", "/api/v4/projects/102/repository/files/src%2Fmain%2Fjava%2Fcom%2Fdemo%2FPayments.java?ref=main", None, None);
    assert_eq!(status, 200);
    let decoded = base64::engine::general_purpose::STANDARD
        .decode(file102["content"].as_str().unwrap())
        .unwrap();
    assert!(String::from_utf8(decoded)
        .unwrap()
        .contains("class Payments"));
    let (status, missing, _) = call(
        &server,
        "mock-gitlab",
        "GET",
        "/api/v4/projects/101/repository/files/nope?ref=main",
        None,
        None,
    );
    assert_eq!(status, 404);
    assert_eq!(missing, json!({"message": "404 Not Found"}));

    let commit = json!({
        "branch": "pemo/docs", "start_branch": "main", "commit_message": "docs update",
        "actions": [{"action": "update", "file_path": "docs/llm/overview.md", "content": "# Updated\n"}]
    });
    let (status, first, _) = call(
        &server,
        "mock-gitlab",
        "POST",
        "/api/v4/projects/101/repository/commits",
        Some(commit.clone()),
        Some("commit-K"),
    );
    assert_eq!(status, 201);
    assert_eq!(first["branch"], "pemo/docs");
    let sha = first["id"].as_str().unwrap().to_string();
    assert_eq!(sha.len(), 40);
    let (status, replay, _) = call(
        &server,
        "mock-gitlab",
        "POST",
        "/api/v4/projects/101/repository/commits",
        Some(commit),
        Some("commit-K"),
    );
    assert_eq!(status, 201);
    assert_eq!(replay["id"], sha);
    let (status, conflict, _) = call(
        &server,
        "mock-gitlab",
        "POST",
        "/api/v4/projects/101/repository/commits",
        Some(json!({
            "branch": "pemo/docs", "commit_message": "different",
            "actions": [{"action": "update", "file_path": "docs/llm/overview.md", "content": "x"}]
        })),
        Some("commit-K"),
    );
    assert_eq!(status, 409);
    assert_eq!(conflict, json!({"message": "409 Conflict"}));
    let (status, file, _) = call(
        &server,
        "mock-gitlab",
        "GET",
        "/api/v4/projects/101/repository/files/docs%2Fllm%2Foverview.md?ref=pemo%2Fdocs",
        None,
        None,
    );
    assert_eq!(status, 200);
    let decoded = base64::engine::general_purpose::STANDARD
        .decode(file["content"].as_str().unwrap())
        .unwrap();
    assert_eq!(String::from_utf8(decoded).unwrap(), "# Updated\n");

    let mr_body = json!({"source_branch": "pemo/docs", "target_branch": "main", "title": "Update docs", "description": "d"});
    let (status, mr, _) = call(
        &server,
        "mock-gitlab",
        "POST",
        "/api/v4/projects/101/merge_requests",
        Some(mr_body),
        Some("mr-K"),
    );
    assert_eq!(status, 201);
    assert_eq!(mr["id"], 5001);
    assert_eq!(mr["iid"], 1);
    assert_eq!(
        mr["web_url"],
        "http://mock-gitlab:8080/demo/orders-service/-/merge_requests/1"
    );
    assert_eq!(mr["state"], "opened");
    assert_eq!(mr["sha"], sha);
    let (status, merged, _) = call(
        &server,
        "mock-gitlab",
        "PUT",
        "/api/v4/projects/101/merge_requests/1/merge",
        None,
        Some("merge-K"),
    );
    assert_eq!(status, 200);
    assert_eq!(merged["state"], "merged");
    assert!(merged["merged_at"].as_str().unwrap().ends_with('Z'));
    let (status, merged_replay, _) = call(
        &server,
        "mock-gitlab",
        "PUT",
        "/api/v4/projects/101/merge_requests/1/merge",
        None,
        Some("merge-K"),
    );
    assert_eq!(status, 200);
    assert_eq!(merged_replay, merged);
    let (status, file, _) = call(
        &server,
        "mock-gitlab",
        "GET",
        "/api/v4/projects/101/repository/files/docs%2Fllm%2Foverview.md?ref=main",
        None,
        None,
    );
    assert_eq!(status, 200);
    let decoded = base64::engine::general_purpose::STANDARD
        .decode(file["content"].as_str().unwrap())
        .unwrap();
    assert_eq!(String::from_utf8(decoded).unwrap(), "# Updated\n");
}

#[test]
fn jira_target_version_and_state() {
    let server = MockServer::start_default().unwrap();
    let (status, info, _) = call(
        &server,
        "mock-jira",
        "GET",
        "/rest/api/2/serverInfo",
        None,
        None,
    );
    assert_eq!(status, 200);
    assert_eq!(info["version"], "9.4.17");
    assert_eq!(info["deploymentType"], "Server");
    let (status, myself, _) = call(
        &server,
        "mock-jira",
        "GET",
        "/rest/api/2/myself",
        None,
        None,
    );
    assert_eq!(status, 200);
    assert_eq!(
        myself,
        json!({"name": "pemo-runner", "displayName": "Pemo Runner"})
    );
    let (status, links, _) = call(
        &server,
        "mock-jira",
        "GET",
        "/rest/api/2/issueLinkType",
        None,
        None,
    );
    assert_eq!(status, 200);
    assert!(links["issueLinkTypes"]
        .as_array()
        .unwrap()
        .iter()
        .any(|l| l["name"] == "Relates"));
    let (status, demo, _) = call(
        &server,
        "mock-jira",
        "GET",
        "/rest/api/2/issue/DEMO-1",
        None,
        None,
    );
    assert_eq!(status, 200);
    assert_eq!(demo["fields"]["project"]["key"], "DEMO");
    let (status, search, _) = call(
        &server,
        "mock-jira",
        "POST",
        "/rest/api/2/search",
        Some(json!({"jql": "project = PAY"})),
        None,
    );
    assert_eq!(status, 200);
    let issues = search["issues"].as_array().unwrap();
    assert_eq!(issues.len(), 7);
    assert_eq!(issues[0]["key"], "PAY-101");
    let pay103 = issues.iter().find(|i| i["key"] == "PAY-103").unwrap();
    assert_eq!(pay103["fields"]["service"], "unknown-service");
    let pay107 = issues.iter().find(|i| i["key"] == "PAY-107").unwrap();
    assert!(pay107["fields"]["description"]
        .as_str()
        .unwrap()
        .contains("billing-admin"));
    let (status, ready, _) = call(
        &server,
        "mock-jira",
        "POST",
        "/rest/api/2/search",
        Some(json!({"jql": "project = PAY AND status = Ready"})),
        None,
    );
    assert_eq!(status, 200);
    assert_eq!(ready["issues"].as_array().unwrap().len(), 7);
    let (status, transitions, _) = call(
        &server,
        "mock-jira",
        "GET",
        "/rest/api/2/issue/PAY-104/transitions",
        None,
        None,
    );
    assert_eq!(status, 200);
    let names: Vec<&str> = transitions["transitions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert!(
        names.contains(&"In Progress") && names.contains(&"Done") && names.contains(&"Cancelled")
    );
    let (status, _, _) = call(
        &server,
        "mock-jira",
        "POST",
        "/rest/api/2/issue/PAY-104/transitions",
        Some(json!({"transition": {"id": "31"}})),
        None,
    );
    assert_eq!(status, 204);
    let (_, issue, _) = call(
        &server,
        "mock-jira",
        "GET",
        "/rest/api/2/issue/PAY-104",
        None,
        None,
    );
    assert_eq!(issue["fields"]["status"]["name"], "Cancelled");
    let (status, _, _) = call(
        &server,
        "mock-jira",
        "POST",
        "/rest/api/2/issue/PAY-104/transitions",
        Some(json!({"transition": {"id": "31"}})),
        None,
    );
    assert_eq!(status, 400);
}

#[test]
fn confluence_target_version_and_cql() {
    let server = MockServer::start_default().unwrap();
    let (status, space, _) = call(
        &server,
        "mock-confluence",
        "GET",
        "/rest/api/space/DOCS",
        None,
        None,
    );
    assert_eq!(status, 200);
    assert_eq!(space["key"], "DOCS");
    assert_eq!(space["id"], 1000);
    let (status, spaces, _) = call(
        &server,
        "mock-confluence",
        "GET",
        "/rest/api/space",
        None,
        None,
    );
    assert_eq!(status, 200);
    assert_eq!(spaces["results"][0]["key"], "DOCS");
    let (status, search, _) = call(
        &server,
        "mock-confluence",
        "GET",
        "/rest/api/content/search?cql=space%20%3D%20DOCS",
        None,
        None,
    );
    assert_eq!(status, 200);
    assert_eq!(search["results"].as_array().unwrap().len(), 4);
    let (status, search, _) = call(
        &server,
        "mock-confluence",
        "GET",
        "/rest/api/content/search?cql=title%20~%20%22Release%22",
        None,
        None,
    );
    assert_eq!(status, 200);
    assert_eq!(search["results"].as_array().unwrap().len(), 1);
    assert_eq!(search["results"][0]["title"], "Release Policy");
    let (status, _, _) = call(
        &server,
        "mock-confluence",
        "GET",
        "/rest/api/content/search?cql=bogus",
        None,
        None,
    );
    assert_eq!(status, 400);
    let update = json!({"version": {"number": 6}, "title": "Orders Service v2", "body": {"storage": {"value": "<p>Updated</p>"}}});
    let (status, page, _) = call(
        &server,
        "mock-confluence",
        "PUT",
        "/rest/api/content/1001",
        Some(update),
        Some("conf-K"),
    );
    assert_eq!(status, 200);
    assert_eq!(page["version"]["number"], 6);
    assert_eq!(page["title"], "Orders Service v2");
    let (status, replay, _) = call(
        &server,
        "mock-confluence",
        "PUT",
        "/rest/api/content/1001",
        Some(
            json!({"version": {"number": 6}, "title": "Orders Service v2", "body": {"storage": {"value": "<p>Updated</p>"}}}),
        ),
        Some("conf-K"),
    );
    assert_eq!(status, 200);
    assert_eq!(replay, page);
    let (status, _, _) = call(
        &server,
        "mock-confluence",
        "DELETE",
        "/rest/api/content/1004",
        None,
        Some("del-K"),
    );
    assert_eq!(status, 204);
    let (status, _, _) = call(
        &server,
        "mock-confluence",
        "DELETE",
        "/rest/api/content/1004",
        None,
        Some("del-K"),
    );
    assert_eq!(status, 204);
    let (status, _, _) = call(
        &server,
        "mock-confluence",
        "GET",
        "/rest/api/content/1004",
        None,
        None,
    );
    assert_eq!(status, 404);
}

#[test]
fn llm_target_version_features_and_streaming() {
    let server = MockServer::start_default().unwrap();
    let (status, models, _) = call(&server, "mock-llm", "GET", "/v1/models", None, None);
    assert_eq!(status, 200);
    assert_eq!(models["data"][0]["id"], "pemo-chat");
    let (status, embeddings, _) = call(
        &server,
        "mock-llm",
        "POST",
        "/v1/embeddings",
        Some(json!({"model": "pemo-chat", "input": ["a b", "c"]})),
        None,
    );
    assert_eq!(status, 200);
    assert_eq!(embeddings["data"].as_array().unwrap().len(), 2);
    assert_eq!(embeddings["data"][0]["embedding"], json!([0.1, 0.2, 0.3]));
    assert!(embeddings["usage"]["total_tokens"].as_u64().unwrap() >= 2);

    let (status, docs, _) = call(
        &server,
        "mock-llm",
        "POST",
        "/v1/chat/completions",
        Some(json!({
            "model": "pemo-chat",
            "messages": [{"role": "user", "content": "PEMO_LLM_DOCS_FIXTURE please"}],
            "response_format": {"type": "json_object"}
        })),
        None,
    );
    assert_eq!(status, 200);
    let msg = &docs["choices"][0]["message"];
    assert_eq!(
        msg["content"].as_str().unwrap(),
        pemo_mocks::fixtures::DOCS_FIXTURE_CONTENT
    );
    assert_eq!(msg["reasoning_content"], "Fixture reasoning for llm-docs.");
    let (_, unit, _) = call(
        &server,
        "mock-llm",
        "POST",
        "/v1/chat/completions",
        Some(json!({
            "model": "pemo-chat", "messages": [{"role": "user", "content": "PEMO_UNIT_TESTS_FIXTURE"}]
        })),
        None,
    );
    assert_eq!(
        unit["choices"][0]["message"]["content"].as_str().unwrap(),
        pemo_mocks::fixtures::UNIT_TESTS_FIXTURE_CONTENT
    );
    let (_, backlog, _) = call(
        &server,
        "mock-llm",
        "POST",
        "/v1/chat/completions",
        Some(json!({
            "model": "pemo-chat", "messages": [{"role": "user", "content": "PEMO_BACKLOG_FIXTURE"}]
        })),
        None,
    );
    assert_eq!(
        backlog["choices"][0]["message"]["content"]
            .as_str()
            .unwrap(),
        pemo_mocks::fixtures::BACKLOG_FIXTURE_CONTENT
    );

    let (status, tools, _) = call(
        &server,
        "mock-llm",
        "POST",
        "/v1/chat/completions",
        Some(json!({
            "model": "pemo-chat",
            "messages": [{"role": "user", "content": "use a tool"}],
            "tools": [{"type": "function", "function": {"name": "read_file", "parameters": {}}}]
        })),
        None,
    );
    assert_eq!(status, 200);
    assert_eq!(
        tools["choices"][0]["message"]["tool_calls"][0]["function"]["name"],
        "read_file"
    );
    assert_eq!(tools["choices"][0]["finish_reason"], "tool_calls");
    let (status, image, _) = call(
        &server,
        "mock-llm",
        "POST",
        "/v1/chat/completions",
        Some(json!({
            "model": "pemo-chat",
            "messages": [{"role": "user", "content": [{"type": "text", "text": "see"}, {"type": "image_url", "image_url": {"url": "data:image/png;base64,AA=="}}]}]
        })),
        None,
    );
    assert_eq!(status, 200);
    assert_eq!(image["choices"][0]["message"]["content"], "Image received.");

    let (status, headers, raw) = request(&server, "mock-llm", "POST", "/v1/chat/completions", Some(TOKEN), None, Some(&json!({
        "model": "pemo-chat", "messages": [{"role": "user", "content": "PEMO_LLM_DOCS_FIXTURE"}], "stream": true
    }).to_string()));
    assert_eq!(status, 200);
    assert!(headers.to_ascii_lowercase().contains("text/event-stream"));
    assert!(raw.contains("data: ") && raw.contains("[DONE]"));
    let lines: Vec<&str> = raw.lines().filter(|l| l.starts_with("data: ")).collect();
    assert!(lines.len() >= 3);
    let last_json: Value =
        serde_json::from_str(lines[lines.len() - 2].trim_start_matches("data: ")).unwrap();
    assert!(last_json["usage"]["total_tokens"].as_u64().unwrap() > 0);
    assert!(lines.iter().any(|l| l.contains("\"reasoning_content\"")));
    assert!(lines.iter().any(|l| l.contains("\"content\"")));
    let model = lines.iter().any(|l| l.contains("pemo-chat"));
    assert!(model);
}

#[test]
fn trivy_svace_and_rag_contracts() {
    let server = MockServer::start_default().unwrap();
    let (status, trivy101, _) = call(
        &server,
        "mock-trivy",
        "GET",
        "/api/v1/findings?project=101",
        None,
        None,
    );
    assert_eq!(status, 200);
    assert_eq!(trivy101["findings"][0]["id"], "CVE-2026-0001");
    assert_eq!(trivy101["findings"][0]["file"], "src/app.py");
    assert_eq!(trivy101["findings"][0]["package"], "openssl");
    let (status, trivy102, _) = call(
        &server,
        "mock-trivy",
        "GET",
        "/api/v1/findings?project=102",
        None,
        None,
    );
    assert_eq!(status, 200);
    assert_eq!(trivy102["findings"][0]["package"], "jackson");
    assert_eq!(
        trivy102["findings"][0]["file"],
        "src/main/java/com/demo/Payments.java"
    );
    let (status, _, _) = call(
        &server,
        "mock-trivy",
        "GET",
        "/api/v1/findings?project=999",
        None,
        None,
    );
    assert_eq!(status, 404);
    let (status, _, _) = request(
        &server,
        "mock-trivy",
        "GET",
        "/api/v1/findings?project=101",
        None,
        None,
        None,
    );
    assert_eq!(status, 401);
    let (status, svace, _) = call(
        &server,
        "mock-svace",
        "GET",
        "/svace/findings?project=102",
        None,
        None,
    );
    assert_eq!(status, 200);
    assert_eq!(svace["findings"][0]["id"], "SVACE-0001");
    assert_eq!(
        svace["findings"][0]["file"],
        "src/main/java/com/demo/Payments.java"
    );
    let (status, svace101, _) = call(
        &server,
        "mock-svace",
        "GET",
        "/svace/findings?project=101",
        None,
        None,
    );
    assert_eq!(status, 200);
    assert_eq!(svace101["findings"].as_array().unwrap().len(), 0);

    let put = json!({"version": 3, "chunks": [
        {"id": "c1", "text": "one", "embedding": [0.1, 0.2, 0.3]},
        {"id": "c2", "text": "two", "embedding": [0.4, 0.5, 0.6]}
    ]});
    let (status, doc, _) = call(
        &server,
        "mock-rag",
        "PUT",
        "/api/v1/documents/1003",
        Some(put.clone()),
        Some("rag-K"),
    );
    assert_eq!(status, 200);
    assert_eq!(
        doc,
        json!({"page_id": "1003", "version": 3, "chunks": 2})
    );
    let (status, replay, _) = call(
        &server,
        "mock-rag",
        "PUT",
        "/api/v1/documents/1003",
        Some(put),
        Some("rag-K"),
    );
    assert_eq!(status, 200);
    assert_eq!(replay, doc);
    let (status, _, _) = call(
        &server,
        "mock-rag",
        "PUT",
        "/api/v1/documents/1003",
        Some(json!({"version": 4, "chunks": []})),
        Some("rag-K"),
    );
    assert_eq!(status, 409);
    let (status, listed, _) = call(&server, "mock-rag", "GET", "/api/v1/documents", None, None);
    assert_eq!(status, 200);
    assert_eq!(listed["documents"][0]["version"], 3);
    let (status, stored, _) = call(
        &server,
        "mock-rag",
        "GET",
        "/api/v1/documents/1003",
        None,
        None,
    );
    assert_eq!(status, 200);
    assert_eq!(stored["chunks"].as_array().unwrap().len(), 2);
    let replacement =
        json!({"version": 4, "chunks": [{"id": "c3", "text": "three", "embedding": [0.7]}]});
    let (status, _, _) = call(
        &server,
        "mock-rag",
        "PUT",
        "/api/v1/documents/1003",
        Some(replacement),
        Some("rag-K2"),
    );
    assert_eq!(status, 200);
    let (_, stored, _) = call(
        &server,
        "mock-rag",
        "GET",
        "/api/v1/documents/1003",
        None,
        None,
    );
    assert_eq!(stored["version"], 4);
    assert_eq!(stored["chunks"].as_array().unwrap().len(), 1);
    assert_eq!(stored["chunks"][0]["id"], "c3");
    let (status, _, _) = call(
        &server,
        "mock-rag",
        "DELETE",
        "/api/v1/documents/1003",
        None,
        Some("rag-del"),
    );
    assert_eq!(status, 204);
    let (status, _, _) = call(
        &server,
        "mock-rag",
        "GET",
        "/api/v1/documents/1003",
        None,
        None,
    );
    assert_eq!(status, 404);
    let (status, _, _) = call(
        &server,
        "mock-rag",
        "DELETE",
        "/api/v1/documents/1003",
        None,
        Some("rag-del"),
    );
    assert_eq!(status, 204);
    let (status, _, _) = call(&server, "mock-rag", "GET", "/api/v1/documents/", None, None);
    assert_eq!(status, 404);
}
