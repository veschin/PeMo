use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use crate::http::{Request, Response};
use crate::state::MockState;
use crate::util::{
    decode_segment, error_response, idem_key, input_hash, method_not_allowed, not_found,
    parse_json_body, require_auth, with_idempotency,
};

pub const HOST: &str = "mock-rag";

#[derive(Clone)]
pub struct Document {
    pub version: u64,
    pub chunks: Vec<Value>,
}

pub struct RagState {
    pub docs: BTreeMap<String, Document>,
}

impl Default for RagState {
    fn default() -> Self {
        Self::new()
    }
}

impl RagState {
    pub fn new() -> Self {
        Self {
            docs: BTreeMap::new(),
        }
    }
}

pub fn handle(req: &Request, token: &str, state: &Arc<Mutex<MockState>>) -> Response {
    let path = req.path.as_str();
    if path == "/api/v1/documents" {
        if req.method != "GET" {
            return method_not_allowed(HOST);
        }
        if let Some(r) = require_auth(HOST, req, token) {
            return r;
        }
        let guard = state.lock().unwrap_or_else(|e| e.into_inner());
        let documents: Vec<Value> = guard
            .rag
            .docs
            .iter()
            .map(|(page_id, doc)| json!({"page_id": page_id, "version": doc.version}))
            .collect();
        return Response::json(200, json!({"documents": documents}));
    }
    if let Some(rest) = path.strip_prefix("/api/v1/documents/") {
        if rest.is_empty() || rest.contains('/') {
            return not_found(HOST);
        }
        let page_id = decode_segment(rest);
        if page_id.is_empty() {
            return not_found(HOST);
        }
        if req.method == "GET" {
            if let Some(r) = require_auth(HOST, req, token) {
                return r;
            }
            let guard = state.lock().unwrap_or_else(|e| e.into_inner());
            return match guard.rag.docs.get(&page_id) {
                Some(doc) => Response::json(
                    200,
                    json!({
                        "page_id": page_id, "version": doc.version, "chunks": doc.chunks
                    }),
                ),
                None => not_found(HOST),
            };
        }
        if req.method == "PUT" {
            if let Some(r) = require_auth(HOST, req, token) {
                return r;
            }
            return put_document(req, state, &page_id);
        }
        if req.method == "DELETE" {
            if let Some(r) = require_auth(HOST, req, token) {
                return r;
            }
            return delete_document(req, state, &page_id);
        }
        return method_not_allowed(HOST);
    }
    not_found(HOST)
}

fn put_document(req: &Request, state: &Arc<Mutex<MockState>>, page_id: &str) -> Response {
    let body = match parse_json_body(HOST, req) {
        Ok(v) => v,
        Err(r) => return r,
    };
    let key = idem_key(req);
    let hash = input_hash(req, Some(&body));
    with_idempotency(state, HOST, key.as_deref(), hash, |st| {
        let Some(version) = body.get("version").and_then(Value::as_u64) else {
            return Err(error_response(HOST, 400, "version is required"));
        };
        let Some(chunks) = body.get("chunks").and_then(Value::as_array) else {
            return Err(error_response(HOST, 400, "chunks are required"));
        };
        for chunk in chunks {
            let Some(id) = chunk
                .get("id")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
            else {
                return Err(error_response(HOST, 400, "chunk id is required"));
            };
            let _ = id;
            if chunk.get("text").and_then(Value::as_str).is_none() {
                return Err(error_response(HOST, 400, "chunk text is required"));
            }
            let Some(embedding) = chunk.get("embedding").and_then(Value::as_array) else {
                return Err(error_response(HOST, 400, "chunk embedding is required"));
            };
            if embedding.iter().any(|v| !v.is_number()) {
                return Err(error_response(HOST, 400, "embedding must be numeric"));
            }
        }
        let count = chunks.len();
        st.rag.docs.insert(
            page_id.to_string(),
            Document {
                version,
                chunks: chunks.clone(),
            },
        );
        Ok(Response::json(
            200,
            json!({"page_id": page_id, "version": version, "chunks": count}),
        ))
    })
}

fn delete_document(req: &Request, state: &Arc<Mutex<MockState>>, page_id: &str) -> Response {
    let key = idem_key(req);
    let hash = input_hash(req, None);
    with_idempotency(state, HOST, key.as_deref(), hash, |st| {
        if st.rag.docs.remove(page_id).is_some() {
            Ok(Response::empty(204))
        } else {
            Err(not_found(HOST))
        }
    })
}
