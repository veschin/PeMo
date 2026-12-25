use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::ops::Add;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};

use crate::error::RunnerError;
use crate::handles::{BudgetHandle, LlmProxyHandle, Usage};
use crate::recipe::validate_value;
use crate::sandbox::Sandbox;

pub struct PiOutcome {
    pub output: Value,
    pub usage: Usage,
    pub tool_calls: Vec<Value>,
    pub reasoning: Vec<String>,
}

fn kill_child(child: &mut Child) {
    let _ = child.kill();
    let _ = child.wait();
}

fn send_line(stdin: &mut ChildStdin, value: &Value) -> Result<(), RunnerError> {
    let text = serde_json::to_string(value)
        .map_err(|e| RunnerError::pi_protocol_error(format!("cannot encode pi message: {e}")))?;
    writeln!(stdin, "{text}")
        .map_err(|e| RunnerError::pi_crashed(format!("pi stdin closed: {e}")))?;
    stdin
        .flush()
        .map_err(|e| RunnerError::pi_crashed(format!("pi stdin flush failed: {e}")))
}

fn read_line(
    rx: &Receiver<Option<String>>,
    child: &mut Child,
    deadline: Instant,
) -> Result<String, RunnerError> {
    let now = Instant::now();
    let Some(remaining) = deadline.checked_duration_since(now) else {
        kill_child(child);
        return Err(RunnerError::pi_timeout("pi request timed out"));
    };
    match rx.recv_timeout(remaining) {
        Ok(Some(line)) => Ok(line),
        Ok(None) => {
            let status = child.try_wait().ok().flatten();
            Err(RunnerError::pi_crashed(format!(
                "pi exited before completing{}",
                status.map(|s| format!(" (status {s})")).unwrap_or_default()
            )))
        }
        Err(RecvTimeoutError::Timeout) => {
            kill_child(child);
            Err(RunnerError::pi_timeout("pi request timed out"))
        }
        Err(RecvTimeoutError::Disconnected) => Err(RunnerError::pi_crashed("pi stdout closed")),
    }
}

fn request_id_increasing(last: &Option<String>, current: &str) -> bool {
    if current.is_empty() {
        return false;
    }
    let Some(previous) = last else {
        return true;
    };
    fn split(id: &str) -> (&str, u64) {
        let digits_start = id
            .char_indices()
            .rev()
            .take_while(|(_, c)| c.is_ascii_digit())
            .last()
            .map(|(idx, _)| idx)
            .unwrap_or(id.len());
        if digits_start == id.len() {
            (id, 0)
        } else {
            (&id[..digits_start], id[digits_start..].parse().unwrap_or(0))
        }
    }
    let (prev_prefix, prev_num) = split(previous);
    let (cur_prefix, cur_num) = split(current);
    if prev_prefix == cur_prefix && (prev_num != 0 || cur_num != 0) {
        cur_num > prev_num
    } else {
        current > previous.as_str()
    }
}

#[allow(clippy::too_many_arguments)]
pub fn run_pi(
    binary: &str,
    model: &str,
    budget: &BudgetHandle,
    prompt: &str,
    tools: &[String],
    response_schema: &Value,
    timeout: Duration,
    llm: &LlmProxyHandle,
    workspace: &Sandbox,
) -> Result<PiOutcome, RunnerError> {
    let mut child = Command::new(binary)
        .current_dir(&workspace.root)
        .env_clear()
        .env(
            "PATH",
            "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin",
        )
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| {
            RunnerError::pi_unavailable(format!("cannot start pi binary {binary}: {e}"))
        })?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| RunnerError::pi_crashed("pi stdout unavailable"))?;
    let (sender, receiver) = mpsc::channel::<Option<String>>();
    thread::spawn(move || {
        let reader = BufReader::new(stdout);
        for line in reader.lines() {
            match line {
                Ok(text) => {
                    if sender.send(Some(text)).is_err() {
                        break;
                    }
                }
                Err(_) => break,
            }
        }
        let _ = sender.send(None);
    });
    let mut stdin = child
        .stdin
        .take()
        .ok_or_else(|| RunnerError::pi_crashed("pi stdin unavailable"))?;
    let deadline = Instant::now() + timeout;
    let result = (|| -> Result<PiOutcome, RunnerError> {
        send_line(
            &mut stdin,
            &json!({
                "type": "hello",
                "protocol": "pemo-pi-v1",
                "model": model,
                "budget": budget.remaining(),
            }),
        )?;
        let hello_line = read_line(&receiver, &mut child, deadline)?;
        let hello: Value = serde_json::from_str(&hello_line)
            .map_err(|e| RunnerError::pi_protocol_error(format!("invalid pi hello JSON: {e}")))?;
        if hello.get("type").and_then(Value::as_str) != Some("hello_ok")
            || hello.get("protocol").and_then(Value::as_str) != Some("pemo-pi-v1")
        {
            return Err(RunnerError::pi_protocol_error(
                "pi hello was not hello_ok with protocol pemo-pi-v1",
            ));
        }
        send_line(
            &mut stdin,
            &json!({
                "id": "prompt",
                "type": "prompt",
                "messages": [{"role": "user", "content": prompt}],
                "tools": tools.iter().map(|name| json!({"name": name})).collect::<Vec<_>>(),
                "response_schema": response_schema,
            }),
        )?;
        let mut usage = Usage::default();
        let mut tool_calls = Vec::new();
        let mut reasoning = Vec::new();
        let mut last_llm_id: Option<String> = None;
        loop {
            let line = read_line(&receiver, &mut child, deadline)?;
            let message: Value = serde_json::from_str(&line).map_err(|e| {
                RunnerError::pi_protocol_error(format!("invalid pi message JSON: {e}"))
            })?;
            let Some(obj) = message.as_object() else {
                return Err(RunnerError::pi_protocol_error(
                    "pi message must be an object",
                ));
            };
            let kind = obj
                .get("type")
                .and_then(Value::as_str)
                .ok_or_else(|| RunnerError::pi_protocol_error("pi message lacks type"))?;
            match kind {
                "reasoning" => {
                    if let Some(id) = obj.get("id").and_then(Value::as_str) {
                        if id != "prompt" {
                            return Err(RunnerError::pi_protocol_error(
                                "reasoning id does not match the prompt id",
                            ));
                        }
                    }
                    if let Some(content) = obj.get("content").and_then(Value::as_str) {
                        reasoning.push(content.to_string());
                    }
                }
                "llm_request" => {
                    let id = obj
                        .get("id")
                        .and_then(Value::as_str)
                        .ok_or_else(|| RunnerError::pi_protocol_error("llm_request lacks id"))?
                        .to_string();
                    if !request_id_increasing(&last_llm_id, &id) {
                        return Err(RunnerError::pi_protocol_error(
                            "llm_request ids must be strictly increasing",
                        ));
                    }
                    last_llm_id = Some(id.clone());
                    let request =
                        obj.get("request")
                            .and_then(Value::as_object)
                            .ok_or_else(|| {
                                RunnerError::pi_protocol_error("llm_request lacks request")
                            })?;
                    let request_model = request
                        .get("model")
                        .and_then(Value::as_str)
                        .unwrap_or(model);
                    if request_model != model {
                        let err = RunnerError::policy_violation(format!(
                            "pi requested model {request_model} outside the recipe model {model}"
                        ));
                        let _ = send_line(
                            &mut stdin,
                            &json!({"id": id, "type": "llm_error", "error": {
                                "code": err.code, "message": err.message, "retryable": false, "retry_after_ms": 0
                            }}),
                        );
                        return Err(err);
                    }
                    let Some(messages) = request.get("messages").and_then(Value::as_array) else {
                        let err = RunnerError::pi_protocol_error("llm_request lacks messages");
                        let _ = send_line(
                            &mut stdin,
                            &json!({"id": id, "type": "llm_error", "error": {
                                "code": err.code, "message": err.message, "retryable": false, "retry_after_ms": 0
                            }}),
                        );
                        return Err(err);
                    };
                    if let Some(requested_tools) = request.get("tools").and_then(Value::as_array) {
                        for tool in requested_tools {
                            let name = tool
                                .get("name")
                                .and_then(Value::as_str)
                                .or_else(|| tool.as_str())
                                .unwrap_or("");
                            if !tools.iter().any(|allowed| allowed == name) {
                                let err = RunnerError::policy_violation(format!(
                                    "pi requested tool {name} outside the recipe toolset"
                                ));
                                let _ = send_line(
                                    &mut stdin,
                                    &json!({"id": id, "type": "llm_error", "error": {
                                        "code": err.code, "message": err.message, "retryable": false, "retry_after_ms": 0
                                    }}),
                                );
                                return Err(err);
                            }
                        }
                    }
                    if let Err(err) = budget.charge(Usage {
                        turns: 1,
                        tokens: 0,
                        cost_usd: 0.0,
                    }) {
                        let _ = send_line(
                            &mut stdin,
                            &json!({"id": id, "type": "llm_error", "error": {
                                "code": err.code, "message": err.message, "retryable": err.retryable, "retry_after_ms": err.retry_after_ms
                            }}),
                        );
                        return Err(err);
                    }
                    match llm.chat(model, messages, None, None) {
                        Ok(reply) => {
                            let extra = Usage {
                                turns: 0,
                                tokens: reply.usage.tokens,
                                cost_usd: reply.usage.cost_usd,
                            };
                            if let Err(err) = budget.charge(extra) {
                                let _ = send_line(
                                    &mut stdin,
                                    &json!({"id": id, "type": "llm_error", "error": {
                                        "code": err.code, "message": err.message, "retryable": err.retryable, "retry_after_ms": err.retry_after_ms
                                    }}),
                                );
                                return Err(err);
                            }
                            usage = usage.add(Usage { turns: 1, ..extra });
                            send_line(
                                &mut stdin,
                                &json!({
                                    "id": id,
                                    "type": "llm_response",
                                    "response": reply.data,
                                    "usage": {"prompt_tokens": 0, "completion_tokens": 0, "total_tokens": reply.usage.tokens, "cost_usd": reply.usage.cost_usd},
                                }),
                            )?;
                        }
                        Err(err) => {
                            let _ = send_line(
                                &mut stdin,
                                &json!({"id": id, "type": "llm_error", "error": {
                                    "code": err.code, "message": err.message, "retryable": err.retryable, "retry_after_ms": err.retry_after_ms
                                }}),
                            );
                            return Err(err);
                        }
                    }
                }
                "tool_call" => {
                    let id = obj
                        .get("id")
                        .and_then(Value::as_str)
                        .ok_or_else(|| RunnerError::pi_protocol_error("tool_call lacks id"))?
                        .to_string();
                    let tool = obj
                        .get("tool")
                        .and_then(Value::as_str)
                        .ok_or_else(|| RunnerError::pi_protocol_error("tool_call lacks tool"))?;
                    if !tools.iter().any(|allowed| allowed == tool) {
                        return Err(RunnerError::policy_violation(format!(
                            "pi tool {tool} is not in the recipe toolset"
                        )));
                    }
                    let arguments = obj.get("arguments").cloned().unwrap_or(json!({}));
                    let result = match tool {
                        "read_file" => {
                            let path =
                                arguments
                                    .get("path")
                                    .and_then(Value::as_str)
                                    .ok_or_else(|| {
                                        RunnerError::pi_protocol_error("read_file path required")
                                    })?;
                            let content = workspace.read_file(path)?;
                            json!({"content": content})
                        }
                        "write_file" => {
                            let path =
                                arguments
                                    .get("path")
                                    .and_then(Value::as_str)
                                    .ok_or_else(|| {
                                        RunnerError::pi_protocol_error("write_file path required")
                                    })?;
                            let content = arguments
                                .get("content")
                                .and_then(Value::as_str)
                                .ok_or_else(|| {
                                    RunnerError::pi_protocol_error("write_file content required")
                                })?;
                            workspace.write_file(path, content)?;
                            json!({"ok": true})
                        }
                        other => {
                            return Err(RunnerError::policy_violation(format!(
                                "pi tool {other} is not a supported typed tool"
                            )))
                        }
                    };
                    tool_calls.push(json!({"id": id, "tool": tool, "arguments": arguments}));
                    send_line(
                        &mut stdin,
                        &json!({"type": "tool_result", "id": id, "tool": tool, "result": result}),
                    )?;
                }
                "done" => {
                    let id = obj
                        .get("id")
                        .and_then(Value::as_str)
                        .ok_or_else(|| RunnerError::pi_protocol_error("done lacks id"))?;
                    if id != "prompt" {
                        return Err(RunnerError::pi_protocol_error(
                            "done id does not match the prompt id",
                        ));
                    }
                    if obj.get("schema_valid").and_then(Value::as_bool) != Some(true) {
                        return Err(RunnerError::pi_protocol_error(
                            "pi done reported schema_valid=false",
                        ));
                    }
                    let content = obj
                        .get("content")
                        .ok_or_else(|| RunnerError::pi_protocol_error("done lacks content"))?;
                    let parsed = match content {
                        Value::String(text) => {
                            serde_json::from_str::<Value>(text).map_err(|e| {
                                RunnerError::pi_protocol_error(format!(
                                    "pi done content is not valid JSON: {e}"
                                ))
                            })?
                        }
                        other => other.clone(),
                    };
                    validate_value(response_schema, &parsed, "$").map_err(|message| {
                        RunnerError::pi_protocol_error(format!(
                            "pi done content does not match response_schema: {message}"
                        ))
                    })?;
                    let _ = send_line(&mut stdin, &json!({"type": "shutdown"}));
                    return Ok(PiOutcome {
                        output: parsed,
                        usage,
                        tool_calls,
                        reasoning,
                    });
                }
                other => {
                    return Err(RunnerError::pi_protocol_error(format!(
                        "unexpected pi message type {other}"
                    )))
                }
            }
        }
    })();
    match result {
        Ok(outcome) => {
            let wait_deadline = Instant::now() + Duration::from_secs(2);
            loop {
                match child.try_wait() {
                    Ok(Some(_)) => break,
                    Ok(None) if Instant::now() < wait_deadline => {
                        thread::sleep(Duration::from_millis(10))
                    }
                    _ => {
                        kill_child(&mut child);
                        break;
                    }
                }
            }
            Ok(outcome)
        }
        Err(err) => {
            kill_child(&mut child);
            Err(err)
        }
    }
}
