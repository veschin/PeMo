use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use crate::http::{Request, Response};
use crate::state::MockState;
use crate::util::{
    error_response, idem_key, input_hash, method_not_allowed, not_found, parse_json_body,
    require_auth, with_idempotency,
};

pub const HOST: &str = "mock-confluence";
pub const SPACE_ID: u64 = 1000;
pub const SPACE_KEY: &str = "DOCS";

#[derive(Clone)]
pub struct Page {
    pub id: String,
    pub title: String,
    pub version: u64,
    pub body: String,
}

pub struct ConfluenceState {
    pub pages: BTreeMap<String, Page>,
}

impl Default for ConfluenceState {
    fn default() -> Self {
        Self::new()
    }
}

impl ConfluenceState {
    pub fn new() -> Self {
        let mut pages = BTreeMap::new();
        let seed = [
            ("1001", "Orders Service", 5, "<p>Initial page</p>"),
            ("1002", "Onboarding", 1, "<p>Onboarding page</p>"),
            (
                "1003",
                "Release Policy",
                3,
                "<p>Release policy page</p>",
            ),
            ("1004", "Old Policy", 1, "<p>Old policy page</p>"),
        ];
        for (id, title, version, body) in seed {
            pages.insert(
                id.to_string(),
                Page {
                    id: id.to_string(),
                    title: title.to_string(),
                    version,
                    body: body.to_string(),
                },
            );
        }
        Self { pages }
    }
}

fn space_json() -> Value {
    json!({
        "id": SPACE_ID,
        "key": SPACE_KEY,
        "name": SPACE_KEY,
        "type": "global",
        "status": "current"
    })
}

fn page_json(page: &Page) -> Value {
    json!({
        "id": page.id,
        "type": "page",
        "status": "current",
        "title": page.title,
        "space": space_json(),
        "version": {"number": page.version, "when": "2026-01-01T00:00:00Z"},
        "body": {"storage": {"value": page.body, "representation": "storage"}}
    })
}

fn parse_cql(cql: &str) -> Result<Vec<(String, String, String)>, ()> {
    let trimmed = cql.trim();
    if trimmed.is_empty() {
        return Err(());
    }
    let lower = trimmed.to_ascii_lowercase();
    let without_order = match lower.find("order by") {
        Some(pos) => trimmed[..pos].trim(),
        None => trimmed,
    };
    let mut clauses = Vec::new();
    let mut current = without_order;
    loop {
        let lower_cur = current.to_ascii_lowercase();
        if let Some(pos) = lower_cur.find(" and ") {
            clauses.push(parse_cql_clause(&current[..pos])?);
            current = &current[pos + 5..];
        } else {
            clauses.push(parse_cql_clause(current)?);
            break;
        }
    }
    Ok(clauses)
}

fn parse_cql_clause(raw: &str) -> Result<(String, String, String), ()> {
    let clause = raw.trim();
    let (field, op, value) = if let Some((a, b)) = clause.split_once("!=") {
        (a.trim(), "!=", b.trim())
    } else if let Some((a, b)) = clause.split_once("~") {
        (a.trim(), "~", b.trim())
    } else if let Some((a, b)) = clause.split_once('=') {
        (a.trim(), "=", b.trim())
    } else {
        return Err(());
    };
    let field = field.to_ascii_lowercase();
    if !matches!(field.as_str(), "space" | "title" | "type" | "id") {
        return Err(());
    }
    let value = value.trim_matches('"').trim_matches('\'').to_string();
    if value.is_empty() {
        return Err(());
    }
    Ok((field, op.to_string(), value))
}

fn matches_cql(page: &Page, clause: &(String, String, String)) -> bool {
    let (field, op, value) = clause;
    let eq = |a: &str| a.eq_ignore_ascii_case(value);
    let contains = |a: &str| a.to_ascii_lowercase().contains(&value.to_ascii_lowercase());
    let base = match field.as_str() {
        "space" => eq(SPACE_KEY),
        "title" => {
            if op == "~" {
                contains(&page.title)
            } else {
                eq(&page.title)
            }
        }
        "type" => eq("page"),
        "id" => eq(&page.id),
        _ => false,
    };
    if op == "!=" {
        !base
    } else {
        base
    }
}

pub fn handle(req: &Request, token: &str, state: &Arc<Mutex<MockState>>) -> Response {
    let path = req.path.as_str();
    if path == "/rest/api/space" {
        if req.method != "GET" {
            return method_not_allowed(HOST);
        }
        if let Some(r) = require_auth(HOST, req, token) {
            return r;
        }
        return Response::json(
            200,
            json!({"results": [space_json()], "size": 1, "start": 0, "limit": 25}),
        );
    }
    if let Some(key) = path.strip_prefix("/rest/api/space/") {
        if req.method != "GET" {
            return method_not_allowed(HOST);
        }
        if let Some(r) = require_auth(HOST, req, token) {
            return r;
        }
        if key.eq_ignore_ascii_case(SPACE_KEY) {
            return Response::json(200, space_json());
        }
        return not_found(HOST);
    }
    if path == "/rest/api/content/search" {
        if req.method != "GET" {
            return method_not_allowed(HOST);
        }
        if let Some(r) = require_auth(HOST, req, token) {
            return r;
        }
        let Some(cql) = req.query.get("cql") else {
            return error_response(HOST, 400, "Bad Request");
        };
        let clauses = match parse_cql(cql) {
            Ok(c) => c,
            Err(()) => return error_response(HOST, 400, "Bad Request"),
        };
        let guard = state.lock().unwrap_or_else(|e| e.into_inner());
        let results: Vec<Value> = guard
            .confluence
            .pages
            .values()
            .filter(|page| clauses.iter().all(|c| matches_cql(page, c)))
            .map(page_json)
            .collect();
        return Response::json(
            200,
            json!({"results": results, "size": results.len(), "limit": 25, "start": 0}),
        );
    }
    if let Some(rest) = path.strip_prefix("/rest/api/content/") {
        if rest.is_empty() || rest.contains('/') {
            return not_found(HOST);
        }
        let page_id = rest.to_string();
        if req.method == "GET" {
            if let Some(r) = require_auth(HOST, req, token) {
                return r;
            }
            let guard = state.lock().unwrap_or_else(|e| e.into_inner());
            return match guard.confluence.pages.get(&page_id) {
                Some(page) => Response::json(200, page_json(page)),
                None => not_found(HOST),
            };
        }
        if req.method == "PUT" {
            if let Some(r) = require_auth(HOST, req, token) {
                return r;
            }
            return update_page(req, state, &page_id);
        }
        if req.method == "DELETE" {
            if let Some(r) = require_auth(HOST, req, token) {
                return r;
            }
            return delete_page(req, state, &page_id);
        }
        return method_not_allowed(HOST);
    }
    not_found(HOST)
}

fn update_page(req: &Request, state: &Arc<Mutex<MockState>>, page_id: &str) -> Response {
    let body = match parse_json_body(HOST, req) {
        Ok(v) => v,
        Err(r) => return r,
    };
    let key = idem_key(req);
    let hash = input_hash(req, Some(&body));
    with_idempotency(state, HOST, key.as_deref(), hash, |st| {
        let Some(page) = st.confluence.pages.get(page_id).cloned() else {
            return Err(not_found(HOST));
        };
        let number = body.pointer("/version/number").and_then(Value::as_u64);
        let Some(number) = number else {
            return Err(error_response(HOST, 400, "Bad Request"));
        };
        let storage = body.pointer("/body/storage/value").and_then(Value::as_str);
        let title = body.get("title").and_then(Value::as_str);
        if number != page.version + 1 {
            return Err(Response::json(
                409,
                json!({"statusCode": 409, "message": "Version must be incremented"}),
            ));
        }
        let Some(storage) = storage else {
            return Err(error_response(HOST, 400, "Bad Request"));
        };
        let updated = Page {
            id: page.id.clone(),
            title: title.unwrap_or(&page.title).to_string(),
            version: number,
            body: storage.to_string(),
        };
        let value = page_json(&updated);
        st.confluence.pages.insert(page_id.to_string(), updated);
        Ok(Response::json(200, value))
    })
}

fn delete_page(req: &Request, state: &Arc<Mutex<MockState>>, page_id: &str) -> Response {
    let key = idem_key(req);
    let hash = input_hash(req, None);
    with_idempotency(state, HOST, key.as_deref(), hash, |st| {
        if st.confluence.pages.remove(page_id).is_some() {
            Ok(Response::empty(204))
        } else {
            Err(not_found(HOST))
        }
    })
}
