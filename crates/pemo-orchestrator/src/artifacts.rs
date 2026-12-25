use base64::Engine as _;
use chrono::{DateTime, Duration, Utc};
use pemo_core::{sha256_hex, ApiError, Claims};
use serde_json::{json, Value};
use uuid::Uuid;

use crate::service::Orchestrator;
use crate::store::fetch_job;

const MAX_ARTIFACT_BYTES: usize = 1_048_576;
const MAX_JOB_ARTIFACT_BYTES: i64 = 16 * 1024 * 1024;

impl Orchestrator {
    pub fn save_artifact(
        &self,
        id: Uuid,
        claims: &Claims,
        body: &Value,
        now: DateTime<Utc>,
    ) -> Result<(u16, Value), ApiError> {
        let obj = body
            .as_object()
            .ok_or_else(|| ApiError::invalid("body must be an object"))?;
        for key in obj.keys() {
            if ![
                "name",
                "step_name",
                "content_type",
                "content_base64",
                "size_bytes",
                "sha256",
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
            .ok_or_else(|| ApiError::invalid("name is required"))?;
        let step_name = match obj.get("step_name") {
            None | Some(Value::Null) => None,
            Some(Value::String(s)) if s.len() <= 128 => Some(s.clone()),
            Some(_) => return Err(ApiError::invalid("step_name must be a string")),
        };
        let content_type = match obj.get("content_type") {
            None | Some(Value::Null) => "application/octet-stream".to_string(),
            Some(Value::String(s)) if !s.is_empty() && s.len() <= 128 => s.clone(),
            Some(_) => return Err(ApiError::invalid("content_type must be a string")),
        };
        let encoded = obj
            .get("content_base64")
            .and_then(Value::as_str)
            .ok_or_else(|| ApiError::invalid("content_base64 is required"))?;
        let size_bytes = obj
            .get("size_bytes")
            .and_then(Value::as_u64)
            .ok_or_else(|| ApiError::invalid("size_bytes is required"))?;
        let declared_sha = obj
            .get("sha256")
            .and_then(Value::as_str)
            .filter(|s| s.len() == 64 && s.chars().all(|c| c.is_ascii_hexdigit()))
            .ok_or_else(|| ApiError::invalid("sha256 must be 64 hex characters"))?;
        let content = base64::engine::general_purpose::STANDARD
            .decode(encoded)
            .map_err(|_| ApiError::invalid("content_base64 is malformed"))?;
        if content.len() as u64 != size_bytes {
            return Err(ApiError::invalid("size_bytes does not match content"));
        }
        if content.len() > MAX_ARTIFACT_BYTES {
            return Err(ApiError::new(
                422,
                "artifact_too_large",
                "artifact exceeds 1 MiB limit",
                false,
                0,
            ));
        }
        if sha256_hex(&content) != declared_sha.to_ascii_lowercase() {
            return Err(ApiError::invalid("sha256 does not match content"));
        }
        let artifact_id = Uuid::new_v4();
        let expires_at = now + Duration::days(30);
        let mut client = self.db();
        let mut tx = client.transaction().map_err(Self::log_db_error)?;
        let Some(job) = fetch_job(&mut tx, id, true).map_err(Self::log_db_error)? else {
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
        if job.status != "running"
            || job.lease_owner.as_deref() != Some(claims.sub.as_str())
            || job.lease_expires_at.map(|e| e < now).unwrap_or(true)
        {
            return Err(ApiError::new(
                409,
                "lease_lost",
                "caller does not hold the current lease",
                false,
                0,
            ));
        }
        if job.deadline_at <= now {
            let deadline_error = json!({"code":"deadline_exceeded","message":"job deadline reached","retryable":false,"retry_after_ms":0});
            tx.execute(
                "UPDATE core.jobs SET status='failed', finished_at=$2, lease_owner=NULL, lease_expires_at=NULL, error=$3 WHERE id=$1",
                &[&id, &now, &deadline_error],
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
        let used: i64 = tx
            .query_one(
                "SELECT COALESCE(SUM(size_bytes),0) FROM core.artifacts WHERE job_id=$1",
                &[&id],
            )
            .map_err(Self::log_db_error)?
            .get(0);
        if used + content.len() as i64 > MAX_JOB_ARTIFACT_BYTES {
            return Err(ApiError::new(
                422,
                "artifact_too_large",
                "job artifact total exceeds 16 MiB limit",
                false,
                0,
            ));
        }
        let size_i32 = content.len() as i32;
        tx.execute(
            "INSERT INTO core.artifacts (id, job_id, step_name, name, content, size_bytes, sha256, content_type, expires_at) VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9)",
            &[
                &artifact_id,
                &id,
                &step_name,
                &name,
                &content,
                &size_i32,
                &declared_sha.to_ascii_lowercase(),
                &content_type,
                &expires_at,
            ],
        )
        .map_err(Self::log_db_error)?;
        tx.commit().map_err(Self::log_db_error)?;
        Ok((
            201,
            json!({
                "artifact_id": artifact_id,
                "size_bytes": size_i32,
                "sha256": declared_sha.to_ascii_lowercase(),
                "expires_at": expires_at
            }),
        ))
    }

    pub fn read_artifact(
        &self,
        id: Uuid,
        artifact_id: Uuid,
        claims: &Claims,
        now: DateTime<Utc>,
    ) -> Result<Value, ApiError> {
        let mut client = self.db();
        let mut tx = client.transaction().map_err(Self::log_db_error)?;
        let Some(job) = fetch_job(&mut tx, id, false).map_err(Self::log_db_error)? else {
            return Err(ApiError::not_found("job not found"));
        };
        if claims.job_id != job.id.to_string() {
            return Err(ApiError::forbidden("token belongs to another job"));
        }
        let terminal = matches!(job.status.as_str(), "succeeded" | "failed" | "cancelled");
        if !terminal
            && (job.status != "running"
                || job.lease_owner.as_deref() != Some(claims.sub.as_str())
                || job.lease_expires_at.map(|e| e < now).unwrap_or(true))
        {
            return Err(ApiError::new(
                409,
                "lease_lost",
                "caller does not hold the current lease",
                false,
                0,
            ));
        }
        let row = tx
            .query_opt(
                "SELECT name, step_name, content, size_bytes, sha256, content_type, expires_at FROM core.artifacts WHERE id=$1 AND job_id=$2 AND expires_at > $3",
                &[&artifact_id, &id, &now],
            )
            .map_err(Self::log_db_error)?;
        let Some(row) = row else {
            return Err(ApiError::not_found("artifact not found"));
        };
        let content: Vec<u8> = row.get("content");
        let encoded = base64::engine::general_purpose::STANDARD.encode(&content);
        tx.commit().map_err(Self::log_db_error)?;
        Ok(json!({
            "artifact_id": artifact_id,
            "name": row.get::<_, String>("name"),
            "step_name": row.get::<_, Option<String>>("step_name"),
            "content_type": row.get::<_, String>("content_type"),
            "content_base64": encoded,
            "size_bytes": row.get::<_, i32>("size_bytes"),
            "sha256": row.get::<_, String>("sha256"),
            "expires_at": row.get::<_, DateTime<Utc>>("expires_at")
        }))
    }
}
