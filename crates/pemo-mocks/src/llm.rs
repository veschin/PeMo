use serde_json::{json, Value};
use std::sync::{Arc, Mutex};

use crate::fixtures;
use crate::http::{Request, Response};
use crate::state::MockState;
use crate::util::{error_response, method_not_allowed, not_found, parse_json_body, require_auth};

pub const HOST: &str = "mock-llm";

const CREATED: u64 = 1798062909;

impl Default for LigaState {
    fn default() -> Self {
        Self::new()
    }
}

pub struct LigaState {
    pub completions: u64,
    pub prompt_tokens: u64,
    pub completion_tokens: u64,
    pub cost_usd: f64,
}

impl LigaState {
    pub fn new() -> Self {
        Self {
            completions: 0,
            prompt_tokens: 0,
            completion_tokens: 0,
            cost_usd: 0.0,
        }
    }
}

pub fn handle(req: &Request, token: &str, state: &Arc<Mutex<MockState>>) -> Response {
    if req.path == "/v1/models" || req.path == "/models" {
        if req.method != "GET" {
            return method_not_allowed(HOST);
        }
        if let Some(r) = require_auth(HOST, req, token) {
            return r;
        }
        let value: Value = serde_json::from_str(fixtures::LIGA_MODELS).unwrap_or(json!({}));
        return Response::json(200, value);
    }
    if req.path == "/v1/embeddings" || req.path == "/embeddings" {
        if req.method != "POST" {
            return method_not_allowed(HOST);
        }
        if let Some(r) = require_auth(HOST, req, token) {
            return r;
        }
        let body = match parse_json_body(HOST, req) {
            Ok(v) => v,
            Err(r) => return r,
        };
        let Some(model) = body
            .get("model")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
        else {
            return error_response(HOST, 400, "model is required");
        };
        let Some(input) = body.get("input") else {
            return error_response(HOST, 400, "input is required");
        };
        let inputs: Vec<String> = match input {
            Value::String(s) => vec![s.clone()],
            Value::Array(items) => {
                let mut out = Vec::new();
                for item in items {
                    let Some(s) = item.as_str() else {
                        return error_response(HOST, 400, "input must be strings");
                    };
                    out.push(s.to_string());
                }
                out
            }
            _ => return error_response(HOST, 400, "input must be a string or array"),
        };
        if inputs.is_empty() {
            return error_response(HOST, 400, "input is empty");
        }
        let token_count: u64 = inputs
            .iter()
            .map(|s| s.split_whitespace().count().max(1) as u64)
            .sum();
        let data: Vec<Value> = inputs
            .iter()
            .enumerate()
            .map(|(i, _)| {
                json!({
                    "object": "embedding", "index": i, "embedding": [0.1, 0.2, 0.3]
                })
            })
            .collect();
        return Response::json(
            200,
            json!({
                "object": "list", "model": model, "data": data,
                "usage": {"prompt_tokens": token_count, "total_tokens": token_count}
            }),
        );
    }
    if req.path == "/v1/chat/completions" || req.path == "/chat/completions" {
        if req.method != "POST" {
            return method_not_allowed(HOST);
        }
        if let Some(r) = require_auth(HOST, req, token) {
            return r;
        }
        return chat_completions(req, state);
    }
    not_found(HOST)
}

fn last_message_role(messages: &[Value]) -> String {
    messages
        .last()
        .and_then(|m| m.get("role"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string()
}

fn messages_text(messages: &[Value]) -> (String, bool) {
    let mut text = String::new();
    let mut has_image = false;
    for message in messages {
        match message.get("content") {
            Some(Value::String(s)) => {
                text.push_str(s);
                text.push('\n');
            }
            Some(Value::Array(parts)) => {
                for part in parts {
                    if let Some(s) = part.as_str() {
                        text.push_str(s);
                        text.push('\n');
                    } else if let Some(s) = part.get("text").and_then(Value::as_str) {
                        text.push_str(s);
                        text.push('\n');
                    }
                    if part.get("type").and_then(Value::as_str) == Some("image_url")
                        || part.get("image_url").is_some()
                    {
                        has_image = true;
                    }
                }
            }
            _ => {}
        }
    }
    (text, has_image)
}

fn fixture_content(text: &str) -> Option<(&'static str, &'static str)> {
    if text.contains("PEMO_LLM_DOCS_FIXTURE") {
        Some((
            fixtures::DOCS_FIXTURE_CONTENT,
            "Fixture reasoning for llm-docs.",
        ))
    } else if text.contains("PEMO_UNIT_TESTS_FIXTURE") {
        Some((
            fixtures::UNIT_TESTS_FIXTURE_CONTENT,
            "Fixture reasoning for unit tests.",
        ))
    } else if text.contains("PEMO_BACKLOG_FIXTURE") {
        Some((
            fixtures::BACKLOG_FIXTURE_CONTENT,
            "Fixture reasoning for backlog.",
        ))
    } else {
        None
    }
}

fn first_tool_name(body: &Value) -> String {
    body.get("tools")
        .and_then(Value::as_array)
        .and_then(|tools| tools.first())
        .and_then(|tool| tool.pointer("/function/name").or_else(|| tool.get("name")))
        .and_then(Value::as_str)
        .unwrap_or("fixture_tool")
        .to_string()
}

fn chat_completions(req: &Request, state: &Arc<Mutex<MockState>>) -> Response {
    let body = match parse_json_body(HOST, req) {
        Ok(v) => v,
        Err(r) => return r,
    };
    if let Some(kwargs) = body.get("chat_template_kwargs") {
        if !kwargs.is_object() {
            return error_response(HOST, 400, "chat_template_kwargs must be an object");
        }
        if let Some(effort) = kwargs.get("reasoning_effort") {
            let value = effort.as_str().unwrap_or("");
            if !matches!(value, "low" | "high" | "xhigh" | "off") {
                return Response::json(
                    400,
                    json!({"error": {
                        "message": "reasoning_effort must be one of low, high, xhigh, off",
                        "type": "invalid_request_error",
                        "code": "invalid_reasoning_effort"
                    }}),
                );
            }
        }
    }
    let Some(model) = body
        .get("model")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
    else {
        return error_response(HOST, 400, "model is required");
    };
    let Some(messages) = body
        .get("messages")
        .and_then(Value::as_array)
        .filter(|m| !m.is_empty())
    else {
        return error_response(HOST, 400, "messages are required");
    };
    let (text, has_image) = messages_text(messages);
    let tools = body
        .get("tools")
        .and_then(Value::as_array)
        .filter(|t| !t.is_empty());
    let last_role = last_message_role(messages);
    let response_format = body.get("response_format").is_some();
    let (content, reasoning, tool_calls, finish_reason): (String, String, Option<Value>, &str) =
        if let Some((content, reasoning)) = fixture_content(&text) {
            (content.to_string(), reasoning.to_string(), None, "stop")
        } else if tools.is_some() {
            if last_role == "tool" {
                (
                    "tool result received".into(),
                    "Fixture reasoning for tool result.".into(),
                    None,
                    "stop",
                )
            } else {
                let name = first_tool_name(&body);
                let calls = json!([{"id": "call_fixture_1", "type": "function",
                    "function": {"name": name, "arguments": "{}"}}]);
                (
                    String::new(),
                    "Fixture reasoning for tool call.".into(),
                    Some(calls),
                    "tool_calls",
                )
            }
        } else if has_image {
            (
                "Image received.".into(),
                "Fixture reasoning for image input.".into(),
                None,
                "stop",
            )
        } else if response_format {
            (
                r#"{"result":"fixture"}"#.into(),
                "Fixture reasoning.".into(),
                None,
                "stop",
            )
        } else {
            (
                "fixture response".into(),
                "Fixture reasoning.".into(),
                None,
                "stop",
            )
        };
    let prompt_tokens: u64 = text.split_whitespace().count().max(1) as u64;
    let completion_tokens: u64 = content.split_whitespace().count().max(1) as u64;
    let completion_id = {
        let mut guard = state.lock().unwrap_or_else(|e| e.into_inner());
        guard.llm.completions += 1;
        guard.llm.prompt_tokens += prompt_tokens;
        guard.llm.completion_tokens += completion_tokens;
        guard.llm.cost_usd += 0.0;
        format!("chatcmpl-{}", guard.llm.completions)
    };
    let usage = json!({
        "prompt_tokens": prompt_tokens,
        "completion_tokens": completion_tokens,
        "total_tokens": prompt_tokens + completion_tokens
    });
    let use_model = model;
    if body.get("stream").and_then(Value::as_bool).unwrap_or(false) {
        return stream_response(
            &completion_id,
            use_model,
            &content,
            &reasoning,
            tool_calls,
            finish_reason,
            usage,
        );
    }
    let mut message =
        json!({"role": "assistant", "content": content, "reasoning_content": reasoning});
    if let Some(calls) = tool_calls {
        message["tool_calls"] = calls;
    }
    Response::json(
        200,
        json!({
            "id": completion_id,
            "object": "chat.completion",
            "created": CREATED,
            "model": use_model,
            "choices": [{"index": 0, "message": message, "finish_reason": finish_reason}],
            "usage": usage
        }),
    )
}

fn stream_response(
    id: &str,
    model: &str,
    content: &str,
    reasoning: &str,
    tool_calls: Option<Value>,
    finish_reason: &str,
    usage: Value,
) -> Response {
    let mut chunks = Vec::new();
    let mut first_delta = json!({"role": "assistant", "reasoning_content": reasoning});
    if let Some(calls) = tool_calls.clone() {
        first_delta["tool_calls"] = calls;
    }
    chunks.push(json!({
        "id": id, "object": "chat.completion.chunk", "created": CREATED, "model": model,
        "choices": [{"index": 0, "delta": first_delta, "finish_reason": null}]
    }));
    if !content.is_empty() {
        chunks.push(json!({
            "id": id, "object": "chat.completion.chunk", "created": CREATED, "model": model,
            "choices": [{"index": 0, "delta": {"content": content}, "finish_reason": null}]
        }));
    }
    chunks.push(json!({
        "id": id, "object": "chat.completion.chunk", "created": CREATED, "model": model,
        "choices": [{"index": 0, "delta": {}, "finish_reason": finish_reason}],
        "usage": usage
    }));
    let mut out = String::new();
    for chunk in chunks {
        out.push_str("data: ");
        out.push_str(&serde_json::to_string(&chunk).unwrap_or_default());
        out.push_str("\n\n");
    }
    out.push_str("data: [DONE]\n\n");
    Response::text(200, "text/event-stream", out)
}
