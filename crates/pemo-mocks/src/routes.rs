use serde_json::{json, Map, Value};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::http::{Request, Response};
use crate::state::{
    AdminState, FailInjection, HostCounters, LatencyInjection, MockState, RateLimit, RateWindow,
};
use crate::util::{error_response, method_not_allowed, not_found, require_auth};

pub const MOCK_HOSTS: [&str; 7] = [
    "mock-gitlab",
    "mock-jira",
    "mock-confluence",
    "mock-llm",
    "mock-trivy",
    "mock-svace",
    "mock-rag",
];

fn known_host(host: &str) -> bool {
    MOCK_HOSTS.contains(&host)
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn admin_error(message: &str) -> Response {
    Response::json(
        400,
        json!({"error": {"code": "invalid_input", "message": message, "retryable": false, "retry_after_ms": 0}}),
    )
}

fn parse_admin_body(req: &Request, host: &str) -> Result<Map<String, Value>, Response> {
    if req.method != "POST" {
        return Err(method_not_allowed(host));
    }
    if req.body.is_empty() {
        return Err(admin_error("body must be a JSON object"));
    }
    let value: Value =
        serde_json::from_slice(&req.body).map_err(|_| admin_error("invalid JSON body"))?;
    value
        .as_object()
        .cloned()
        .ok_or_else(|| admin_error("body must be a JSON object"))
}

fn reject_unknown_keys(map: &Map<String, Value>, allowed: &[&str]) -> Result<(), Response> {
    for key in map.keys() {
        if !allowed.contains(&key.as_str()) {
            return Err(admin_error(&format!("unknown field {key}")));
        }
    }
    Ok(())
}

fn parse_u64_field(
    map: &Map<String, Value>,
    key: &str,
    min: u64,
    max: u64,
) -> Result<u64, Response> {
    let value = map
        .get(key)
        .and_then(Value::as_u64)
        .ok_or_else(|| admin_error(&format!("{key} must be an integer")))?;
    if value < min || value > max {
        return Err(admin_error(&format!("{key} must be {min}..={max}")));
    }
    Ok(value)
}

fn parse_fail(value: &Value) -> Result<Option<FailInjection>, Response> {
    if value.is_null() {
        return Ok(None);
    }
    let map = value
        .as_object()
        .ok_or_else(|| admin_error("fail must be an object or null"))?;
    reject_unknown_keys(map, &["host", "count", "status", "timeout_ms"])?;
    let host = map
        .get("host")
        .and_then(Value::as_str)
        .filter(|h| known_host(h))
        .ok_or_else(|| admin_error("fail.host must be a known mock host"))?
        .to_string();
    let count = parse_u64_field(map, "count", 1, 100)? as u32;
    let has_status = map.get("status").is_some_and(|v| !v.is_null());
    let has_timeout = map.get("timeout_ms").is_some_and(|v| !v.is_null());
    if has_status == has_timeout {
        return Err(admin_error(
            "fail requires exactly one of status or timeout_ms",
        ));
    }
    let (status, timeout_ms) = if has_status {
        let status = parse_u64_field(map, "status", 400, 599)? as u16;
        (Some(status), None)
    } else {
        let timeout = parse_u64_field(map, "timeout_ms", 1, 30_000)?;
        (None, Some(timeout))
    };
    Ok(Some(FailInjection {
        host,
        remaining: count,
        status,
        timeout_ms,
    }))
}

fn parse_latency(value: &Value) -> Result<Option<LatencyInjection>, Response> {
    if value.is_null() {
        return Ok(None);
    }
    let map = value
        .as_object()
        .ok_or_else(|| admin_error("latency must be an object or null"))?;
    reject_unknown_keys(map, &["host", "delay_ms", "count"])?;
    let host = map
        .get("host")
        .and_then(Value::as_str)
        .filter(|h| known_host(h))
        .ok_or_else(|| admin_error("latency.host must be a known mock host"))?
        .to_string();
    let delay_ms = parse_u64_field(map, "delay_ms", 1, 30_000)?;
    let count = parse_u64_field(map, "count", 1, 100)? as u32;
    Ok(Some(LatencyInjection {
        host,
        remaining: count,
        delay_ms,
    }))
}

fn handle_admin(host: &str, req: &Request, state: &Arc<Mutex<MockState>>, token: &str) -> Response {
    if let Some(response) = require_auth(host, req, token) {
        return response;
    }
    match req.path.as_str() {
        "/_admin/reset" => {
            if req.method != "POST" {
                return method_not_allowed(host);
            }
            let mut guard = state.lock().unwrap_or_else(|e| e.into_inner());
            guard.reset();
            Response::json(200, json!({"ok": true}))
        }
        "/_admin/injection" => {
            let body = match parse_admin_body(req, host) {
                Ok(body) => body,
                Err(response) => return response,
            };
            if let Err(response) = reject_unknown_keys(&body, &["fail", "latency", "clear"]) {
                return response;
            }
            let clear_all = body.get("clear").and_then(Value::as_bool).unwrap_or(false);
            if body.get("clear").is_some() && !body.get("clear").unwrap().is_boolean() {
                return admin_error("clear must be boolean");
            }
            let fail_update = match body.get("fail") {
                Some(value) => match parse_fail(value) {
                    Ok(value) => Some(value),
                    Err(response) => return response,
                },
                None => None,
            };
            let latency_update = match body.get("latency") {
                Some(value) => match parse_latency(value) {
                    Ok(value) => Some(value),
                    Err(response) => return response,
                },
                None => None,
            };
            let mut guard = state.lock().unwrap_or_else(|e| e.into_inner());
            if clear_all {
                guard.admin.fail.clear();
                guard.admin.latency.clear();
            }
            if let Some(update) = fail_update {
                match update {
                    None => guard.admin.fail.clear(),
                    Some(injection) => {
                        guard.admin.fail.retain(|f| f.host != injection.host);
                        guard.admin.fail.push(injection);
                    }
                }
            }
            if let Some(update) = latency_update {
                match update {
                    None => guard.admin.latency.clear(),
                    Some(injection) => {
                        guard.admin.latency.retain(|l| l.host != injection.host);
                        guard.admin.latency.push(injection);
                    }
                }
            }
            Response::json(200, json!({"ok": true}))
        }
        "/_admin/rate_limit" => {
            let body = match parse_admin_body(req, host) {
                Ok(body) => body,
                Err(response) => return response,
            };
            if let Err(response) =
                reject_unknown_keys(&body, &["host", "max_requests", "window_ms", "clear"])
            {
                return response;
            }
            let clear = body.get("clear").and_then(Value::as_bool).unwrap_or(false);
            if body.get("clear").is_some() && !body.get("clear").unwrap().is_boolean() {
                return admin_error("clear must be boolean");
            }
            let host_value = body.get("host").and_then(Value::as_str);
            if let Some(host_value) = host_value {
                if !known_host(host_value) {
                    return admin_error("host must be a known mock host");
                }
            }
            if clear {
                let mut guard = state.lock().unwrap_or_else(|e| e.into_inner());
                match host_value {
                    Some(host_value) => {
                        guard.admin.rate_limits.remove(host_value);
                        guard.admin.windows.remove(host_value);
                    }
                    None => {
                        guard.admin.rate_limits.clear();
                        guard.admin.windows.clear();
                    }
                }
                return Response::json(200, json!({"ok": true}));
            }
            let Some(host_value) = host_value else {
                return admin_error("host is required");
            };
            let max_requests = match parse_u64_field(&body, "max_requests", 1, 10_000) {
                Ok(value) => value as u32,
                Err(response) => return response,
            };
            let window_ms = match parse_u64_field(&body, "window_ms", 1, 3_600_000) {
                Ok(value) => value,
                Err(response) => return response,
            };
            let mut guard = state.lock().unwrap_or_else(|e| e.into_inner());
            guard.admin.rate_limits.insert(
                host_value.to_string(),
                RateLimit {
                    host: host_value.to_string(),
                    max_requests,
                    window_ms,
                },
            );
            guard.admin.windows.remove(host_value);
            Response::json(200, json!({"ok": true}))
        }
        "/_admin/counters" => {
            if req.method != "GET" {
                return method_not_allowed(host);
            }
            let guard = state.lock().unwrap_or_else(|e| e.into_inner());
            let mut counters: BTreeMap<String, Value> = BTreeMap::new();
            for name in MOCK_HOSTS {
                let value = guard
                    .admin
                    .counters
                    .get(name)
                    .cloned()
                    .unwrap_or_else(HostCounters::default);
                counters.insert(name.to_string(), value.to_json());
            }
            Response::json(200, json!({"counters": counters}))
        }
        _ => not_found(host),
    }
}

fn apply_middleware(host: &str, state: &Arc<Mutex<MockState>>) -> Result<u64, Response> {
    let now = now_ms();
    let mut guard = state.lock().unwrap_or_else(|e| e.into_inner());
    let admin: &mut AdminState = &mut guard.admin;

    if let Some(limit) = admin.rate_limits.get(host).cloned() {
        let window = admin
            .windows
            .entry(host.to_string())
            .or_insert_with(|| RateWindow {
                window_start_ms: now,
                count: 0,
            });
        if now.saturating_sub(window.window_start_ms) >= limit.window_ms {
            window.window_start_ms = now;
            window.count = 0;
        }
        if window.count >= limit.max_requests {
            let remaining = limit
                .window_ms
                .saturating_sub(now.saturating_sub(window.window_start_ms));
            let retry_after_s = remaining.div_ceil(1000).max(1);
            let counter = admin.counter_mut(host);
            counter.record(429);
            counter.rate_limited += 1;
            drop(guard);
            let mut response = error_response(host, 429, "Too Many Requests");
            response
                .headers
                .push(("Retry-After".into(), retry_after_s.to_string()));
            response
                .headers
                .push(("X-RateLimit-Limit".into(), limit.max_requests.to_string()));
            response
                .headers
                .push(("X-RateLimit-Remaining".into(), "0".to_string()));
            return Err(response);
        }
        window.count += 1;
    }

    if let Some(position) = admin
        .fail
        .iter()
        .position(|item| item.host == host && item.remaining > 0)
    {
        let injection = admin.fail[position].clone();
        if injection.remaining <= 1 {
            admin.fail.remove(position);
        } else {
            admin.fail[position].remaining -= 1;
        }
        let status = injection.status.unwrap_or(504);
        let counter = admin.counter_mut(host);
        counter.record(status);
        counter.injected_failures += 1;
        drop(guard);
        if let Some(timeout_ms) = injection.timeout_ms {
            std::thread::sleep(Duration::from_millis(timeout_ms));
            return Err(error_response(host, 504, "Gateway Timeout"));
        }
        let reason = match status {
            400 => "Bad Request",
            401 => "Unauthorized",
            403 => "Forbidden",
            404 => "Not Found",
            429 => "Too Many Requests",
            500 => "Internal Server Error",
            502 => "Bad Gateway",
            503 => "Service Unavailable",
            504 => "Gateway Timeout",
            _ => "Injected failure",
        };
        return Err(error_response(host, status, reason));
    }

    let mut sleep_ms = 0u64;
    if let Some(position) = admin
        .latency
        .iter()
        .position(|item| item.host == host && item.remaining > 0)
    {
        let injection = admin.latency[position].clone();
        if injection.remaining <= 1 {
            admin.latency.remove(position);
        } else {
            admin.latency[position].remaining -= 1;
        }
        sleep_ms = injection.delay_ms;
    }
    drop(guard);
    if sleep_ms > 0 {
        std::thread::sleep(Duration::from_millis(sleep_ms));
    }
    Ok(sleep_ms)
}

pub fn handle_request(req: &Request, state: &Arc<Mutex<MockState>>, token: &str) -> Response {
    if !known_host(&req.host) {
        return Response::json(404, json!({"message": "404 Not Found"}));
    }
    let host = req.host.as_str();
    if req.path.starts_with("/_admin/") {
        return handle_admin(host, req, state, token);
    }
    if req.path == "/healthz" {
        if req.method != "GET" {
            return method_not_allowed(host);
        }
        return Response::json(200, json!({"ok": true}));
    }
    if let Err(response) = apply_middleware(host, state) {
        return response;
    }
    let response = match host {
        "mock-gitlab" => crate::gitlab::handle(req, token, state),
        "mock-jira" => crate::jira::handle(req, token, state),
        "mock-confluence" => crate::confluence::handle(req, token, state),
        "mock-llm" => crate::llm::handle(req, token, state),
        "mock-trivy" => crate::findings::handle_trivy(req, token, state),
        "mock-svace" => crate::findings::handle_svace(req, token, state),
        "mock-rag" => crate::rag::handle(req, token, state),
        _ => not_found(host),
    };
    {
        let mut guard = state.lock().unwrap_or_else(|e| e.into_inner());
        guard.admin.counter_mut(host).record(response.status);
    }
    response
}
