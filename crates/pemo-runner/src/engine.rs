use pemo_connector_sdk::helpers::backoff_delay_ms;
use pemo_connector_sdk::telemetry::{new_id16, Telemetry, TraceContext};
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crate::client::{ConnectorReply, OrchestratorClient};
use crate::error::RunnerError;
use crate::handles::{
    scalar_text, ArtifactHandle, ArtifactRef, BudgetHandle, ConnectorSet, EffectiveBudget,
    FactsHandle, JobContext, LlmProxyHandle, PolicyHandle, SandboxHandle, StepContext, TraceHandle,
    Usage,
};
use crate::pi;
use crate::recipe::{
    canonical_json, matches_any, parse_recipe_with_pi, recipe_output_value, sha256_hex,
    step_input_hash, validate_value, Recipe, Step,
};
use crate::sandbox::Sandbox;

pub const EXTERNAL_TIMEOUT_SECS: u64 = 30;
pub const LLM_TIMEOUT_SECS: u64 = 120;
pub const HEARTBEAT_RETRY_MAX: u32 = 2;
pub const HEARTBEAT_RETRY_BASE_MS: u64 = 10;
pub const HEARTBEAT_RETRY_CAP_MS: u64 = 1_000;
const MAX_STEP_OUTPUT_BYTES: usize = 1_048_576;

#[derive(Clone, Debug)]
pub struct EngineConfig {
    pub orchestrator_url: String,
    pub job_id: String,
    pub job_token: String,
    pub connector_urls: BTreeMap<String, String>,
    pub workspace: PathBuf,
    pub pi_binary: Option<String>,
    pub heartbeat_interval: Duration,
    pub telemetry_file: Option<String>,
    pub model: String,
}

impl EngineConfig {
    pub fn from_env() -> Result<Self, RunnerError> {
        let job_id = std::env::var("PEMO_JOB_ID")
            .map_err(|_| RunnerError::invalid_recipe("PEMO_JOB_ID is required"))?;
        let job_token = std::env::var("PEMO_JOB_TOKEN")
            .map_err(|_| RunnerError::invalid_recipe("PEMO_JOB_TOKEN is required"))?;
        let orchestrator_url = std::env::var("PEMO_ORCHESTRATOR_URL")
            .unwrap_or_else(|_| "http://orchestrator:9000".to_string());
        let workspace = PathBuf::from(
            std::env::var("PEMO_WORKSPACE").unwrap_or_else(|_| "/workspace".to_string()),
        );
        let mut connector_urls = BTreeMap::new();
        connector_urls.insert(
            "gitlab".to_string(),
            std::env::var("PEMO_CONNECTOR_GITLAB_URL")
                .unwrap_or_else(|_| "http://connector-gitlab:8080".to_string()),
        );
        connector_urls.insert(
            "llm".to_string(),
            std::env::var("PEMO_CONNECTOR_LLM_URL")
                .unwrap_or_else(|_| "http://connector-llm:8080".to_string()),
        );
        for name in ["jira", "confluence", "trivy", "svace", "rag"] {
            let env_key = format!("PEMO_CONNECTOR_{}_URL", name.to_ascii_uppercase());
            connector_urls.insert(
                name.to_string(),
                std::env::var(&env_key).unwrap_or_else(|_| format!("http://connector-{name}:8080")),
            );
        }
        let pi_binary = std::env::var("PEMO_PI_BINARY")
            .ok()
            .filter(|s| !s.is_empty());
        let heartbeat_interval = Duration::from_millis(
            std::env::var("PEMO_HEARTBEAT_MS")
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(15_000),
        );
        let telemetry_file = std::env::var("PEMO_TELEMETRY_FILE")
            .ok()
            .filter(|s| !s.is_empty());
        let model =
            std::env::var("PEMO_LLM_MODEL").unwrap_or_else(|_| "pemo-chat".to_string());
        Ok(Self {
            orchestrator_url,
            job_id,
            job_token,
            connector_urls,
            workspace,
            pi_binary,
            heartbeat_interval,
            telemetry_file,
            model,
        })
    }
}

#[derive(Clone, Debug)]
pub struct RunOutcome {
    pub status: String,
    pub steps_executed: usize,
    pub steps_replayed: usize,
    pub usage: Usage,
}

#[derive(Clone, Debug)]
struct SavedStep {
    name: String,
    seq: u32,
    input_hash: String,
    output: Value,
    output_hash: String,
    artifact_refs: Vec<ArtifactRef>,
}

struct Heartbeat {
    stop: Arc<AtomicBool>,
    error: Arc<Mutex<Option<RunnerError>>>,
    handle: Option<JoinHandle<()>>,
}

impl Heartbeat {
    fn start(
        client: OrchestratorClient,
        job_id: String,
        interval: Duration,
        telemetry: Arc<Telemetry>,
        deadline: Option<Instant>,
    ) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let error = Arc::new(Mutex::new(None));
        let thread_stop = stop.clone();
        let thread_error = error.clone();
        let handle = thread::Builder::new()
            .stack_size(128 * 1024)
            .spawn(move || {
                let sleep_unless_stopped = |wait: Duration| -> bool {
                    let mut waited = Duration::ZERO;
                    while waited < wait {
                        if thread_stop.load(Ordering::SeqCst) {
                            return false;
                        }
                        let step = Duration::from_millis(20).min(wait - waited);
                        thread::sleep(step);
                        waited += step;
                    }
                    !thread_stop.load(Ordering::SeqCst)
                };
                while sleep_unless_stopped(interval) {
                    let mut transient_failures = 0u32;
                    loop {
                        if thread_stop.load(Ordering::SeqCst) {
                            return;
                        }
                        match client.heartbeat(&job_id) {
                            Ok(_) => break,
                            Err(err) => {
                                let terminal = matches!(
                                    err.code.as_str(),
                                    "lease_lost"
                                        | "job_terminal"
                                        | "deadline_exceeded"
                                        | "unauthorized"
                                        | "forbidden"
                                );
                                if terminal || !err.retryable {
                                    *thread_error.lock().unwrap_or_else(|e| e.into_inner()) =
                                        Some(err);
                                    return;
                                }
                                transient_failures += 1;
                                if transient_failures > HEARTBEAT_RETRY_MAX {
                                    *thread_error.lock().unwrap_or_else(|e| e.into_inner()) =
                                        Some(err);
                                    return;
                                }
                                telemetry.add_metric("runner_retries_total", 1.0);
                                let mut delay_ms = backoff_delay_ms(
                                    transient_failures - 1,
                                    HEARTBEAT_RETRY_BASE_MS,
                                    HEARTBEAT_RETRY_CAP_MS,
                                    err.retry_after_ms,
                                );
                                if let Some(deadline) = deadline {
                                    let now = Instant::now();
                                    if now >= deadline {
                                        *thread_error.lock().unwrap_or_else(|e| e.into_inner()) =
                                            Some(RunnerError::new(
                                                "deadline_exceeded",
                                                "job deadline reached during heartbeat retry",
                                                false,
                                                0,
                                            ));
                                        return;
                                    }
                                    let remaining_ms =
                                        deadline.duration_since(now).as_millis().max(1) as u64;
                                    delay_ms = delay_ms.min(remaining_ms).max(1);
                                }
                                if !sleep_unless_stopped(Duration::from_millis(delay_ms)) {
                                    return;
                                }
                            }
                        }
                    }
                }
            })
            .ok();
        Self {
            stop,
            error,
            handle,
        }
    }

    fn check(&self) -> Option<RunnerError> {
        self.error.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    fn stop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for Heartbeat {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

struct StepExecution {
    output: Value,
    artifacts: Vec<ArtifactRef>,
    stop_error: Option<RunnerError>,
}

struct StepSpan<'a> {
    step: &'a Step,
    input_hash: &'a str,
    output_hash: &'a str,
    outcome: &'a str,
    error: Option<&'a RunnerError>,
    started: Instant,
    delta: Usage,
    artifacts: &'a [ArtifactRef],
}

struct Engine {
    config: EngineConfig,
    recipe: Recipe,
    job: JobContext,
    client: OrchestratorClient,
    sandbox: Sandbox,
    telemetry: Arc<Telemetry>,
    trace: TraceContext,
    effective: EffectiveBudget,
    usage: Usage,
    step_outputs: BTreeMap<String, Value>,
    saved_steps: Vec<SavedStep>,
    heartbeat: Heartbeat,
    started: Instant,
}

pub fn run_recipe(recipe_yaml: &str, config: EngineConfig) -> Result<RunOutcome, RunnerError> {
    let pi_available = config.pi_binary.is_some();
    let recipe = parse_recipe_with_pi(recipe_yaml, pi_available)?;
    let client = OrchestratorClient::new(&config.orchestrator_url, &config.job_token);
    let context = client.get_job(&config.job_id)?;
    let job_value = context
        .get("job")
        .cloned()
        .ok_or_else(|| RunnerError::orchestrator_unavailable("job context lacks job"))?;
    let job = parse_job_context(&job_value)?;
    if job.status != "running" {
        return Err(RunnerError::new(
            "job_terminal",
            format!("job is in terminal state {}", job.status),
            false,
            0,
        ));
    }
    if let Err(err) = validate_target(&recipe, &job.target) {
        let _ = client.fail(&config.job_id, &err);
        return Err(err);
    }
    let saved_steps = parse_saved_steps(&context)?;
    let telemetry = Arc::new(Telemetry::new(config.telemetry_file.clone()));
    let trace = TraceContext {
        trace_id: job.trace_id.clone(),
        span_id: new_id16(),
        parent_span_id: None,
    };
    let effective = effective_budget(&recipe, &job)?;
    let initial_retries = job.attempt.saturating_sub(1).max(0) as f64;
    telemetry.metric("runner_retries_total", initial_retries);
    let job_deadline = job
        .deadline_at
        .as_deref()
        .and_then(|text| chrono::DateTime::parse_from_rfc3339(text).ok())
        .map(|deadline| {
            let remaining = (deadline.with_timezone(&chrono::Utc) - chrono::Utc::now())
                .to_std()
                .unwrap_or(Duration::ZERO);
            Instant::now() + remaining
        });
    let heartbeat = Heartbeat::start(
        client.clone(),
        config.job_id.clone(),
        config.heartbeat_interval,
        telemetry.clone(),
        job_deadline,
    );
    let sandbox = Sandbox::new(config.workspace.clone());
    let mut engine = Engine {
        config,
        recipe,
        job,
        client,
        sandbox,
        telemetry,
        trace,
        effective,
        usage: Usage::default(),
        step_outputs: BTreeMap::new(),
        saved_steps,
        heartbeat,
        started: Instant::now(),
    };
    engine.usage = engine.job.usage;
    engine.run()
}

fn parse_job_context(value: &Value) -> Result<JobContext, RunnerError> {
    let id = value
        .get("id")
        .and_then(Value::as_str)
        .ok_or_else(|| RunnerError::orchestrator_unavailable("job context lacks id"))?
        .to_string();
    let target = value.get("target").cloned().unwrap_or(json!({}));
    Ok(JobContext {
        id,
        recipe: value
            .get("recipe")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
        target,
        input_version: value
            .get("input_version")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
        status: value
            .get("status")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
        attempt: value.get("attempt").and_then(Value::as_i64).unwrap_or(1),
        trace_id: value
            .get("trace_id")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
        budget: value.get("budget").cloned().unwrap_or(json!({})),
        usage: Usage::from_json(value.get("usage").unwrap_or(&json!({}))),
        deadline_at: value
            .get("deadline_at")
            .and_then(Value::as_str)
            .map(str::to_string),
    })
}

fn parse_saved_steps(context: &Value) -> Result<Vec<SavedStep>, RunnerError> {
    let mut steps = Vec::new();
    for item in context
        .get("steps")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let name = item
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let seq = item.get("seq").and_then(Value::as_u64).unwrap_or(0) as u32;
        let mut artifact_refs = Vec::new();
        for reference in item
            .get("artifact_refs")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            if let (Some(artifact_id), Some(sha256), Some(size_bytes)) = (
                reference.get("artifact_id").and_then(Value::as_str),
                reference.get("sha256").and_then(Value::as_str),
                reference.get("size_bytes").and_then(Value::as_u64),
            ) {
                artifact_refs.push(ArtifactRef {
                    artifact_id: artifact_id.to_string(),
                    sha256: sha256.to_string(),
                    size_bytes,
                });
            }
        }
        steps.push(SavedStep {
            name,
            seq,
            input_hash: item
                .get("input_hash")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
            output: item.get("output").cloned().unwrap_or(Value::Null),
            output_hash: item
                .get("output_hash")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
            artifact_refs,
        });
    }
    Ok(steps)
}

fn validate_target(recipe: &Recipe, target: &Value) -> Result<(), RunnerError> {
    let target_type = target.get("type").and_then(Value::as_str).unwrap_or("");
    if target_type != recipe.target_type {
        return Err(RunnerError::new(
            "unexpected_target",
            format!(
                "target type {target_type} does not match recipe target {}",
                recipe.target_type
            ),
            false,
            0,
        ));
    }
    if target
        .get("key")
        .and_then(Value::as_str)
        .map(|s| s.is_empty())
        .unwrap_or(true)
    {
        return Err(RunnerError::new(
            "unexpected_target",
            "target.key is required",
            false,
            0,
        ));
    }
    for field in &recipe.target_required_fields {
        let present = target
            .get(field)
            .and_then(Value::as_str)
            .map(|s| !s.is_empty())
            .unwrap_or(false);
        if !present {
            return Err(RunnerError::new(
                "unexpected_target",
                format!("target.{field} is required by the recipe"),
                false,
                0,
            ));
        }
    }
    Ok(())
}

fn effective_budget(recipe: &Recipe, job: &JobContext) -> Result<EffectiveBudget, RunnerError> {
    let job_turns = job
        .budget
        .get("max_turns")
        .and_then(Value::as_u64)
        .unwrap_or(12);
    let job_tokens = job
        .budget
        .get("max_tokens")
        .and_then(Value::as_u64)
        .unwrap_or(200_000);
    let job_cost = job
        .budget
        .get("max_cost_usd")
        .and_then(Value::as_f64)
        .unwrap_or(2.0);
    let job_deadline = job
        .budget
        .get("deadline_sec")
        .and_then(Value::as_u64)
        .unwrap_or(900);
    let max_turns = recipe
        .budget
        .max_turns
        .map(|v| v.min(job_turns))
        .unwrap_or(job_turns);
    let max_tokens = recipe
        .budget
        .max_tokens
        .map(|v| v.min(job_tokens))
        .unwrap_or(job_tokens);
    let max_cost_usd = recipe
        .budget
        .max_cost_usd
        .map(|v| v.min(job_cost))
        .unwrap_or(job_cost);
    let deadline_sec = recipe
        .budget
        .deadline_sec
        .map(|v| v.min(job_deadline))
        .unwrap_or(job_deadline);
    Ok(EffectiveBudget {
        max_turns,
        max_tokens,
        max_cost_usd,
        deadline: Duration::from_secs(deadline_sec),
    })
}

impl Engine {
    fn target_key(&self) -> String {
        let ty = self
            .job
            .target
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or("");
        let key = self
            .job
            .target
            .get("key")
            .and_then(Value::as_str)
            .unwrap_or("");
        format!("{ty}:{key}")
    }

    fn record_job_span(&self, outcome: &str, error: Option<&RunnerError>) {
        let mut attrs: BTreeMap<String, Value> = BTreeMap::new();
        attrs.insert("job.id".into(), json!(self.job.id));
        attrs.insert("recipe".into(), json!(self.recipe.name));
        attrs.insert("recipe.version".into(), json!(self.recipe.version));
        attrs.insert(
            "target.type".into(),
            self.job.target.get("type").cloned().unwrap_or(Value::Null),
        );
        attrs.insert(
            "target.key".into(),
            self.job.target.get("key").cloned().unwrap_or(Value::Null),
        );
        attrs.insert("input_version".into(), json!(self.job.input_version));
        attrs.insert("budget.max_turns".into(), json!(self.effective.max_turns));
        attrs.insert("budget.max_tokens".into(), json!(self.effective.max_tokens));
        attrs.insert(
            "budget.max_cost_usd".into(),
            json!(self.effective.max_cost_usd),
        );
        attrs.insert(
            "budget.deadline_sec".into(),
            json!(self.effective.deadline.as_secs()),
        );
        attrs.insert("attempt".into(), json!(self.job.attempt));
        attrs.insert("outcome".into(), json!(outcome));
        attrs.insert(
            "duration_ms".into(),
            json!(self.started.elapsed().as_secs_f64() * 1000.0),
        );
        attrs.insert("usage.turns".into(), json!(self.usage.turns));
        attrs.insert("usage.tokens".into(), json!(self.usage.tokens));
        attrs.insert("usage.cost_usd".into(), json!(self.usage.cost_usd));
        if let Some(err) = error {
            attrs.insert("error.code".into(), json!(err.code));
            attrs.insert("error.retryable".into(), json!(err.retryable));
        }
        self.telemetry
            .span(&self.trace, "runner.job", attrs, self.started);
        self.telemetry.incr(&format!(
            "runner_jobs_total{{recipe=\"{}\",outcome=\"{}\"}}",
            self.recipe.name, outcome
        ));
        self.record_budget_remaining();
    }

    fn record_budget_remaining(&self) {
        let used = self.usage;
        let remaining_turns = self.effective.max_turns.saturating_sub(used.turns) as f64;
        let remaining_tokens = self.effective.max_tokens.saturating_sub(used.tokens) as f64;
        let remaining_cost = (self.effective.max_cost_usd - used.cost_usd).max(0.0);
        let remaining_deadline =
            self.effective.deadline.as_secs_f64() - self.started.elapsed().as_secs_f64();
        let remaining_deadline = remaining_deadline.max(0.0);
        self.telemetry.metric(
            "runner_budget_remaining{resource=\"turns\"}",
            remaining_turns,
        );
        self.telemetry.metric(
            "runner_budget_remaining{resource=\"tokens\"}",
            remaining_tokens,
        );
        self.telemetry.metric(
            "runner_budget_remaining{resource=\"cost_usd\"}",
            remaining_cost,
        );
        self.telemetry.metric(
            "runner_budget_remaining{resource=\"deadline_sec\"}",
            remaining_deadline,
        );
    }

    fn fail_step(
        &mut self,
        step: &Step,
        input_hash: &str,
        started: Instant,
        delta: Usage,
        err: RunnerError,
    ) -> Result<RunOutcome, RunnerError> {
        self.record_step_span(&StepSpan {
            step,
            input_hash,
            output_hash: "",
            outcome: "error",
            error: Some(&err),
            started,
            delta,
            artifacts: &[],
        });
        self.fail_and_return(err)
    }

    fn record_step_span(&self, span: &StepSpan<'_>) {
        let mut attrs: BTreeMap<String, Value> = BTreeMap::new();
        attrs.insert("job.id".into(), json!(self.job.id));
        attrs.insert("step.name".into(), json!(span.step.name));
        attrs.insert("step.seq".into(), json!(span.step.seq));
        attrs.insert("step.kind".into(), json!(span.step.kind));
        attrs.insert("step.input_hash".into(), json!(span.input_hash));
        attrs.insert("step.output_hash".into(), json!(span.output_hash));
        attrs.insert("outcome".into(), json!(span.outcome));
        attrs.insert(
            "duration_ms".into(),
            json!(span.started.elapsed().as_secs_f64() * 1000.0),
        );
        attrs.insert("usage.turns".into(), json!(span.delta.turns));
        attrs.insert("usage.tokens".into(), json!(span.delta.tokens));
        attrs.insert("usage.cost_usd".into(), json!(span.delta.cost_usd));
        if let Some(first) = span.artifacts.first() {
            attrs.insert("artifact.id".into(), json!(first.artifact_id));
            attrs.insert("artifact.sha256".into(), json!(first.sha256));
        }
        if let Some(err) = span.error {
            attrs.insert("error.code".into(), json!(err.code));
            attrs.insert("error.retryable".into(), json!(err.retryable));
        }
        self.telemetry
            .span(&self.trace, "runner.step", attrs, span.started);
        self.telemetry.metric(
            &format!(
                "runner_step_duration_ms{{recipe=\"{}\",step=\"{}\",kind=\"{}\",outcome=\"{}\"}}",
                self.recipe.name, span.step.name, span.step.kind, span.outcome
            ),
            span.started.elapsed().as_secs_f64() * 1000.0,
        );
        self.record_budget_remaining();
    }

    fn fail_and_return(&mut self, err: RunnerError) -> Result<RunOutcome, RunnerError> {
        self.heartbeat.stop();
        // Record telemetry before notifying the orchestrator: the executor may
        // terminate this worker as soon as the fail request is accepted.
        self.record_job_span("error", Some(&err));
        let _ = self.client.fail(&self.config.job_id, &err);
        Err(err)
    }

    fn run(&mut self) -> Result<RunOutcome, RunnerError> {
        let steps = self.recipe.steps.clone();
        let mut previous_output = Value::Object(Map::new());
        let mut executed = 0usize;
        let mut replayed = 0usize;
        for step in &steps {
            if let Some(err) = self.heartbeat.check() {
                return self.fail_and_return(err);
            }
            let started = Instant::now();
            let step_input = if step.seq == 1 {
                let mut input = Map::new();
                if let Some(props) = step
                    .input_schema
                    .get("properties")
                    .and_then(Value::as_object)
                {
                    for key in props.keys() {
                        if let Some(value) = self.job.target.get(key) {
                            input.insert(key.clone(), value.clone());
                        }
                    }
                }
                Value::Object(input)
            } else {
                previous_output.clone()
            };
            if let Err(message) = validate_value(&step.input_schema, &step_input, "input") {
                let err = RunnerError::new("step_type_mismatch", message, false, 0);
                return self.fail_and_return(err);
            }
            let input_hash = step_input_hash(
                &self.recipe,
                &self.job.target,
                &self.job.input_version,
                step,
                &step_input,
            );
            if let Some(saved) = self
                .saved_steps
                .iter()
                .find(|saved| saved.name == step.name)
                .cloned()
            {
                if saved.seq != step.seq {
                    let err = RunnerError::new(
                        "step_conflict",
                        format!("saved step {} has a different seq", step.name),
                        false,
                        0,
                    );
                    return self.fail_and_return(err);
                }
                if saved.input_hash != input_hash {
                    let err = RunnerError::new(
                        "step_input_mismatch",
                        format!("saved step {} has a different input hash", step.name),
                        false,
                        0,
                    );
                    return self.fail_and_return(err);
                }
                if saved.output.is_null() {
                    let err = RunnerError::new(
                        "missing_step_output",
                        format!("saved step {} has no output", step.name),
                        false,
                        0,
                    );
                    return self.fail_and_return(err);
                }
                let computed = sha256_hex(canonical_json(&saved.output).as_bytes());
                if computed != saved.output_hash {
                    let err = RunnerError::new(
                        "missing_step_output",
                        format!("saved step {} output hash mismatch", step.name),
                        false,
                        0,
                    );
                    return self.fail_and_return(err);
                }
                if let Err(message) = validate_value(&step.output_schema, &saved.output, "output") {
                    let err = RunnerError::new(
                        "missing_step_output",
                        format!("saved step {} output invalid: {message}", step.name),
                        false,
                        0,
                    );
                    return self.fail_and_return(err);
                }
                let artifacts = ArtifactHandle {
                    client: self.client.clone(),
                    job_id: self.config.job_id.clone(),
                };
                for reference in &saved.artifact_refs {
                    if let Err(err) = artifacts.verify_ref(reference) {
                        return self.fail_step(step, &input_hash, started, Usage::default(), err);
                    }
                }
                self.step_outputs
                    .insert(step.name.clone(), saved.output.clone());
                previous_output = saved.output.clone();
                self.record_step_span(&StepSpan {
                    step,
                    input_hash: &input_hash,
                    output_hash: &saved.output_hash,
                    outcome: "replayed",
                    error: None,
                    started,
                    delta: Usage::default(),
                    artifacts: &saved.artifact_refs,
                });
                replayed += 1;
                continue;
            }
            if matches!(step.kind.as_str(), "verify" | "sandbox") {
                if let Err(err) = self.materialize_snapshot() {
                    return self.fail_and_return(err);
                }
            }
            let context = self.build_step_context(step, &step_input);
            let execution = match self.execute_step(step, &context) {
                Ok(execution) => execution,
                Err(err) => {
                    let used_total = context.budget.usage();
                    let delta = Usage {
                        turns: used_total.turns.saturating_sub(self.usage.turns),
                        tokens: used_total.tokens.saturating_sub(self.usage.tokens),
                        cost_usd: (used_total.cost_usd - self.usage.cost_usd).max(0.0),
                    };
                    self.usage = used_total;
                    return self.fail_step(step, &input_hash, started, delta, err);
                }
            };
            let used_total = context.budget.usage();
            let delta = Usage {
                turns: used_total.turns.saturating_sub(self.usage.turns),
                tokens: used_total.tokens.saturating_sub(self.usage.tokens),
                cost_usd: (used_total.cost_usd - self.usage.cost_usd).max(0.0),
            };
            self.usage = used_total;
            if let Err(err) = self.validate_and_save_step(step, &input_hash, &execution, delta) {
                return self.fail_step(step, &input_hash, started, delta, err);
            }
            self.step_outputs
                .insert(step.name.clone(), execution.output.clone());
            previous_output = execution.output.clone();
            let output_hash = sha256_hex(canonical_json(&execution.output).as_bytes());
            if let Some(err) = execution.stop_error {
                return self.fail_step(step, &input_hash, started, delta, err);
            }
            self.record_step_span(&StepSpan {
                step,
                input_hash: &input_hash,
                output_hash: &output_hash,
                outcome: "success",
                error: None,
                started,
                delta,
                artifacts: &execution.artifacts,
            });
            executed += 1;
        }
        if let Some(err) = self.heartbeat.check() {
            return self.fail_and_return(err);
        }
        self.heartbeat.stop();
        if let Err(err) = self.client.complete(&self.config.job_id, &previous_output) {
            self.record_job_span("error", Some(&err));
            return Err(err);
        }
        self.record_job_span("success", None);
        Ok(RunOutcome {
            status: "succeeded".to_string(),
            steps_executed: executed,
            steps_replayed: replayed,
            usage: self.usage,
        })
    }

    fn materialize_snapshot(&self) -> Result<(), RunnerError> {
        self.sandbox.ensure_writable()?;
        for output in self.step_outputs.values() {
            let has_base = output.get("base_sha").is_some();
            let Some(files) = output.get("files").and_then(Value::as_array) else {
                continue;
            };
            if !has_base {
                continue;
            }
            for file in files {
                if let (Some(path), Some(content)) = (
                    file.get("path").and_then(Value::as_str),
                    file.get("content").and_then(Value::as_str),
                ) {
                    self.sandbox.write_file(path, content)?;
                }
            }
            return Ok(());
        }
        Ok(())
    }

    fn build_step_context(&self, step: &Step, step_input: &Value) -> StepContext {
        let traceparent = self.trace.traceparent();
        let target_key = self.target_key();
        let job_clone = self.job.clone();
        let effective = self.effective.clone();
        let initial = self.usage;
        let input_clone = step_input.clone();
        let _ = step;
        StepContext {
            job: job_clone,
            facts: FactsHandle {
                urls: self.config.connector_urls.clone(),
                token: self.config.job_token.clone(),
                target_key,
                traceparent: traceparent.clone(),
                telemetry: self.telemetry.clone(),
            },
            connectors: ConnectorSet {
                urls: self.config.connector_urls.clone(),
                token: self.config.job_token.clone(),
                target: self.job.target.clone(),
                traceparent: traceparent.clone(),
                timeout: Duration::from_secs(EXTERNAL_TIMEOUT_SECS),
                telemetry: self.telemetry.clone(),
            },
            llm: LlmProxyHandle {
                url: self
                    .config
                    .connector_urls
                    .get("llm")
                    .cloned()
                    .unwrap_or_else(|| "http://connector-llm:8080".to_string()),
                token: self.config.job_token.clone(),
                target: self.job.target.clone(),
                traceparent,
                timeout: Duration::from_secs(LLM_TIMEOUT_SECS),
                telemetry: self.telemetry.clone(),
            },
            sandbox: SandboxHandle {
                sandbox: self.sandbox.clone(),
            },
            artifacts: ArtifactHandle {
                client: self.client.clone(),
                job_id: self.config.job_id.clone(),
            },
            policy: PolicyHandle {
                recipe_name: self.recipe.name.clone(),
                output_paths: self.recipe.input_version.output_paths.clone(),
            },
            trace: TraceHandle {
                trace: self.trace.clone(),
                telemetry: self.telemetry.clone(),
            },
            budget: BudgetHandle::new(effective, initial, self.started),
            prior_outputs: self.step_outputs.clone(),
            job_input_hash: self.job.input_version.clone(),
            step_input: input_clone,
            recipe: self.recipe.clone(),
            pi_binary: self.config.pi_binary.clone(),
            model: self.config.model.clone(),
        }
    }

    fn execute_step(&self, step: &Step, ctx: &StepContext) -> Result<StepExecution, RunnerError> {
        match step.kind.as_str() {
            "facts" => self.exec_facts(step, ctx),
            "connector_read" => self.exec_connector_read(step, ctx),
            "llm" => self.exec_llm(step, ctx),
            "sandbox" => self.exec_sandbox(step, ctx),
            "verify" => self.exec_verify(step, ctx),
            "mutation" => self.exec_mutation(step, ctx),
            "pi" => self.exec_pi(step, ctx),
            other => Err(RunnerError::invalid_recipe(format!(
                "unknown step kind {other}"
            ))),
        }
    }

    fn validate_and_save_step(
        &self,
        step: &Step,
        input_hash: &str,
        execution: &StepExecution,
        delta: Usage,
    ) -> Result<(), RunnerError> {
        let serialized = canonical_json(&execution.output);
        if serialized.len() > MAX_STEP_OUTPUT_BYTES {
            return Err(RunnerError::invalid_step_output(format!(
                "step {} output exceeds 1 MiB",
                step.name
            )));
        }
        if let Err(message) = validate_value(&step.output_schema, &execution.output, "output") {
            return Err(RunnerError::invalid_step_output(format!(
                "step {} output invalid: {message}",
                step.name
            )));
        }
        let output_hash = sha256_hex(serialized.as_bytes());
        let artifact_refs: Vec<Value> = execution
            .artifacts
            .iter()
            .map(ArtifactRef::to_json)
            .collect();
        let body = json!({
            "name": step.name,
            "seq": step.seq,
            "input_hash": input_hash,
            "output": execution.output,
            "output_hash": output_hash,
            "usage": delta.to_json(),
            "artifact_refs": artifact_refs,
        });
        self.client
            .save_step(&self.config.job_id, &body)
            .map(|_| ())
    }

    fn exec_facts(&self, step: &Step, ctx: &StepContext) -> Result<StepExecution, RunnerError> {
        ctx.budget.check_deadline()?;
        let query: BTreeMap<String, Value> = step
            .query
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        let mut views: BTreeMap<String, Value> = BTreeMap::new();
        for view in &step.views {
            let response = ctx.facts.read(view, &query)?;
            let items = response
                .get("items")
                .cloned()
                .unwrap_or(Value::Array(vec![]));
            views.insert(view.clone(), items);
        }
        let mut output = Map::new();
        if let Some(props) = step.output_properties() {
            for prop in props.keys() {
                if let Some(value) = views.get(prop) {
                    output.insert(prop.clone(), value.clone());
                    continue;
                }
                if let Some((_, suffix)) = step
                    .views
                    .iter()
                    .filter_map(|v| v.split_once('.'))
                    .find(|(_, s)| *s == prop)
                {
                    let _ = suffix;
                    if let Some(view) = step.views.iter().find(|v| v.ends_with(&format!(".{prop}")))
                    {
                        if let Some(value) = views.get(view) {
                            output.insert(prop.clone(), value.clone());
                            continue;
                        }
                    }
                }
                if prop == "items" || prop == "facts" {
                    let value = if step.views.len() == 1 {
                        views
                            .values()
                            .next()
                            .cloned()
                            .unwrap_or(Value::Array(vec![]))
                    } else {
                        Value::Object(views.clone().into_iter().collect())
                    };
                    output.insert(prop.clone(), value);
                } else if prop == "target" {
                    output.insert(prop.clone(), ctx.job.target.clone());
                }
            }
        }
        Ok(StepExecution {
            output: recipe_output_value(step, &Value::Object(output)),
            artifacts: Vec::new(),
            stop_error: None,
        })
    }

    fn exec_connector_read(
        &self,
        step: &Step,
        ctx: &StepContext,
    ) -> Result<StepExecution, RunnerError> {
        let mut results: Vec<(String, Value)> = Vec::new();
        for op in &step.operations {
            let (connector, _) = op
                .operation
                .split_once('.')
                .ok_or_else(|| RunnerError::invalid_recipe("operation must be <connector>.<op>"))?;
            ctx.connectors.url_for(connector)?;
            let mut fetch = |input: Value| -> Result<(), RunnerError> {
                match ctx.connectors.read(&op.operation, &input) {
                    Ok(data) => {
                        results.push((op.operation.clone(), unwrap_read_data(data)));
                        Ok(())
                    }
                    Err(err)
                        if op.optional && (err.code == "not_found" || err.status == Some(404)) =>
                    {
                        Ok(())
                    }
                    Err(err) => Err(err),
                }
            };
            if let Some(foreach) = &op.foreach {
                for item in &foreach.list {
                    let mut vars = BTreeMap::new();
                    vars.insert(foreach.var.clone(), item.clone());
                    let input = resolve_read_input(&op.input, ctx, &vars);
                    fetch(input)?;
                }
            } else {
                let input = resolve_read_input(&op.input, ctx, &BTreeMap::new());
                fetch(input)?;
            }
        }
        let output = build_connector_read_output(step, ctx, &results)?;
        Ok(StepExecution {
            output: recipe_output_value(step, &output),
            artifacts: Vec::new(),
            stop_error: None,
        })
    }

    fn exec_llm(&self, step: &Step, ctx: &StepContext) -> Result<StepExecution, RunnerError> {
        ctx.budget.charge(Usage {
            turns: 1,
            tokens: 0,
            cost_usd: 0.0,
        })?;
        let model = std::env::var("PEMO_LLM_MODEL")
            .ok()
            .filter(|value| !value.trim().is_empty())
            .unwrap_or_else(|| step.model.clone().unwrap_or_else(|| ctx.model.clone()));
        let mut messages: Vec<Value> = step
            .request_messages
            .iter()
            .map(|message| {
                json!({
                    "role": message.role,
                    "content": ctx.resolve_placeholders(&message.content),
                })
            })
            .collect();
        if let Some(marker) = &step.fixture_marker {
            let present = messages.iter().any(|m| {
                m.get("content")
                    .and_then(Value::as_str)
                    .map(|c| c.contains(marker))
                    .unwrap_or(false)
            });
            if !present {
                if let Some(first) = messages.first_mut() {
                    if let Some(content) = first.get("content").and_then(Value::as_str) {
                        first["content"] = json!(format!("{content} {marker}"));
                    }
                }
            }
        }
        let response_format = step
            .response_schema
            .as_ref()
            .map(|_| json!({"type": "json_object"}));
        let remaining = ctx.budget.remaining_deadline();
        if remaining.is_zero() {
            return Err(RunnerError::new(
                "deadline_exceeded",
                "recipe budget deadline exceeded before LLM request",
                false,
                0,
            ));
        }
        let mut llm = ctx.llm.clone();
        let deadline_bound = remaining < llm.timeout;
        llm.timeout = llm.timeout.min(remaining);
        let reply = match llm.chat(&model, &messages, response_format, None) {
            Ok(reply) => reply,
            Err(err) => {
                if ctx.budget.remaining_deadline().is_zero()
                    || (deadline_bound && err.code == "upstream_timeout")
                {
                    return Err(RunnerError::new(
                        "deadline_exceeded",
                        "recipe budget deadline exceeded during LLM request",
                        false,
                        0,
                    ));
                }
                return Err(err);
            }
        };
        ctx.budget.charge(Usage {
            turns: 0,
            tokens: reply.usage.tokens,
            cost_usd: reply.usage.cost_usd,
        })?;
        let parsed: Value = serde_json::from_str(&reply.content).map_err(|e| {
            RunnerError::new(
                "invalid_llm_output",
                format!("model output is not valid JSON: {e}"),
                false,
                0,
            )
        })?;
        if let Some(schema) = &step.response_schema {
            validate_value(schema, &parsed, "llm_output").map_err(|message| {
                RunnerError::new(
                    "invalid_llm_output",
                    format!("model output does not match response_schema: {message}"),
                    false,
                    0,
                )
            })?;
        }
        Ok(StepExecution {
            output: recipe_output_value(step, &parsed),
            artifacts: Vec::new(),
            stop_error: None,
        })
    }

    fn exec_sandbox(&self, step: &Step, ctx: &StepContext) -> Result<StepExecution, RunnerError> {
        ctx.budget.check_deadline()?;
        let result = ctx.sandbox.run(
            &step.command,
            &step.working_dir,
            Duration::from_secs(step.timeout_sec),
            &step.env_allowlist,
            &[],
        )?;
        let log = format!(
            "stdout:\n{}\nstderr:\n{}\nexit_code: {}\ntimed_out: {}\n",
            result.stdout, result.stderr, result.exit_code, result.timed_out
        );
        let artifact = ctx.artifacts.save(
            &format!("{}.log", step.name),
            &step.name,
            "text/plain",
            log.as_bytes(),
        )?;
        let full = json!({
            "exit_code": result.exit_code,
            "stdout": result.stdout,
            "stderr": result.stderr,
            "timed_out": result.timed_out,
            "duration_ms": result.duration_ms,
            "passed": result.exit_code == 0 && !result.timed_out,
            "log_artifact": artifact.artifact_id,
            "stdout_hash": sha256_hex(result.stdout.as_bytes()),
        });
        Ok(StepExecution {
            output: recipe_output_value(step, &full),
            artifacts: vec![artifact],
            stop_error: None,
        })
    }

    fn exec_verify(&self, step: &Step, ctx: &StepContext) -> Result<StepExecution, RunnerError> {
        ctx.budget.check_deadline()?;
        ctx.sandbox.sandbox.ensure_writable()?;
        let files_value = ctx
            .step_input
            .get("files")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let mut candidates: Vec<(String, String)> = Vec::new();
        for item in &files_value {
            let path = item
                .get("path")
                .and_then(Value::as_str)
                .ok_or_else(|| RunnerError::invalid_step_output("candidate file lacks path"))?;
            let content = item
                .get("content")
                .and_then(Value::as_str)
                .ok_or_else(|| RunnerError::invalid_step_output("candidate file lacks content"))?;
            candidates.push((path.to_string(), content.to_string()));
        }
        let paths: Vec<String> = candidates.iter().map(|(path, _)| path.clone()).collect();
        ctx.policy.check_paths(&step.allow_paths, &paths)?;
        let mut actions = Vec::new();
        for (path, content) in &candidates {
            let existed = ctx.sandbox.exists(path);
            ctx.sandbox.write_file(path, content)?;
            actions.push(json!({
                "action": if existed { "update" } else { "create" },
                "file_path": path,
                "content": content,
            }));
        }
        let check_name = step.check_name.clone().unwrap_or_default();
        if step.builtin.as_deref() == Some("docs_check") {
            let problems = docs_check_problems(&candidates);
            let passed = problems.is_empty();
            let stdout = if passed {
                "docs ok\n".to_string()
            } else {
                format!("{}\n", problems.join("\n"))
            };
            let log = format!(
                "check: {}\nstdout:\n{}\nstderr:\n\nexit_code: {}\ntimed_out: false\n",
                check_name,
                stdout,
                if passed { 0 } else { 1 }
            );
            let artifact = ctx.artifacts.save(
                &format!("{}.log", step.name),
                &step.name,
                "text/plain",
                log.as_bytes(),
            )?;
            let full = json!({
                "passed": passed,
                "check_name": check_name,
                "exit_code": if passed { 0 } else { 1 },
                "log_artifact": artifact.artifact_id.clone(),
                "candidate_actions": actions,
                "files": files_value,
                "summary": ctx.step_input.get("summary").cloned().unwrap_or(Value::Null),
                "base_sha": ctx.step_input.get("base_sha").cloned().unwrap_or(Value::Null),
                "effectiveness": Value::Null,
                "log_hash": sha256_hex(log.as_bytes()),
                "builtin": "docs_check"
            });
            let output = recipe_output_value(step, &full);
            let stop_error = if passed {
                None
            } else {
                Some(RunnerError::verification_failed(format!(
                    "builtin docs_check failed: {}",
                    problems.join("; ")
                )))
            };
            return Ok(StepExecution {
                output,
                artifacts: vec![artifact],
                stop_error,
            });
        }
        let command_timeout = Duration::from_secs(step.timeout_sec);
        let verify_env: Vec<(String, String)> = step
            .env
            .iter()
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect();
        let result = ctx.sandbox.run(
            &step.command,
            &step.working_dir,
            command_timeout,
            &[],
            &verify_env,
        )?;
        let pristine_variant = format!(
            "check: {check_name}\nstdout:\n{}\nstderr:\n{}\nexit_code: {}\ntimed_out: {}\n",
            result.stdout, result.stderr, result.exit_code, result.timed_out
        );
        let mut log = pristine_variant;
        let pristine_passed = result.exit_code == 0 && !result.timed_out;
        let mut effectiveness: Value = Value::Null;
        let mut passed = pristine_passed;
        let mut stop_error: Option<RunnerError> = None;
        if !pristine_passed {
            stop_error = Some(RunnerError::verification_failed(format!(
                "verification check {check_name} failed with exit code {}: {}",
                result.exit_code,
                output_snippet(&result.stdout, &result.stderr)
            )));
        } else if let (Some(source), Some(broken_content)) =
            (&step.broken_source, &step.broken_content)
        {
            let original = ctx.sandbox.read_file(source).map_err(|_| {
                RunnerError::verification_failed(format!(
                    "effectiveness check cannot read {source} from workspace"
                ))
            })?;
            ctx.sandbox.write_file(source, broken_content)?;
            let broken_result = ctx.sandbox.run(
                &step.command,
                &step.working_dir,
                command_timeout,
                &[],
                &verify_env,
            );
            ctx.sandbox.write_file(source, &original)?;
            let broken = broken_result?;
            let broken_passed = broken.exit_code == 0 && !broken.timed_out;
            let effective = !broken_passed;
            log.push_str(&format!(
                "effectiveness check: broken_source={source}\nstdout:\n{}\nstderr:\n{}\nexit_code: {}\ntimed_out: {}\neffective: {}\n",
                broken.stdout, broken.stderr, broken.exit_code, broken.timed_out, effective
            ));
            effectiveness = json!({
                "broken_source": source,
                "broken_exit_code": broken.exit_code,
                "broken_timed_out": broken.timed_out,
                "broken_passed": broken_passed,
                "effective": effective,
                "skipped": false,
            });
            passed = effective;
            if !effective {
                stop_error = Some(RunnerError::new(
                    "tests_not_effective",
                    format!(
                        "generated tests passed on broken copy of {source} (exit code 0): {}",
                        output_snippet(&broken.stdout, &broken.stderr)
                    ),
                    false,
                    0,
                ));
            }
        }
        if effectiveness.is_null() {
            if let Some(source) = &step.broken_source {
                effectiveness = json!({
                    "broken_source": source,
                    "effective": false,
                    "skipped": true,
                });
            }
        }
        let artifact = ctx.artifacts.save(
            &format!("{}.log", step.name),
            &step.name,
            "text/plain",
            log.as_bytes(),
        )?;
        let full = json!({
            "passed": passed,
            "check_name": check_name,
            "exit_code": result.exit_code,
            "log_artifact": artifact.artifact_id,
            "candidate_actions": actions,
            "files": files_value,
            "summary": ctx.step_input.get("summary").cloned().unwrap_or(Value::Null),
            "base_sha": ctx.step_input.get("base_sha").cloned().unwrap_or(Value::Null),
            "effectiveness": effectiveness,
            "log_hash": sha256_hex(log.as_bytes()),
        });
        let output = recipe_output_value(step, &full);
        Ok(StepExecution {
            output,
            artifacts: vec![artifact],
            stop_error,
        })
    }

    fn exec_pi(&self, step: &Step, ctx: &StepContext) -> Result<StepExecution, RunnerError> {
        let Some(binary) = &ctx.pi_binary else {
            return Err(RunnerError::pi_unavailable(
                "recipe image does not contain Pi/Node",
            ));
        };
        let prompt = ctx.resolve_placeholders(step.prompt.as_deref().unwrap_or(""));
        let schema = step
            .response_schema
            .as_ref()
            .ok_or_else(|| RunnerError::invalid_recipe("pi step requires response_schema"))?;
        ctx.budget.check_deadline()?;
        let remaining = ctx.budget.remaining_deadline();
        if remaining.is_zero() {
            return Err(RunnerError::new(
                "deadline_exceeded",
                "recipe budget deadline exceeded before Pi RPC",
                false,
                0,
            ));
        }
        let timeout = Duration::from_secs(step.timeout_sec).min(remaining);
        let result = pi::run_pi(
            binary,
            &ctx.model,
            &ctx.budget,
            &prompt,
            &step.tools,
            schema,
            timeout,
            &ctx.llm,
            &ctx.sandbox.sandbox,
        );
        let outcome = match result {
            Ok(outcome) => {
                self.telemetry
                    .incr("runner_pi_rpc_total{outcome=\"success\"}");
                outcome
            }
            Err(err) => {
                self.telemetry
                    .incr("runner_pi_rpc_total{outcome=\"error\"}");
                return Err(err);
            }
        };
        let filtered = recipe_output_value(step, &outcome.output);
        Ok(StepExecution {
            output: filtered,
            artifacts: Vec::new(),
            stop_error: None,
        })
    }

    fn check_gate(&self, step: &Step, ctx: &StepContext) -> Result<(), RunnerError> {
        let verify_steps: Vec<&Step> = ctx
            .recipe
            .steps
            .iter()
            .filter(|candidate| candidate.kind == "verify" && candidate.seq < step.seq)
            .collect();
        if verify_steps.is_empty() {
            return Err(RunnerError::verification_failed(
                "mutation has no preceding verify step",
            ));
        }
        let passed = verify_steps.iter().any(|verify| {
            ctx.prior_outputs
                .get(&verify.name)
                .and_then(|output| output.get("passed"))
                .and_then(Value::as_bool)
                == Some(true)
        });
        if !passed {
            return Err(RunnerError::verification_failed(
                "verification step has not passed; mutation blocked",
            ));
        }
        Ok(())
    }

    fn base_sha_of(&self, ctx: &StepContext) -> Option<String> {
        for output in ctx.prior_outputs.values() {
            if let Some(sha) = output.get("base_sha").and_then(Value::as_str) {
                return Some(sha.to_string());
            }
        }
        None
    }

    fn recheck_stale_base(
        &self,
        step: &Step,
        ctx: &StepContext,
        input: &Value,
    ) -> Result<(), RunnerError> {
        let Some(base_sha) = self.base_sha_of(ctx) else {
            return Ok(());
        };
        let operation = step.operation.clone().unwrap_or_default();
        if !operation.starts_with("gitlab.") {
            return Ok(());
        }
        let Some(project_id) = ctx
            .job
            .target
            .get("key")
            .and_then(Value::as_str)
            .and_then(|s| s.parse::<i64>().ok())
        else {
            return Ok(());
        };
        let branch = input
            .get("target_branch")
            .and_then(Value::as_str)
            .or_else(|| input.get("start_branch").and_then(Value::as_str))
            .unwrap_or("main")
            .to_string();
        let branch_value = ctx.connectors.read(
            "gitlab.get_branch",
            &json!({"project_id": project_id, "branch": branch}),
        )?;
        let current_sha = branch_value
            .get("sha")
            .and_then(Value::as_str)
            .unwrap_or("");
        if current_sha != base_sha {
            return Err(RunnerError::stale_base(format!(
                "target branch {branch} moved from {base_sha} to {current_sha}"
            )));
        }
        Ok(())
    }

    fn rerun_verify_for_merge(&self, step: &Step, ctx: &StepContext) -> Result<(), RunnerError> {
        let verify_step = ctx
            .recipe
            .steps
            .iter()
            .find(|candidate| candidate.kind == "verify" && candidate.seq < step.seq);
        let Some(verify_step) = verify_step else {
            return Ok(());
        };
        let Some(verify_output) = ctx.prior_outputs.get(&verify_step.name) else {
            return Err(RunnerError::checks_failed(
                "verify step output missing before merge",
            ));
        };
        if verify_output.get("passed").and_then(Value::as_bool) != Some(true) {
            return Err(RunnerError::checks_failed(
                "verify step did not pass before merge",
            ));
        }
        ctx.sandbox.sandbox.ensure_writable()?;
        if let Some(files) = verify_output.get("files").and_then(Value::as_array) {
            for file in files {
                if let (Some(path), Some(content)) = (
                    file.get("path").and_then(Value::as_str),
                    file.get("content").and_then(Value::as_str),
                ) {
                    ctx.sandbox.write_file(path, content)?;
                }
            }
        }
        if verify_step.builtin.as_deref() == Some("docs_check") {
            let pairs: Vec<(String, String)> = verify_output
                .get("files")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|file| {
                    Some((
                        file.get("path")?.as_str()?.to_string(),
                        file.get("content")?.as_str()?.to_string(),
                    ))
                })
                .collect();
            let problems = docs_check_problems(&pairs);
            if !problems.is_empty() {
                return Err(RunnerError::checks_failed(format!(
                    "required check {} failed before merge: {}",
                    verify_step.check_name.clone().unwrap_or_default(),
                    problems.join("; ")
                )));
            }
            return Ok(());
        }
        let verify_env: Vec<(String, String)> = verify_step
            .env
            .iter()
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect();
        let result = ctx.sandbox.run(
            &verify_step.command,
            &verify_step.working_dir,
            Duration::from_secs(verify_step.timeout_sec),
            &[],
            &verify_env,
        )?;
        if result.exit_code != 0 || result.timed_out {
            return Err(RunnerError::checks_failed(format!(
                "required check {} failed before merge",
                verify_step.check_name.clone().unwrap_or_default()
            )));
        }
        Ok(())
    }

    fn exec_mutation(&self, step: &Step, ctx: &StepContext) -> Result<StepExecution, RunnerError> {
        ctx.budget.check_deadline()?;
        self.check_gate(step, ctx)?;
        let operation = step
            .operation
            .clone()
            .ok_or_else(|| RunnerError::invalid_recipe("mutation step lacks operation"))?;
        let is_merge = operation.ends_with(".merge_merge_request") || operation.ends_with(".merge");
        if is_merge && !ctx.recipe.auto_merge {
            return Err(RunnerError::new(
                "awaiting_review",
                "auto_merge is disabled; merge request awaits human review",
                false,
                0,
            ));
        }
        let mut input = Map::new();
        for (key, template) in &step.input_mapping {
            input.insert(key.clone(), ctx.resolve_value(template));
        }
        let input = Value::Object(input);
        self.recheck_stale_base(step, ctx, &input)?;
        if is_merge {
            self.rerun_verify_for_merge(step, ctx)?;
        }
        let template = step.idempotency_template.clone().ok_or_else(|| {
            RunnerError::invalid_recipe("mutation step lacks idempotency_template")
        })?;
        let target_key = ctx
            .job
            .target
            .get("key")
            .and_then(Value::as_str)
            .unwrap_or("");
        let key = template
            .replace("{input_hash}", &ctx.job_input_hash)
            .replace(
                "{input_hash8}",
                &ctx.job_input_hash[..8.min(ctx.job_input_hash.len())],
            )
            .replace("{target_key}", target_key)
            .replace("{recipe}", &ctx.recipe.name);
        let expected_prefix = format!("{}:{}:{}:", ctx.recipe.name, target_key, ctx.job_input_hash);
        if !key.starts_with(&expected_prefix)
            || key.len() <= expected_prefix.len()
            || key.len() > 200
            || !key.is_ascii()
            || key.chars().any(|c| c.is_whitespace())
        {
            return Err(RunnerError::new(
                "invalid_action_key",
                format!("action key {key} must be <recipe>:<target.key>:<input_hash>:<purpose>"),
                false,
                0,
            ));
        }
        let reply: ConnectorReply = ctx.connectors.mutate(&operation, &input, &key)?;
        let _ = reply.replayed;
        Ok(StepExecution {
            output: recipe_output_value(step, &reply.data),
            artifacts: Vec::new(),
            stop_error: None,
        })
    }
}

fn resolve_read_input(
    mapping: &Map<String, Value>,
    ctx: &StepContext,
    vars: &BTreeMap<String, Value>,
) -> Value {
    let mut input = Map::new();
    for (key, value) in mapping {
        let resolved = match value {
            Value::String(text) => {
                if let Some(name) = text.strip_prefix('$') {
                    if let Some(found) = vars.get(name) {
                        found.clone()
                    } else if let Some(field) = name.strip_prefix("target.") {
                        let raw = ctx.job.target.get(field).cloned().unwrap_or(Value::Null);
                        if field == "key" {
                            if let Some(number) = raw.as_str().and_then(|s| s.parse::<i64>().ok()) {
                                json!(number)
                            } else {
                                raw
                            }
                        } else {
                            raw
                        }
                    } else {
                        value.clone()
                    }
                } else {
                    ctx.resolve_value(value)
                }
            }
            other => other.clone(),
        };
        input.insert(key.clone(), resolved);
    }
    Value::Object(input)
}

fn unwrap_read_data(data: Value) -> Value {
    if let Some(obj) = data.as_object() {
        if obj.contains_key("items") && obj.len() <= 2 {
            if let Some(items) = obj.get("items") {
                return items.clone();
            }
        }
    }
    data
}

fn docs_check_problems(files: &[(String, String)]) -> Vec<String> {
    let mut problems = Vec::new();
    if files.is_empty() {
        problems.push("no generated docs files".to_string());
    }
    for (path, content) in files {
        if content.trim().is_empty() {
            problems.push(format!("{path}: empty content"));
            continue;
        }
        if content.len() < 20 {
            problems.push(format!("{path}: content is too short"));
        }
        if !content.trim_start().starts_with("# ") {
            problems.push(format!("{path}: missing markdown heading"));
        }
    }
    problems
}

fn output_snippet(stdout: &str, stderr: &str) -> String {
    let combined = if stdout.trim().is_empty() {
        stderr.trim().to_string()
    } else if stderr.trim().is_empty() {
        stdout.trim().to_string()
    } else {
        format!("{}\n{}", stdout.trim(), stderr.trim())
    };
    let tail: String = combined
        .chars()
        .rev()
        .take(400)
        .collect::<String>()
        .chars()
        .rev()
        .collect();
    tail.replace('\n', " | ")
}

fn build_connector_read_output(
    step: &Step,
    ctx: &StepContext,
    results: &[(String, Value)],
) -> Result<Value, RunnerError> {
    let mut files: Vec<Value> = Vec::new();
    let mut seen_paths = std::collections::BTreeSet::new();
    let mut total_bytes = 0usize;
    for (_, value) in results {
        let mut items: Vec<&Value> = Vec::new();
        if let Some(array) = value.as_array() {
            for entry in array {
                if let Some(nested) = entry.get("files").and_then(Value::as_array) {
                    items.extend(nested);
                } else {
                    items.push(entry);
                }
            }
        } else if let Some(nested) = value.get("files").and_then(Value::as_array) {
            items.extend(nested);
        } else {
            items.push(value);
        }
        for item in items {
            let Some(file_path) = item
                .get("file_path")
                .or_else(|| item.get("path"))
                .and_then(Value::as_str)
            else {
                continue;
            };
            let Some(content) = item.get("content").and_then(Value::as_str) else {
                continue;
            };
            if file_path.starts_with('/')
                || file_path
                    .split('/')
                    .any(|part| part == ".." || part.is_empty())
            {
                return Err(RunnerError::new(
                    "snapshot_path_invalid",
                    format!("snapshot path {file_path} is unsafe"),
                    false,
                    0,
                ));
            }
            if seen_paths.insert(file_path.to_string()) {
                total_bytes = total_bytes.saturating_add(content.len());
                if files.len() >= 512 || total_bytes > 2 * 1024 * 1024 {
                    return Err(RunnerError::new(
                        "snapshot_too_large",
                        "snapshot exceeds 512 files or 2 MiB",
                        false,
                        0,
                    ));
                }
                files.push(json!({
                    "path": file_path,
                    "content": content,
                    "last_commit_id": item.get("last_commit_id").cloned().unwrap_or(Value::Null),
                    "ref": item.get("ref").cloned().unwrap_or(Value::Null),
                }));
            }
        }
    }
    let file_pairs: Vec<(String, String)> = files
        .iter()
        .filter_map(|f| {
            Some((
                f.get("path")?.as_str()?.to_string(),
                f.get("content")?.as_str()?.to_string(),
            ))
        })
        .collect();
    let mut output = Map::new();
    if let Some(props) = step.output_properties() {
        for prop in props.keys() {
            let value = match prop.as_str() {
                "files" => Some(Value::Array(files.clone())),
                "existing_docs" => {
                    let mut docs = Map::new();
                    for (path, content) in &file_pairs {
                        if matches_any(&ctx.recipe.input_version.output_paths, path) {
                            docs.insert(path.clone(), json!(content));
                        }
                    }
                    Some(Value::Object(docs))
                }
                "base_sha" => results.iter().find_map(|(_, value)| {
                    value
                        .get("base_sha")
                        .or_else(|| value.get("sha"))
                        .and_then(Value::as_str)
                        .map(|s| json!(s))
                }),
                "input_version" => Some(json!(ctx.job.input_version.clone())),
                "project" | "repository" | "repo" => results.iter().find_map(|(_, value)| {
                    if value.get("path_with_namespace").is_some()
                        || value.get("default_branch").is_some()
                    {
                        Some(value.clone())
                    } else {
                        None
                    }
                }),
                "branch" => results.iter().find_map(|(_, value)| {
                    if value.get("sha").is_some() && value.get("name").is_some() {
                        Some(value.clone())
                    } else {
                        None
                    }
                }),
                "tasks" | "issues" | "findings" | "documents" | "pages" => {
                    results.iter().find_map(|(_, value)| {
                        if value.is_array() {
                            Some(value.clone())
                        } else {
                            None
                        }
                    })
                }
                "project_id" => ctx
                    .job
                    .target
                    .get("key")
                    .and_then(Value::as_str)
                    .and_then(|s| s.parse::<i64>().ok())
                    .map(|n| json!(n)),
                "target" => Some(ctx.job.target.clone()),
                "service" => ctx.job.target.get("service").cloned(),
                "results" => Some(
                    results
                        .iter()
                        .map(|(op, data)| json!({"operation": op, "data": data}))
                        .collect::<Vec<_>>()
                        .into(),
                ),
                other => {
                    if let Some(value) = ctx.step_input.get(other) {
                        Some(value.clone())
                    } else {
                        results
                            .iter()
                            .find_map(|(_, data)| data.get(other).filter(|v| !v.is_null()).cloned())
                    }
                }
            };
            if let Some(value) = value {
                output.insert(prop.clone(), value);
            }
        }
    } else {
        output.insert(
            "results".into(),
            results
                .iter()
                .map(|(op, data)| json!({"operation": op, "data": data}))
                .collect::<Vec<_>>()
                .into(),
        );
    }
    Ok(Value::Object(output))
}

#[allow(dead_code)]
fn connector_read_target(target: &Value) -> Value {
    json!({"type": target.get("type").cloned().unwrap_or(Value::Null), "key": target.get("key").cloned().unwrap_or(Value::Null)})
}

#[allow(dead_code)]
fn target_key_text(target: &Value) -> String {
    format!(
        "{}:{}",
        scalar_text(target.get("type").unwrap_or(&Value::Null)),
        scalar_text(target.get("key").unwrap_or(&Value::Null))
    )
}
