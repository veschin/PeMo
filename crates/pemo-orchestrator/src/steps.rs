use chrono::{DateTime, Utc};
use pemo_core::{canonical_hash, ApiError, Claims};
use serde_json::{json, Value};
use uuid::Uuid;

use crate::model::Usage;
use crate::service::Orchestrator;
use crate::store::{fetch_job, step_from_row};

struct StepRequest {
    name: String,
    seq: i32,
    input_hash: String,
    output: Value,
    output_hash: String,
    usage: Usage,
    artifact_refs: Vec<Value>,
}

fn parse_usage(value: Option<&Value>) -> Result<Usage, ApiError> {
    let Some(value) = value else {
        return Ok(Usage::default());
    };
    let obj = value
        .as_object()
        .ok_or_else(|| ApiError::invalid("usage must be an object"))?;
    for key in obj.keys() {
        if !["turns", "tokens", "cost_usd"].contains(&key.as_str()) {
            return Err(ApiError::invalid(&format!("unknown usage field {key}")));
        }
    }
    let turns = obj.get("turns").and_then(Value::as_u64).unwrap_or(0);
    let tokens = obj.get("tokens").and_then(Value::as_u64).unwrap_or(0);
    let cost_usd = obj.get("cost_usd").and_then(Value::as_f64).unwrap_or(0.0);
    if !cost_usd.is_finite() || cost_usd < 0.0 {
        return Err(ApiError::invalid("usage.cost_usd must be non-negative"));
    }
    Ok(Usage {
        turns,
        tokens,
        cost_usd,
    })
}

fn parse_step_request(body: &Value) -> Result<StepRequest, ApiError> {
    let obj = body
        .as_object()
        .ok_or_else(|| ApiError::invalid("body must be an object"))?;
    for key in obj.keys() {
        if ![
            "name",
            "seq",
            "input_hash",
            "output",
            "output_hash",
            "usage",
            "artifact_refs",
        ]
        .contains(&key.as_str())
        {
            return Err(ApiError::invalid(&format!("unknown field {key}")));
        }
    }
    let name = obj
        .get("name")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty() && s.len() <= 128)
        .ok_or_else(|| ApiError::invalid("name is required"))?
        .to_string();
    let seq = obj
        .get("seq")
        .and_then(Value::as_i64)
        .filter(|v| *v > 0 && *v <= i32::MAX as i64)
        .ok_or_else(|| ApiError::invalid("seq must be a positive integer"))? as i32;
    let input_hash = obj
        .get("input_hash")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty() && s.len() <= 128)
        .ok_or_else(|| ApiError::invalid("input_hash is required"))?
        .to_string();
    let output = obj
        .get("output")
        .cloned()
        .ok_or_else(|| ApiError::invalid("output is required"))?;
    let output_hash = match obj.get("output_hash") {
        Some(Value::String(s)) if !s.is_empty() => s.clone(),
        None | Some(Value::Null) => canonical_hash(&output),
        _ => return Err(ApiError::invalid("output_hash must be a string")),
    };
    let usage = parse_usage(obj.get("usage"))?;
    let artifact_refs = match obj.get("artifact_refs") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(items)) => {
            let mut refs = Vec::new();
            for item in items {
                let map = item
                    .as_object()
                    .ok_or_else(|| ApiError::invalid("artifact_refs entries must be objects"))?;
                for key in map.keys() {
                    if !["artifact_id", "sha256", "size_bytes"].contains(&key.as_str()) {
                        return Err(ApiError::invalid(&format!(
                            "unknown artifact ref field {key}"
                        )));
                    }
                }
                let artifact_id = map
                    .get("artifact_id")
                    .and_then(Value::as_str)
                    .filter(|s| Uuid::parse_str(s).is_ok())
                    .ok_or_else(|| ApiError::invalid("artifact_id must be a uuid"))?;
                let sha256 = map
                    .get("sha256")
                    .and_then(Value::as_str)
                    .filter(|s| s.len() == 64 && s.chars().all(|c| c.is_ascii_hexdigit()))
                    .ok_or_else(|| ApiError::invalid("sha256 must be 64 hex characters"))?;
                let size_bytes =
                    map.get("size_bytes")
                        .and_then(Value::as_u64)
                        .ok_or_else(|| {
                            ApiError::invalid("size_bytes must be a non-negative integer")
                        })?;
                refs.push(serde_json::json!({
                    "artifact_id": artifact_id,
                    "sha256": sha256.to_ascii_lowercase(),
                    "size_bytes": size_bytes
                }));
            }
            refs
        }
        Some(_) => return Err(ApiError::invalid("artifact_refs must be an array")),
    };
    Ok(StepRequest {
        name,
        seq,
        input_hash,
        output,
        output_hash,
        usage,
        artifact_refs,
    })
}

impl Orchestrator {
    pub fn save_step(
        &self,
        id: Uuid,
        claims: &Claims,
        body: &Value,
        now: DateTime<Utc>,
    ) -> Result<(u16, Value), ApiError> {
        let request = parse_step_request(body)?;
        let mut client = self.db();
        let mut tx = client.transaction().map_err(Self::log_db_error)?;
        let Some(mut job) = fetch_job(&mut tx, id, true).map_err(Self::log_db_error)? else {
            return Err(ApiError::not_found("job not found"));
        };
        if claims.job_id != job.id.to_string() {
            return Err(ApiError::forbidden("token belongs to another job"));
        }
        if matches!(job.status.as_str(), "succeeded" | "failed" | "cancelled") {
            return Err(ApiError::new(
                409,
                "job_terminal",
                "job is terminal",
                false,
                0,
            ));
        }
        if job.status != "running" {
            return Err(ApiError::new(
                409,
                "job_not_running",
                "job is not running",
                false,
                0,
            ));
        }
        if job.lease_owner.as_deref() != Some(claims.sub.as_str()) {
            return Err(ApiError::new(
                409,
                "lease_lost",
                "caller is not the lease owner",
                false,
                0,
            ));
        }
        if job.lease_expires_at.map(|e| e < now).unwrap_or(true) {
            return Err(ApiError::new(409, "lease_lost", "lease expired", false, 0));
        }
        if job.deadline_at <= now {
            let error = json!({"code":"deadline_exceeded","message":"job deadline reached","retryable":false,"retry_after_ms":0});
            tx.execute(
                "UPDATE core.jobs SET status='failed', finished_at=$2, lease_owner=NULL, lease_expires_at=NULL, error=$3 WHERE id=$1",
                &[&id, &now, &error],
            )
            .map_err(Self::log_db_error)?;
            tx.commit().map_err(Self::log_db_error)?;
            let _ = self.executor.deschedule(id, job.pod_ref.as_deref());
            return Err(ApiError::new(
                409,
                "deadline_exceeded",
                "job deadline reached",
                false,
                0,
            ));
        }
        if let Some(row) = tx
            .query_opt(
                "SELECT job_id, seq, name, input_hash, output, output_hash, usage, artifact_refs, created_at FROM core.job_steps WHERE job_id=$1 AND name=$2 FOR UPDATE",
                &[&id, &request.name],
            )
            .map_err(Self::log_db_error)?
        {
            let existing = step_from_row(&row);
            if existing.input_hash == request.input_hash && existing.output_hash == request.output_hash {
                tx.commit().map_err(Self::log_db_error)?;
                return Ok((
                    200,
                    json!({
                        "saved": true, "replayed": true,
                        "step": existing.to_json(), "usage": job.usage
                    }),
                ));
            }
            return Err(ApiError::conflict(
                "step_conflict",
                "step already exists with different input or output",
            ));
        }
        if tx
            .query_opt(
                "SELECT name FROM core.job_steps WHERE job_id=$1 AND seq=$2",
                &[&id, &request.seq],
            )
            .map_err(Self::log_db_error)?
            .is_some()
        {
            return Err(ApiError::conflict(
                "step_conflict",
                "step sequence is already used",
            ));
        }
        for artifact_ref in &request.artifact_refs {
            let artifact_id =
                Uuid::parse_str(artifact_ref["artifact_id"].as_str().unwrap_or_default())
                    .map_err(|_| ApiError::invalid("artifact_id must be a uuid"))?;
            let expected_sha = artifact_ref["sha256"].as_str().unwrap_or_default();
            let expected_size = artifact_ref["size_bytes"].as_u64().unwrap_or(0) as i64;
            let row = tx
                .query_opt(
                    "SELECT sha256, size_bytes FROM core.artifacts WHERE id=$1 AND job_id=$2 AND expires_at > $3",
                    &[&artifact_id, &id, &now],
                )
                .map_err(Self::log_db_error)?;
            let Some(row) = row else {
                return Err(ApiError::new(
                    404,
                    "artifact_mismatch",
                    "artifact reference is missing or expired",
                    false,
                    0,
                ));
            };
            let stored_sha: String = row.get("sha256");
            let stored_size: i64 = row.get::<_, i32>("size_bytes") as i64;
            if stored_sha != expected_sha || stored_size != expected_size {
                return Err(ApiError::new(
                    422,
                    "artifact_mismatch",
                    "artifact hash or size does not match reference",
                    false,
                    0,
                ));
            }
        }
        let budget = job.budget_struct();
        let current_usage = Usage::from_value(&job.usage);
        let new_usage = current_usage + request.usage;
        if new_usage.turns > budget.max_turns
            || new_usage.tokens > budget.max_tokens
            || new_usage.cost_usd > budget.max_cost_usd + 1e-9
        {
            let error = json!({"code":"budget_exceeded","message":"job budget exceeded","retryable":false,"retry_after_ms":0});
            tx.execute(
                "UPDATE core.jobs SET status='failed', finished_at=$2, lease_owner=NULL, lease_expires_at=NULL, error=$3 WHERE id=$1",
                &[&id, &now, &error],
            )
            .map_err(Self::log_db_error)?;
            tx.commit().map_err(Self::log_db_error)?;
            let _ = self.executor.deschedule(id, job.pod_ref.as_deref());
            return Err(ApiError::new(
                422,
                "budget_exceeded",
                "job budget exceeded",
                false,
                0,
            ));
        }
        let row = tx
            .query_one(
                "INSERT INTO core.job_steps (job_id, seq, name, input_hash, output, output_hash, usage, artifact_refs) VALUES ($1,$2,$3,$4,$5,$6,$7,$8) RETURNING job_id, seq, name, input_hash, output, output_hash, usage, artifact_refs, created_at",
                &[
                    &id,
                    &request.seq,
                    &request.name,
                    &request.input_hash,
                    &request.output,
                    &request.output_hash,
                    &serde_json::to_value(request.usage).unwrap_or_else(|_| json!({})),
                    &Value::Array(request.artifact_refs.clone()),
                ],
            )
            .map_err(Self::log_db_error)?;
        let step = step_from_row(&row);
        job.usage = new_usage.to_value();
        tx.execute(
            "UPDATE core.jobs SET usage=$2 WHERE id=$1",
            &[&id, &job.usage],
        )
        .map_err(Self::log_db_error)?;
        tx.commit().map_err(Self::log_db_error)?;
        Ok((
            201,
            json!({
                "saved": true, "replayed": false,
                "step": step.to_json(), "usage": job.usage
            }),
        ))
    }
}
