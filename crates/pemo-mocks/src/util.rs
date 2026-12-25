use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::sync::{Arc, Mutex};

use crate::http::{Request, Response};
use crate::state::{IdemEntry, MockState};

pub fn decode_segment(input: &str) -> String {
    percent_encoding::percent_decode_str(input)
        .decode_utf8_lossy()
        .to_string()
}

pub fn error_response(host: &str, status: u16, message: &str) -> Response {
    match host {
        "mock-gitlab" => {
            let canonical = match status {
                400 => "400 Bad Request".to_string(),
                401 => "401 Unauthorized".to_string(),
                403 => "403 Forbidden".to_string(),
                404 => "404 Not Found".to_string(),
                405 => "405 Method Not Allowed".to_string(),
                409 => "409 Conflict".to_string(),
                429 => "429 Too Many Requests".to_string(),
                504 => "504 Gateway Timeout".to_string(),
                _ => format!("{status} {message}"),
            };
            Response::json(status, json!({"message": canonical}))
        }
        "mock-jira" => {
            let text = match status {
                401 => "Unauthorized".to_string(),
                404 => "Not Found".to_string(),
                405 => "Method Not Allowed".to_string(),
                409 => "Conflict".to_string(),
                _ => message.to_string(),
            };
            Response::json(status, json!({"errorMessages": [text], "errors": {}}))
        }
        "mock-confluence" => {
            let text = match status {
                401 => "Unauthorized".to_string(),
                404 => "Not Found".to_string(),
                405 => "Method Not Allowed".to_string(),
                409 => "Conflict".to_string(),
                _ => message.to_string(),
            };
            Response::json(status, json!({"statusCode": status, "message": text}))
        }
        "mock-llm" => {
            let (kind, code) = match status {
                401 => ("authentication_error", "unauthorized"),
                404 => ("not_found_error", "not_found"),
                405 => ("invalid_request_error", "method_not_allowed"),
                409 => ("invalid_request_error", "conflict"),
                _ => ("invalid_request_error", "invalid_request"),
            };
            Response::json(
                status,
                json!({"error": {"message": message, "type": kind, "code": code}}),
            )
        }
        _ => {
            let code = match status {
                400 => "invalid_input",
                401 => "unauthorized",
                403 => "forbidden",
                404 => "not_found",
                405 => "method_not_allowed",
                409 => "conflict",
                429 => "rate_limited",
                503 => "upstream_unavailable",
                504 => "upstream_timeout",
                _ => "error",
            };
            let retryable = matches!(status, 429 | 503 | 504);
            Response::json(
                status,
                json!({"error": {"code": code, "message": message, "retryable": retryable, "retry_after_ms": if retryable { 1000 } else { 0 }}}),
            )
        }
    }
}

pub fn not_found(host: &str) -> Response {
    let message = if host == "mock-gitlab" {
        "404 Not Found"
    } else {
        "Not Found"
    };
    error_response(host, 404, message)
}

pub fn method_not_allowed(host: &str) -> Response {
    let mut response = error_response(host, 405, "Method Not Allowed");
    response
        .headers
        .push(("Allow".to_string(), "GET, POST, PUT, DELETE".to_string()));
    response
}

pub fn has_fixture_token(req: &Request, token: &str) -> bool {
    let bearer = format!("Bearer {token}");
    if req.headers.get("authorization").map(|v| v.as_str()) == Some(bearer.as_str()) {
        return true;
    }
    if req.host == "mock-gitlab"
        && req.headers.get("private-token").map(|v| v.as_str()) == Some(token)
    {
        return true;
    }
    false
}

pub fn require_auth(host: &str, req: &Request, token: &str) -> Option<Response> {
    if has_fixture_token(req, token) {
        None
    } else {
        Some(error_response(host, 401, "Unauthorized"))
    }
}

pub fn parse_json_body(host: &str, req: &Request) -> Result<Value, Response> {
    if req.body.is_empty() {
        return Err(error_response(host, 400, "Bad Request"));
    }
    serde_json::from_slice::<Value>(&req.body).map_err(|_| error_response(host, 400, "Bad Request"))
}

pub fn canonical_hash(input: &Value) -> String {
    let canonical = serde_json::to_string(input).unwrap_or_default();
    let mut hasher = Sha256::new();
    hasher.update(canonical.as_bytes());
    hex_bytes(&hasher.finalize())
}

pub fn input_hash(req: &Request, canonical_body: Option<&Value>) -> String {
    let body = match canonical_body {
        Some(value) => serde_json::to_string(value).unwrap_or_default(),
        None => String::new(),
    };
    let mut hasher = Sha256::new();
    hasher.update(req.method.as_bytes());
    hasher.update(b" ");
    hasher.update(req.path.as_bytes());
    hasher.update(b" ");
    hasher.update(body.as_bytes());
    hex_bytes(&hasher.finalize())
}

pub fn with_idempotency<F>(
    state: &Arc<Mutex<MockState>>,
    host: &str,
    key: Option<&str>,
    req_hash: String,
    action: F,
) -> Response
where
    F: FnOnce(&mut MockState) -> Result<Response, Response>,
{
    let mut guard = state.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(key) = key {
        let full_key = format!("{host}:{key}");
        if let Some(entry) = guard.idempotency.get(&full_key) {
            if entry.input_hash == req_hash {
                return entry.response.clone();
            }
            return error_response(host, 409, "Conflict");
        }
    }
    match action(&mut guard) {
        Ok(response) => {
            if let Some(key) = key {
                guard.idempotency.insert(
                    format!("{host}:{key}"),
                    IdemEntry {
                        input_hash: req_hash,
                        response: response.clone(),
                    },
                );
            }
            response
        }
        Err(response) => response,
    }
}

pub fn idem_key(req: &Request) -> Option<String> {
    req.headers
        .get("x-idempotency-key")
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

pub fn sha_hex(input: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(input.as_bytes());
    hex_bytes(&hasher.finalize())
}

pub fn hex_bytes(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}
