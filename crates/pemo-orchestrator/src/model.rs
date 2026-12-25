use chrono::{DateTime, Utc};
use pemo_core::ApiError;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap};
use std::ops::Add;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Budget {
    pub max_turns: u64,
    pub max_tokens: u64,
    pub max_cost_usd: f64,
    pub deadline_sec: u64,
}

impl Default for Budget {
    fn default() -> Self {
        Self {
            max_turns: 12,
            max_tokens: 200_000,
            max_cost_usd: 2.0,
            deadline_sec: 900,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Usage {
    pub turns: u64,
    pub tokens: u64,
    pub cost_usd: f64,
}

impl Usage {
    pub fn from_value(value: &Value) -> Self {
        Self {
            turns: value.get("turns").and_then(Value::as_u64).unwrap_or(0),
            tokens: value.get("tokens").and_then(Value::as_u64).unwrap_or(0),
            cost_usd: value.get("cost_usd").and_then(Value::as_f64).unwrap_or(0.0),
        }
    }

    pub fn to_value(self) -> Value {
        json!({"turns": self.turns, "tokens": self.tokens, "cost_usd": self.cost_usd})
    }
}

#[derive(Clone, Debug)]
pub struct Job {
    pub id: uuid::Uuid,
    pub recipe: String,
    pub target_type: String,
    pub target_key: String,
    pub target: Value,
    pub input_version: String,
    pub observed_at: DateTime<Utc>,
    pub source: String,
    pub status: String,
    pub attempt: i32,
    pub max_attempts: i32,
    pub image: String,
    pub limits: Value,
    pub budget: Value,
    pub usage: Value,
    pub trace_id: String,
    pub executor: String,
    pub lease_owner: Option<String>,
    pub lease_expires_at: Option<DateTime<Utc>>,
    pub heartbeat_at: Option<DateTime<Utc>>,
    pub next_attempt_at: Option<DateTime<Utc>>,
    pub pod_ref: Option<String>,
    pub error: Option<Value>,
    pub created_at: DateTime<Utc>,
    pub started_at: Option<DateTime<Utc>>,
    pub finished_at: Option<DateTime<Utc>>,
    pub deadline_at: DateTime<Utc>,
    pub ttl_seconds: i32,
    pub cleaned_at: Option<DateTime<Utc>>,
}

impl Job {
    pub fn budget_struct(&self) -> Budget {
        serde_json::from_value(self.budget.clone()).unwrap_or_default()
    }

    pub fn summary_json(&self) -> Value {
        json!({
            "id": self.id,
            "recipe": self.recipe,
            "target": self.target,
            "target_key": self.target_key,
            "input_version": self.input_version,
            "status": self.status,
            "attempt": self.attempt,
            "max_attempts": self.max_attempts,
            "image": self.image,
            "limits": self.limits,
            "budget": self.budget,
            "usage": self.usage,
            "trace_id": self.trace_id,
            "executor": self.executor,
            "error": self.error,
            "created_at": self.created_at,
            "started_at": self.started_at,
            "finished_at": self.finished_at,
            "deadline_at": self.deadline_at,
            "cleaned_at": self.cleaned_at
        })
    }
}

#[derive(Clone, Debug)]
pub struct Step {
    pub job_id: uuid::Uuid,
    pub seq: i32,
    pub name: String,
    pub input_hash: String,
    pub output: Value,
    pub output_hash: String,
    pub usage: Value,
    pub artifact_refs: Value,
    pub created_at: DateTime<Utc>,
}

impl Step {
    pub fn to_json(&self) -> Value {
        json!({
            "name": self.name,
            "seq": self.seq,
            "input_hash": self.input_hash,
            "output": self.output,
            "output_hash": self.output_hash,
            "usage": self.usage,
            "artifact_refs": self.artifact_refs,
            "created_at": self.created_at
        })
    }
}

pub struct RecipeSpec {
    pub image: &'static str,
    pub target_type: &'static str,
    pub target_key: &'static str,
    pub target_key_any: bool,
    pub expected_fields: &'static [(&'static str, &'static str)],
    pub optional_fields: &'static [(&'static str, &'static str)],
    pub default_limits: &'static str,
}

pub fn recipe_specs() -> HashMap<&'static str, RecipeSpec> {
    let mut map = HashMap::new();
    map.insert(
        "llm-docs",
        RecipeSpec {
            image: "pemo/runner-llm-docs:dev",
            target_type: "repository",
            target_key: "101",
            target_key_any: false,
            expected_fields: &[("service", "orders-service")],
            optional_fields: &[],
            default_limits: r#"{"cpu":"1","memory":"2Gi"}"#,
        },
    );
    map.insert(
        "unit-tests",
        RecipeSpec {
            image: "pemo/runner-unit-tests:dev",
            target_type: "repository",
            target_key: "101",
            target_key_any: false,
            expected_fields: &[("service", "orders-service")],
            optional_fields: &[],
            default_limits: r#"{"cpu":"1","memory":"2Gi"}"#,
        },
    );
    map.insert(
        "java-fix",
        RecipeSpec {
            image: "pemo/runner-java-fix:dev",
            target_type: "repository",
            target_key: "102",
            target_key_any: false,
            expected_fields: &[("service", "payments-api")],
            optional_fields: &[],
            default_limits: r#"{"cpu":"1","memory":"2Gi"}"#,
        },
    );
    map.insert(
        "jira-backlog",
        RecipeSpec {
            image: "pemo/runner-java-fix:dev",
            target_type: "repository",
            target_key: "102",
            target_key_any: false,
            expected_fields: &[("service", "payments-api"), ("jira_project", "PAY")],
            optional_fields: &[],
            default_limits: r#"{"cpu":"1","memory":"2Gi"}"#,
        },
    );
    map.insert(
        "confluence-rag",
        RecipeSpec {
            image: "pemo/runner-rag:dev",
            target_type: "space",
            target_key: "DOCS",
            target_key_any: false,
            expected_fields: &[],
            optional_fields: &[],
            default_limits: r#"{"cpu":"1","memory":"2Gi"}"#,
        },
    );
    for (recipe, image) in [
        ("llm-docs-java-real", "pemo/runner-llm-docs-java:dev"),
        ("unit-tests-java", "pemo/runner-unit-tests-java:dev"),
        ("llm-docs-python", "pemo/runner-llm-docs-python:dev"),
        ("llm-docs-java", "pemo/runner-llm-docs-java:dev"),
        ("llm-docs-js-ts", "pemo/runner-llm-docs-js-ts:dev"),
        ("llm-docs-rust", "pemo/runner-llm-docs-rust:dev"),
        ("llm-docs-go", "pemo/runner-llm-docs-go:dev"),
        ("llm-docs-ruby", "pemo/runner-llm-docs-ruby:dev"),
    ] {
        map.insert(
            recipe,
            RecipeSpec {
                image,
                target_type: "repository",
                target_key: "101",
                target_key_any: true,
                expected_fields: &[("service", "*")],
                optional_fields: &[("language", "*")],
                default_limits: r#"{"cpu":"1","memory":"2Gi"}"#,
            },
        );
    }
    map
}

pub struct CreateJobRequest {
    pub recipe: String,
    pub target_type: String,
    pub target_key: String,
    pub target: Value,
    pub input_version: String,
    pub observed_at: DateTime<Utc>,
    pub source: String,
    pub image: String,
    pub limits: Value,
    pub budget: Budget,
    pub trace_id: String,
}

fn reject_unknown(
    obj: &serde_json::Map<String, Value>,
    allowed: &[&str],
    what: &str,
) -> Result<(), ApiError> {
    for key in obj.keys() {
        if !allowed.contains(&key.as_str()) {
            return Err(ApiError::invalid(&format!("{what}: unknown field {key}")));
        }
    }
    Ok(())
}

pub fn parse_create_request(
    value: &Value,
    specs: &HashMap<&'static str, RecipeSpec>,
) -> Result<CreateJobRequest, ApiError> {
    let obj = value
        .as_object()
        .ok_or_else(|| ApiError::invalid("body must be an object"))?;
    reject_unknown(
        obj,
        &[
            "recipe",
            "target",
            "input_version",
            "observed_at",
            "source",
            "image",
            "limits",
            "budget",
            "trace_id",
        ],
        "trigger",
    )?;
    let recipe = obj
        .get("recipe")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| ApiError::invalid("recipe is required"))?
        .to_string();
    let spec = specs
        .get(recipe.as_str())
        .ok_or_else(|| ApiError::new(422, "unknown_recipe", "unknown recipe", false, 0))?;
    let target = obj
        .get("target")
        .and_then(Value::as_object)
        .ok_or_else(|| ApiError::invalid("target object is required"))?;
    let target_type = target
        .get("type")
        .and_then(Value::as_str)
        .ok_or_else(|| ApiError::invalid("target.type is required"))?
        .to_string();
    let key = target
        .get("key")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| ApiError::invalid("target.key is required"))?
        .to_string();
    if target_type != spec.target_type || (!spec.target_key_any && key != spec.target_key) {
        return Err(ApiError::new(
            422,
            "unexpected_target",
            "target is not allowed for recipe",
            false,
            0,
        ));
    }
    let mut allowed_fields = vec!["type", "key"];
    let mut expected: BTreeMap<&str, &str> = BTreeMap::new();
    for (field, expected_value) in spec.expected_fields {
        allowed_fields.push(field);
        expected.insert(field, expected_value);
    }
    for (field, expected_value) in spec.optional_fields {
        allowed_fields.push(field);
        expected.insert(field, expected_value);
    }
    for (field, field_value) in target {
        if !allowed_fields.contains(&field.as_str()) {
            return Err(ApiError::new(
                422,
                "unexpected_target",
                "unexpected target field",
                false,
                0,
            ));
        }
        if let Some(expected_value) = expected.get(field.as_str()) {
            if *expected_value != "*" && field_value.as_str() != Some(*expected_value) {
                return Err(ApiError::new(
                    422,
                    "unexpected_target",
                    "target scope mismatch",
                    false,
                    0,
                ));
            }
        }
    }
    for (field, _) in spec.expected_fields {
        if target.get(*field).and_then(Value::as_str).is_none() {
            return Err(ApiError::new(
                422,
                "unexpected_target",
                &format!("target.{field} is required"),
                false,
                0,
            ));
        }
    }
    let input_version = obj
        .get("input_version")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty() && s.len() <= 200)
        .ok_or_else(|| ApiError::invalid("input_version is required and <= 200 chars"))?
        .to_string();
    let observed_at = match obj.get("observed_at") {
        None | Some(Value::Null) => Utc::now(),
        Some(Value::String(s)) => DateTime::parse_from_rfc3339(s)
            .map_err(|_| ApiError::invalid("observed_at must be RFC3339"))?
            .with_timezone(&Utc),
        _ => return Err(ApiError::invalid("observed_at must be RFC3339 string")),
    };
    let source = obj
        .get("source")
        .and_then(Value::as_str)
        .ok_or_else(|| ApiError::invalid("source is required"))?
        .to_string();
    if !matches!(source.as_str(), "schedule" | "fact_event" | "manual") {
        return Err(ApiError::invalid(
            "source must be schedule, fact_event or manual",
        ));
    }
    let image = obj
        .get("image")
        .and_then(Value::as_str)
        .map(|s| s.to_string())
        .unwrap_or_else(|| spec.image.to_string());
    if image.is_empty() {
        return Err(ApiError::invalid("image must not be empty"));
    }
    let limits = match obj.get("limits") {
        None | Some(Value::Null) => serde_json::from_str(spec.default_limits).unwrap_or(json!({})),
        Some(value) => {
            let map = value
                .as_object()
                .ok_or_else(|| ApiError::invalid("limits must be an object"))?;
            reject_unknown(map, &["cpu", "memory"], "limits")?;
            let cpu = map
                .get("cpu")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty());
            let memory = map
                .get("memory")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty());
            if cpu.is_none() || memory.is_none() {
                return Err(ApiError::invalid(
                    "limits.cpu and limits.memory are required",
                ));
            }
            value.clone()
        }
    };
    let budget = match obj.get("budget") {
        None | Some(Value::Null) => Budget::default(),
        Some(value) => {
            let map = value
                .as_object()
                .ok_or_else(|| ApiError::invalid("budget must be an object"))?;
            reject_unknown(
                map,
                &["max_turns", "max_tokens", "max_cost_usd", "deadline_sec"],
                "budget",
            )?;
            let max_turns = map.get("max_turns").and_then(Value::as_u64).unwrap_or(0);
            let max_tokens = map.get("max_tokens").and_then(Value::as_u64).unwrap_or(0);
            let max_cost_usd = map
                .get("max_cost_usd")
                .and_then(Value::as_f64)
                .unwrap_or(-1.0);
            let deadline_sec = map.get("deadline_sec").and_then(Value::as_u64).unwrap_or(0);
            if max_turns == 0
                || max_tokens == 0
                || max_cost_usd < 0.0
                || deadline_sec == 0
                || deadline_sec > 86_400
            {
                return Err(ApiError::invalid("invalid budget values"));
            }
            Budget {
                max_turns,
                max_tokens,
                max_cost_usd,
                deadline_sec,
            }
        }
    };
    let trace_id = match obj.get("trace_id") {
        None | Some(Value::Null) => {
            let id = uuid::Uuid::new_v4();
            id.simple().to_string()
        }
        Some(Value::String(s)) if !s.is_empty() && s.len() <= 64 => s.clone(),
        _ => return Err(ApiError::invalid("trace_id must be a string <= 64 chars")),
    };
    let target_key = format!("{target_type}:{key}");
    Ok(CreateJobRequest {
        recipe,
        target_type,
        target_key,
        target: Value::Object(target.clone()),
        input_version,
        observed_at,
        source,
        image,
        limits,
        budget,
        trace_id,
    })
}

impl Add for Usage {
    type Output = Usage;

    fn add(self, other: Usage) -> Usage {
        Usage {
            turns: self.turns + other.turns,
            tokens: self.tokens + other.tokens,
            cost_usd: self.cost_usd + other.cost_usd,
        }
    }
}

pub fn backoff_ms(attempt: i32, schedule: &[u64]) -> u64 {
    if schedule.is_empty() {
        return 2000;
    }
    let idx = (attempt.max(1) as usize - 1).min(schedule.len() - 1);
    schedule[idx]
}

#[derive(Clone, Debug)]
pub struct ReconcileStats {
    pub deadlines_failed: u64,
    pub expired_leases: u64,
    pub retries_queued: u64,
    pub dispatched: u64,
    pub cleaned: u64,
}

impl ReconcileStats {
    pub fn to_json(&self) -> Value {
        json!({
            "deadlines_failed": self.deadlines_failed,
            "expired_leases": self.expired_leases,
            "retries_queued": self.retries_queued,
            "dispatched": self.dispatched,
            "cleaned": self.cleaned
        })
    }
}
