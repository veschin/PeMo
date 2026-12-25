use base64::Engine as _;
use pemo_connector_sdk::telemetry::{Telemetry, TraceContext};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::cell::Cell;
use std::collections::BTreeMap;
use std::ops::Add;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::client::{call_connector, read_facts, ConnectorReply, OrchestratorClient};
use crate::error::RunnerError;
use crate::recipe::{matches_any, sha256_hex, Recipe};
use crate::sandbox::{CommandResult, Sandbox};

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Usage {
    pub turns: u64,
    pub tokens: u64,
    pub cost_usd: f64,
}

impl std::ops::Add for Usage {
    type Output = Usage;

    fn add(self, other: Usage) -> Usage {
        Usage {
            turns: self.turns + other.turns,
            tokens: self.tokens + other.tokens,
            cost_usd: self.cost_usd + other.cost_usd,
        }
    }
}

impl Usage {
    pub fn to_json(self) -> Value {
        json!({"turns": self.turns, "tokens": self.tokens, "cost_usd": self.cost_usd})
    }

    pub fn from_json(value: &Value) -> Usage {
        Usage {
            turns: value.get("turns").and_then(Value::as_u64).unwrap_or(0),
            tokens: value.get("tokens").and_then(Value::as_u64).unwrap_or(0),
            cost_usd: value.get("cost_usd").and_then(Value::as_f64).unwrap_or(0.0),
        }
    }
}

#[derive(Clone, Debug)]
pub struct EffectiveBudget {
    pub max_turns: u64,
    pub max_tokens: u64,
    pub max_cost_usd: f64,
    pub deadline: Duration,
}

pub const MAX_ARTIFACT_BYTES: usize = 1_048_576;

pub struct BudgetHandle {
    pub effective: EffectiveBudget,
    pub started: Instant,
    usage: Cell<Usage>,
}

impl BudgetHandle {
    pub fn new(effective: EffectiveBudget, initial: Usage, started: Instant) -> Self {
        Self {
            effective,
            started,
            usage: Cell::new(initial),
        }
    }

    pub fn remaining_deadline(&self) -> Duration {
        self.effective
            .deadline
            .saturating_sub(self.started.elapsed())
    }

    pub fn usage(&self) -> Usage {
        self.usage.get()
    }

    pub fn check_deadline(&self) -> Result<(), RunnerError> {
        if self.started.elapsed() >= self.effective.deadline {
            return Err(RunnerError::new(
                "deadline_exceeded",
                "recipe budget deadline exceeded",
                false,
                0,
            ));
        }
        Ok(())
    }

    pub fn charge(&self, delta: Usage) -> Result<Usage, RunnerError> {
        let total = self.usage.get().add(delta);
        if total.turns > self.effective.max_turns {
            return Err(RunnerError::budget_exceeded(format!(
                "max_turns {} exceeded (would be {})",
                self.effective.max_turns, total.turns
            )));
        }
        if total.tokens > self.effective.max_tokens {
            return Err(RunnerError::budget_exceeded(format!(
                "max_tokens {} exceeded (would be {})",
                self.effective.max_tokens, total.tokens
            )));
        }
        if total.cost_usd > self.effective.max_cost_usd + 1e-9 {
            return Err(RunnerError::budget_exceeded(format!(
                "max_cost_usd {} exceeded (would be {:.6})",
                self.effective.max_cost_usd, total.cost_usd
            )));
        }
        self.check_deadline()?;
        self.usage.set(total);
        Ok(total)
    }

    pub fn remaining(&self) -> Value {
        let used = self.usage.get();
        json!({
            "max_turns": self.effective.max_turns,
            "max_tokens": self.effective.max_tokens,
            "max_cost_usd": self.effective.max_cost_usd,
            "deadline_sec": self.effective.deadline.as_secs(),
            "turns": used.turns,
            "tokens": used.tokens,
            "cost_usd": used.cost_usd,
            "remaining_turns": self.effective.max_turns.saturating_sub(used.turns),
            "remaining_tokens": self.effective.max_tokens.saturating_sub(used.tokens),
            "remaining_cost_usd": (self.effective.max_cost_usd - used.cost_usd).max(0.0),
        })
    }
}

#[derive(Clone, Debug)]
pub struct JobContext {
    pub id: String,
    pub recipe: String,
    pub target: Value,
    pub input_version: String,
    pub status: String,
    pub attempt: i64,
    pub trace_id: String,
    pub budget: Value,
    pub usage: Usage,
    pub deadline_at: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct ArtifactRef {
    pub artifact_id: String,
    pub sha256: String,
    pub size_bytes: u64,
}

impl ArtifactRef {
    pub fn to_json(&self) -> Value {
        json!({
            "artifact_id": self.artifact_id,
            "sha256": self.sha256,
            "size_bytes": self.size_bytes,
        })
    }
}

#[derive(Clone)]
pub struct ArtifactHandle {
    pub client: OrchestratorClient,
    pub job_id: String,
}

impl ArtifactHandle {
    pub fn save(
        &self,
        name: &str,
        step_name: &str,
        content_type: &str,
        bytes: &[u8],
    ) -> Result<ArtifactRef, RunnerError> {
        if bytes.len() > MAX_ARTIFACT_BYTES {
            return Err(RunnerError::artifact_too_large(format!(
                "artifact {name} is {} bytes (limit {MAX_ARTIFACT_BYTES})",
                bytes.len()
            )));
        }
        let sha256 = sha256_hex(bytes);
        let content_base64 = base64::engine::general_purpose::STANDARD.encode(bytes);
        let body = json!({
            "name": name,
            "step_name": step_name,
            "content_type": content_type,
            "content_base64": content_base64,
            "size_bytes": bytes.len(),
            "sha256": sha256,
        });
        let response = self.client.save_artifact(&self.job_id, &body)?;
        Ok(ArtifactRef {
            artifact_id: response
                .get("artifact_id")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
            sha256: response
                .get("sha256")
                .and_then(Value::as_str)
                .unwrap_or(&sha256)
                .to_string(),
            size_bytes: response
                .get("size_bytes")
                .and_then(Value::as_u64)
                .unwrap_or(bytes.len() as u64),
        })
    }

    pub fn read(&self, artifact_id: &str) -> Result<Vec<u8>, RunnerError> {
        let response = match self.client.get_artifact(&self.job_id, artifact_id) {
            Ok(value) => value,
            Err(err) if err.code == "not_found" => {
                return Err(RunnerError::artifact_mismatch(
                    "referenced artifact does not exist or expired",
                ))
            }
            Err(err) => return Err(err),
        };
        let content = response
            .get("content_base64")
            .and_then(Value::as_str)
            .ok_or_else(|| RunnerError::artifact_mismatch("artifact has no content"))?;
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(content)
            .map_err(|_| RunnerError::artifact_mismatch("artifact content is not valid base64"))?;
        let expected_hash = response.get("sha256").and_then(Value::as_str).unwrap_or("");
        if sha256_hex(&bytes) != expected_hash {
            return Err(RunnerError::artifact_mismatch("artifact sha256 mismatch"));
        }
        let expected_size = response
            .get("size_bytes")
            .and_then(Value::as_u64)
            .unwrap_or(bytes.len() as u64);
        if bytes.len() as u64 != expected_size {
            return Err(RunnerError::artifact_mismatch("artifact size mismatch"));
        }
        Ok(bytes)
    }

    pub fn verify_ref(&self, reference: &ArtifactRef) -> Result<(), RunnerError> {
        let bytes = self.read(&reference.artifact_id)?;
        if sha256_hex(&bytes) != reference.sha256 || bytes.len() as u64 != reference.size_bytes {
            return Err(RunnerError::artifact_mismatch(
                "artifact reference hash or size mismatch",
            ));
        }
        Ok(())
    }
}

#[derive(Clone)]
pub struct ConnectorSet {
    pub urls: BTreeMap<String, String>,
    pub token: String,
    pub target: Value,
    pub traceparent: String,
    pub timeout: Duration,
    pub telemetry: Arc<Telemetry>,
}

impl ConnectorSet {
    pub fn url_for(&self, connector: &str) -> Result<String, RunnerError> {
        self.urls.get(connector).cloned().ok_or_else(|| {
            RunnerError::policy_violation(format!(
                "connector {connector} is not configured for this runner"
            ))
        })
    }

    pub fn read(&self, operation: &str, input: &Value) -> Result<Value, RunnerError> {
        let (connector, op) = operation.split_once('.').ok_or_else(|| {
            RunnerError::invalid_recipe(format!("operation {operation} must be <connector>.<op>"))
        })?;
        let url = self.url_for(connector)?;
        let result = call_connector(
            &url,
            op,
            &self.target,
            input,
            &self.token,
            None,
            &self.traceparent,
            self.timeout,
        );
        self.telemetry.incr(&format!(
            "runner_connector_calls_total{{connector=\"{}\",operation=\"{}\",outcome=\"{}\"}}",
            connector,
            op,
            if result.is_ok() { "success" } else { "error" }
        ));
        Ok(result?.data)
    }

    pub fn mutate(
        &self,
        operation: &str,
        input: &Value,
        idempotency_key: &str,
    ) -> Result<ConnectorReply, RunnerError> {
        let (connector, op) = operation.split_once('.').ok_or_else(|| {
            RunnerError::invalid_recipe(format!("operation {operation} must be <connector>.<op>"))
        })?;
        let url = self.url_for(connector)?;
        let result = call_connector(
            &url,
            op,
            &self.target,
            input,
            &self.token,
            Some(idempotency_key),
            &self.traceparent,
            self.timeout,
        );
        let outcome = match &result {
            Ok(reply) if reply.replayed => "replayed",
            Ok(_) => "success",
            Err(_) => "error",
        };
        self.telemetry.incr(&format!(
            "runner_connector_calls_total{{connector=\"{}\",operation=\"{}\",outcome=\"{}\"}}",
            connector, op, outcome
        ));
        result
    }
}

pub struct LlmReply {
    pub data: Value,
    pub content: String,
    pub reasoning: Option<String>,
    pub usage: Usage,
    pub prompt_tokens: u64,
    pub completion_tokens: u64,
}

#[derive(Clone)]
pub struct LlmProxyHandle {
    pub url: String,
    pub token: String,
    pub target: Value,
    pub traceparent: String,
    pub timeout: Duration,
    pub telemetry: Arc<Telemetry>,
}

impl LlmProxyHandle {
    pub fn chat(
        &self,
        model: &str,
        messages: &[Value],
        response_format: Option<Value>,
        tools: Option<Value>,
    ) -> Result<LlmReply, RunnerError> {
        let mut input = json!({"model": model, "messages": messages});
        if let Some(format) = response_format {
            input["response_format"] = format;
        }
        if let Some(tools) = tools {
            if !tools.is_null() {
                input["tools"] = tools;
            }
        }
        let reply_result = (|| -> Result<LlmReply, RunnerError> {
            let reply = call_connector(
                &self.url,
                "chat_completions",
                &self.target,
                &input,
                &self.token,
                None,
                &self.traceparent,
                self.timeout,
            )?;
            let data = reply.data;
            let message = data.pointer("/choices/0/message").ok_or_else(|| {
                RunnerError::new(
                    "upstream_response_invalid",
                    "LLM response has no choices[0].message",
                    false,
                    0,
                )
            })?;
            let content = message
                .get("content")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let reasoning = message
                .get("reasoning_content")
                .and_then(Value::as_str)
                .map(str::to_string);
            let tokens = data
                .pointer("/usage/total_tokens")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            let prompt_tokens = data
                .pointer("/usage/prompt_tokens")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            let completion_tokens = data
                .pointer("/usage/completion_tokens")
                .and_then(Value::as_u64)
                .unwrap_or(tokens.saturating_sub(prompt_tokens));
            let cost_usd = tokens as f64 * 0.00001;
            Ok(LlmReply {
                data,
                content,
                reasoning,
                usage: Usage {
                    turns: 1,
                    tokens,
                    cost_usd,
                },
                prompt_tokens,
                completion_tokens,
            })
        })();
        match &reply_result {
            Ok(reply) => {
                self.telemetry.incr(&format!(
                    "runner_llm_calls_total{{model=\"{}\",outcome=\"success\"}}",
                    model
                ));
                self.telemetry.add_metric(
                    "runner_llm_tokens_total{type=\"prompt\"}",
                    reply.prompt_tokens as f64,
                );
                self.telemetry.add_metric(
                    "runner_llm_tokens_total{type=\"completion\"}",
                    reply.completion_tokens as f64,
                );
                self.telemetry.add_metric(
                    "runner_llm_tokens_total{type=\"total\"}",
                    reply.usage.tokens as f64,
                );
                self.telemetry
                    .add_metric("runner_llm_cost_usd_total", reply.usage.cost_usd);
            }
            Err(_) => {
                self.telemetry.incr(&format!(
                    "runner_llm_calls_total{{model=\"{}\",outcome=\"error\"}}",
                    model
                ));
            }
        }
        reply_result
    }
}

#[derive(Clone)]
pub struct FactsHandle {
    pub urls: BTreeMap<String, String>,
    pub token: String,
    pub target_key: String,
    pub traceparent: String,
    pub telemetry: Arc<Telemetry>,
}

impl FactsHandle {
    pub fn read(&self, view: &str, query: &BTreeMap<String, Value>) -> Result<Value, RunnerError> {
        let (connector, entity) = view.split_once('.').unwrap_or(("gitlab", view));
        let url = self.urls.get(connector).ok_or_else(|| {
            RunnerError::policy_violation(format!("connector {connector} is not configured"))
        })?;
        let mut pairs: Vec<(String, String)> = Vec::new();
        let mut has_target = false;
        for (key, value) in query {
            if key == "target" {
                has_target = true;
            }
            pairs.push((key.clone(), scalar_text(value)));
        }
        if !has_target {
            pairs.push(("target".to_string(), self.target_key.clone()));
        }
        let result = read_facts(
            url,
            entity,
            &pairs,
            &self.token,
            &self.traceparent,
            Duration::from_secs(30),
        );
        self.telemetry.incr(&format!(
            "runner_connector_calls_total{{connector=\"{}\",operation=\"facts.{}\",outcome=\"{}\"}}",
            connector,
            entity,
            if result.is_ok() { "success" } else { "error" }
        ));
        result
    }
}

#[derive(Clone)]
pub struct SandboxHandle {
    pub sandbox: Sandbox,
}

impl SandboxHandle {
    pub fn write_file(&self, path: &str, content: &str) -> Result<(), RunnerError> {
        self.sandbox.write_file(path, content)
    }

    pub fn read_file(&self, path: &str) -> Result<String, RunnerError> {
        self.sandbox.read_file(path)
    }

    pub fn exists(&self, path: &str) -> bool {
        self.sandbox.exists(path)
    }

    pub fn run(
        &self,
        argv: &[String],
        working_dir: &str,
        timeout: Duration,
        env_allowlist: &[String],
        extra_env: &[(String, String)],
    ) -> Result<CommandResult, RunnerError> {
        self.sandbox
            .run_command(argv, working_dir, timeout, env_allowlist, extra_env)
    }
}

#[derive(Clone)]
pub struct PolicyHandle {
    pub recipe_name: String,
    pub output_paths: Vec<String>,
}

impl PolicyHandle {
    pub fn check_paths(&self, allow_paths: &[String], paths: &[String]) -> Result<(), RunnerError> {
        let offending: Vec<String> = paths
            .iter()
            .filter(|path| !matches_any(allow_paths, path))
            .cloned()
            .collect();
        if offending.is_empty() {
            return Ok(());
        }
        let code = if self.recipe_name == "llm-docs" || self.recipe_name.starts_with("llm-docs-") {
            "docs_only_violated"
        } else if self.recipe_name == "unit-tests" || self.recipe_name.starts_with("unit-tests-") {
            "tests_only_violated"
        } else {
            "scope_violation"
        };
        Err(RunnerError::new(
            code,
            format!("paths outside the allowed scope: {}", offending.join(", ")),
            false,
            0,
        ))
    }

    pub fn check_output_paths(&self, paths: &[String]) -> Result<(), RunnerError> {
        if self.output_paths.is_empty() {
            return Ok(());
        }
        self.check_paths(&self.output_paths, paths)
    }
}

pub fn scalar_text(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        Value::Bool(b) => b.to_string(),
        Value::Null => String::new(),
        other => serde_json::to_string(other).unwrap_or_default(),
    }
}

#[derive(Clone)]
pub struct TraceHandle {
    pub trace: TraceContext,
    pub telemetry: Arc<Telemetry>,
}

impl TraceHandle {
    pub fn traceparent(&self) -> String {
        self.trace.traceparent()
    }
}

pub struct StepContext {
    pub job: JobContext,
    pub facts: FactsHandle,
    pub connectors: ConnectorSet,
    pub llm: LlmProxyHandle,
    pub sandbox: SandboxHandle,
    pub artifacts: ArtifactHandle,
    pub policy: PolicyHandle,
    pub trace: TraceHandle,
    pub budget: BudgetHandle,
    pub prior_outputs: BTreeMap<String, Value>,
    pub job_input_hash: String,
    pub step_input: Value,
    pub recipe: Recipe,
    pub pi_binary: Option<String>,
    pub model: String,
}

impl StepContext {
    pub fn resolve_placeholders(&self, text: &str) -> String {
        let mut out = text.to_string();
        out = out.replace("{input_hash}", &self.job_input_hash);
        out = out.replace(
            "{input_hash8}",
            &self.job_input_hash[..8.min(self.job_input_hash.len())],
        );
        out = out.replace(
            "$target.key",
            &scalar_text(self.job.target.get("key").unwrap_or(&Value::Null)),
        );
        out = out.replace(
            "$target.type",
            &scalar_text(self.job.target.get("type").unwrap_or(&Value::Null)),
        );
        for (key, value) in self.job.target.as_object().into_iter().flatten() {
            out = out.replace(&format!("$target.{key}"), &scalar_text(value));
        }
        out = self.resolve_step_placeholders(&out);
        out
    }

    pub fn resolve_value(&self, value: &Value) -> Value {
        match value {
            Value::String(text) => {
                if let Some(path) = text.strip_prefix("$target.") {
                    let raw = self.job.target.get(path).cloned().unwrap_or(Value::Null);
                    if path == "key" {
                        if let Some(number) = raw.as_str().and_then(|s| s.parse::<i64>().ok()) {
                            return json!(number);
                        }
                    }
                    return raw;
                }
                if let Some(inner) = text.strip_prefix('{').and_then(|s| s.strip_suffix('}')) {
                    if let Some((step, field)) = inner.split_once('.') {
                        if let Some(found) = lookup_step_field(&self.prior_outputs, step, field) {
                            return found;
                        }
                    } else if inner == "input_hash" {
                        return Value::String(self.job_input_hash.clone());
                    } else if inner == "input_hash8" {
                        return Value::String(
                            self.job_input_hash[..8.min(self.job_input_hash.len())].to_string(),
                        );
                    }
                }
                Value::String(self.resolve_placeholders(text))
            }
            other => other.clone(),
        }
    }

    pub fn resolve_step_placeholders(&self, text: &str) -> String {
        let mut out = text.to_string();
        let mut cursor = 0usize;
        while let Some(open) = out[cursor..].find('{') {
            let start = cursor + open;
            let Some(close_rel) = out[start + 1..].find('}') else {
                break;
            };
            let close = start + 1 + close_rel;
            let inner = out[start + 1..close].to_string();
            if inner == "input_hash" || inner == "input_hash8" {
                let replacement = if inner == "input_hash" {
                    self.job_input_hash.clone()
                } else {
                    self.job_input_hash[..8.min(self.job_input_hash.len())].to_string()
                };
                out.replace_range(start..=close, &replacement);
                cursor = start + replacement.len();
                continue;
            }
            if let Some((step, field)) = inner.split_once('.') {
                if let Some(value) = lookup_step_field(&self.prior_outputs, step, field) {
                    let replacement = scalar_text(&value);
                    out.replace_range(start..=close, &replacement);
                    cursor = start + replacement.len();
                    continue;
                }
            }
            cursor = close + 1;
        }
        out
    }
}

fn lookup_step_field(outputs: &BTreeMap<String, Value>, step: &str, field: &str) -> Option<Value> {
    outputs.get(step).and_then(|output| {
        let mut current = output;
        for part in field.split('.') {
            current = current.get(part)?;
        }
        if current.is_null() {
            None
        } else {
            Some(current.clone())
        }
    })
}
