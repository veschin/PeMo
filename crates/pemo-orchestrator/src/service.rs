use chrono::{DateTime, Duration, Utc};
use pemo_core::{mint_jwt, ApiError, Claims};
use postgres::Client;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Instant;
use uuid::Uuid;

use crate::executor::{validate_spec, Executor, ExecutorError, JobPodSpec};
use crate::model::{backoff_ms, parse_create_request, RecipeSpec, ReconcileStats, Usage};
use crate::store::{
    fetch_job, fetch_job_by_key, fetch_steps, fetch_steps_client, job_from_row,
    latest_job_for_target, JOB_COLUMNS,
};

#[derive(Clone, Debug)]
pub struct OrchestratorConfig {
    pub secret: String,
    pub trigger_token: String,
    pub backoff_ms: Vec<u64>,
    pub max_active_jobs: u64,
    pub max_active_per_recipe: u64,
    pub lease_seconds: i64,
    pub heartbeat_seconds: i64,
    pub default_ttl_seconds: i32,
    pub max_attempts: i32,
    pub runtime_class: String,
}

impl Default for OrchestratorConfig {
    fn default() -> Self {
        Self {
            secret: "pemo-dev-secret".into(),
            trigger_token: "pemo-trigger-token".into(),
            backoff_ms: vec![2000, 10_000, 30_000],
            max_active_jobs: 8,
            max_active_per_recipe: 4,
            lease_seconds: 60,
            heartbeat_seconds: 15,
            default_ttl_seconds: 600,
            max_attempts: 3,
            runtime_class: "pemo-sandbox".into(),
        }
    }
}

impl OrchestratorConfig {
    pub fn validate(&self) -> Result<(), String> {
        if self.max_active_jobs == 0 {
            return Err("max_active_jobs must be >= 1".into());
        }
        if self.max_active_per_recipe == 0 {
            return Err("max_active_per_recipe must be >= 1".into());
        }
        if self.backoff_ms.is_empty() {
            return Err("backoff_ms must not be empty".into());
        }
        for value in &self.backoff_ms {
            if *value == 0 || *value > 300_000 {
                return Err("backoff_ms entries must be 1..=300000".into());
            }
        }
        if self.lease_seconds <= 0 || self.heartbeat_seconds <= 0 {
            return Err("lease_seconds and heartbeat_seconds must be positive".into());
        }
        if self.heartbeat_seconds >= self.lease_seconds {
            return Err("heartbeat_seconds must be smaller than lease_seconds".into());
        }
        if self.max_attempts < 1 || self.max_attempts > 10 {
            return Err("max_attempts must be 1..=10".into());
        }
        if self.default_ttl_seconds <= 0 {
            return Err("default_ttl_seconds must be positive".into());
        }
        if self.runtime_class.trim().is_empty() {
            return Err("runtime_class must not be empty".into());
        }
        Ok(())
    }

    pub fn apply_env_lookup<F: Fn(&str) -> Option<String>>(
        &mut self,
        lookup: F,
    ) -> Result<(), String> {
        let mut next = self.clone();
        if let Some(value) = lookup("PEMO_MAX_ACTIVE_JOBS") {
            next.max_active_jobs = value
                .trim()
                .parse::<u64>()
                .map_err(|_| "PEMO_MAX_ACTIVE_JOBS must be an integer".to_string())?;
        }
        if let Some(value) = lookup("PEMO_MAX_ACTIVE_PER_RECIPE") {
            next.max_active_per_recipe = value
                .trim()
                .parse::<u64>()
                .map_err(|_| "PEMO_MAX_ACTIVE_PER_RECIPE must be an integer".to_string())?;
        }
        if let Some(value) = lookup("PEMO_RETRY_BACKOFF_MS") {
            let mut parsed = Vec::new();
            for part in value.split(',') {
                let part = part.trim();
                if part.is_empty() {
                    return Err("PEMO_RETRY_BACKOFF_MS must be a comma list of integers".into());
                }
                let number = part.parse::<u64>().map_err(|_| {
                    "PEMO_RETRY_BACKOFF_MS must be a comma list of integers".to_string()
                })?;
                parsed.push(number);
            }
            if parsed.is_empty() {
                return Err("PEMO_RETRY_BACKOFF_MS must not be empty".into());
            }
            next.backoff_ms = parsed;
        }
        if let Some(value) = lookup("PEMO_MAX_ATTEMPTS") {
            next.max_attempts = value
                .trim()
                .parse::<i32>()
                .map_err(|_| "PEMO_MAX_ATTEMPTS must be an integer".to_string())?;
        }
        next.validate()?;
        *self = next;
        Ok(())
    }
}

#[derive(Clone, Debug, Default)]
pub struct Metrics {
    pub jobs_created_total: u64,
    pub quota_rejections_total: u64,
    pub dispatch_total: u64,
    pub dispatch_durations_ms: Vec<f64>,
    pub retries_total: u64,
    pub failures_total: BTreeMap<String, u64>,
    pub cancellations_total: u64,
    pub cleanup_total: u64,
    pub leases_expired_total: u64,
    pub deadline_failures_total: u64,
}

fn percentile(sorted: &[f64], fraction: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    let index = ((sorted.len() - 1) as f64 * fraction).floor() as usize;
    sorted[index.min(sorted.len() - 1)]
}

impl Metrics {
    pub fn record_dispatch(&mut self, duration_ms: f64) {
        self.dispatch_total += 1;
        if self.dispatch_durations_ms.len() >= 200 {
            self.dispatch_durations_ms.remove(0);
        }
        self.dispatch_durations_ms.push(duration_ms);
    }

    pub fn record_failure(&mut self, code: &str) {
        *self.failures_total.entry(code.to_string()).or_insert(0) += 1;
    }

    pub fn to_json(&self) -> Value {
        let mut sorted = self.dispatch_durations_ms.clone();
        sorted.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        let avg = if sorted.is_empty() {
            0.0
        } else {
            sorted.iter().sum::<f64>() / sorted.len() as f64
        };
        json!({
            "jobs_created_total": self.jobs_created_total,
            "quota_rejections_total": self.quota_rejections_total,
            "dispatch_total": self.dispatch_total,
            "dispatch_duration_ms": {
                "avg": avg,
                "p50": percentile(&sorted, 0.50),
                "p95": percentile(&sorted, 0.95),
                "samples": sorted.len(),
            },
            "retries_total": self.retries_total,
            "failures_total": self.failures_total,
            "cancellations_total": self.cancellations_total,
            "cleanup_total": self.cleanup_total,
            "leases_expired_total": self.leases_expired_total,
            "deadline_failures_total": self.deadline_failures_total,
        })
    }
}

pub struct Orchestrator {
    pub db: Mutex<Client>,
    pub config: OrchestratorConfig,
    pub executor: Arc<dyn Executor>,
    pub recipes: HashMap<&'static str, RecipeSpec>,
    pub metrics: Mutex<Metrics>,
}

impl Orchestrator {
    pub fn new(db: Client, config: OrchestratorConfig, executor: Arc<dyn Executor>) -> Self {
        Self {
            db: Mutex::new(db),
            config,
            executor,
            recipes: crate::model::recipe_specs(),
            metrics: Mutex::new(Metrics::default()),
        }
    }

    pub fn log_db_error(error: postgres::Error) -> ApiError {
        ApiError::new(
            500,
            "storage_error",
            &format!("database error: {error}"),
            true,
            1000,
        )
    }

    pub fn db(&self) -> std::sync::MutexGuard<'_, Client> {
        self.db.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn runner_sub(&self, job_id: Uuid, attempt: i32) -> String {
        format!("runner-{}-a{}", job_id.simple(), attempt)
    }

    pub fn mint_job_token(
        &self,
        job: &crate::model::Job,
        sub: &str,
        now: DateTime<Utc>,
    ) -> Result<String, ApiError> {
        let exp = (job.deadline_at.timestamp() + 60)
            .min(now.timestamp() + 3600)
            .max(now.timestamp() + 1) as u64;
        let claims = Claims {
            iss: "pemo-orchestrator".into(),
            sub: sub.to_string(),
            job_id: job.id.to_string(),
            recipe: job.recipe.clone(),
            target: job.target.clone(),
            exp,
        };
        mint_jwt(&self.config.secret, &claims)
            .map_err(|_| ApiError::new(500, "token_mint_failed", "cannot mint job token", true, 0))
    }

    pub fn create_trigger_response(
        &self,
        job: &crate::model::Job,
        deduped: bool,
        now: DateTime<Utc>,
    ) -> Result<(u16, Value), ApiError> {
        let attempt = job.attempt.max(1);
        let sub = job
            .lease_owner
            .clone()
            .unwrap_or_else(|| self.runner_sub(job.id, attempt));
        let token = self.mint_job_token(job, &sub, now)?;
        let status = if deduped { 200 } else { 201 };
        Ok((
            status,
            json!({
                "job_id": job.id,
                "status": job.status,
                "deduped": deduped,
                "job_token": token,
                "attempt": job.attempt,
                "target_key": job.target_key,
                "input_version": job.input_version,
                "trace_id": job.trace_id,
                "executor": job.executor,
                "budget": job.budget,
                "limits": job.limits
            }),
        ))
    }

    pub fn create_job(&self, body: &Value, now: DateTime<Utc>) -> Result<(u16, Value), ApiError> {
        let req = parse_create_request(body, &self.recipes)?;
        let job_id;
        {
            let mut client = self.db();
            let mut tx = client.transaction().map_err(Self::log_db_error)?;
            tx.query_one(
                "SELECT pg_advisory_xact_lock(hashtext($1))",
                &[&req.target_key],
            )
            .map_err(Self::log_db_error)?;
            if let Some(job) =
                fetch_job_by_key(&mut tx, &req.recipe, &req.target_key, &req.input_version)
                    .map_err(Self::log_db_error)?
            {
                tx.commit().map_err(Self::log_db_error)?;
                drop(client);
                if job.status == "queued" {
                    let dispatched = self.dispatch_job(job.id, now)?;
                    return self.create_trigger_response(&dispatched, true, now);
                }
                return self.create_trigger_response(&job, true, now);
            }
            if let Some((latest_version, latest_observed)) =
                latest_job_for_target(&mut tx, &req.recipe, &req.target_key)
                    .map_err(Self::log_db_error)?
            {
                if req.observed_at < latest_observed
                    || (req.observed_at == latest_observed && req.input_version != latest_version)
                {
                    return Err(ApiError::conflict(
                        "stale_input_version",
                        "trigger carries an outdated input version",
                    ));
                }
            }
            let active: i64 = tx
                .query_one(
                    "SELECT count(*) FROM core.jobs WHERE status IN ('queued','running')",
                    &[],
                )
                .map_err(Self::log_db_error)?
                .get(0);
            let active_recipe: i64 = tx
                .query_one(
                    "SELECT count(*) FROM core.jobs WHERE status IN ('queued','running') AND recipe = $1",
                    &[&req.recipe],
                )
                .map_err(Self::log_db_error)?
                .get(0);
            if active as u64 >= self.config.max_active_jobs
                || active_recipe as u64 >= self.config.max_active_per_recipe
            {
                self.metrics
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .quota_rejections_total += 1;
                return Err(ApiError::retryable(
                    429,
                    "active_job_quota_exceeded",
                    "active job quota reached",
                    1000,
                ));
            }
            let active_for_target: i64 = tx
                .query_one(
                    "SELECT count(*) FROM core.jobs WHERE target_key=$1 AND status IN ('queued','running')",
                    &[&req.target_key],
                )
                .map_err(Self::log_db_error)?
                .get(0);
            if active_for_target > 0 {
                return Err(ApiError::retryable(
                    409,
                    "target_locked",
                    "another job holds the target lock",
                    1000,
                ));
            }
            let id = Uuid::new_v4();
            let deadline_at = now + Duration::seconds(req.budget.deadline_sec as i64);
            let budget_value = serde_json::to_value(&req.budget).unwrap_or_else(|_| json!({}));
            let insert = tx.query_opt(
                &format!(
                    "INSERT INTO core.jobs (id, recipe, target_type, target_key, target, input_version, observed_at, source, status, attempt, max_attempts, image, limits, budget, trace_id, executor, deadline_at, ttl_seconds) \
                     VALUES ($1,$2,$3,$4,$5,$6,$7,$8,'queued',0,$9,$10,$11,$12,$13,$14,$15,$16) ON CONFLICT (recipe, target_key, input_version) DO NOTHING RETURNING {JOB_COLUMNS}"
                ),
                &[
                    &id,
                    &req.recipe,
                    &req.target_type,
                    &req.target_key,
                    &req.target,
                    &req.input_version,
                    &req.observed_at,
                    &req.source,
                    &self.config.max_attempts,
                    &req.image,
                    &req.limits,
                    &budget_value,
                    &req.trace_id,
                    &self.executor.name(),
                    &deadline_at,
                    &self.config.default_ttl_seconds,
                ],
            );
            let row = match insert {
                Ok(Some(row)) => row,
                Ok(None) => {
                    let existing =
                        fetch_job_by_key(&mut tx, &req.recipe, &req.target_key, &req.input_version)
                            .map_err(Self::log_db_error)?
                            .ok_or_else(|| {
                                ApiError::new(500, "storage_error", "dedupe race lost", true, 0)
                            })?;
                    tx.commit().map_err(Self::log_db_error)?;
                    drop(client);
                    if existing.status == "queued" {
                        let dispatched = self.dispatch_job(existing.id, now)?;
                        return self.create_trigger_response(&dispatched, true, now);
                    }
                    return self.create_trigger_response(&existing, true, now);
                }
                Err(error) => return Err(Self::log_db_error(error)),
            };
            let job = job_from_row(&row);
            job_id = job.id;
            tx.commit().map_err(Self::log_db_error)?;
            self.metrics
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .jobs_created_total += 1;
        }
        let dispatched = self.dispatch_job(job_id, now)?;
        self.create_trigger_response(&dispatched, false, now)
    }

    pub fn dispatch_job(
        &self,
        job_id: Uuid,
        now: DateTime<Utc>,
    ) -> Result<crate::model::Job, ApiError> {
        let new_attempt;
        let token;
        let sub;
        let job_for_spec;
        {
            let mut client = self.db();
            let mut tx = client.transaction().map_err(Self::log_db_error)?;
            let Some(job) = fetch_job(&mut tx, job_id, true).map_err(Self::log_db_error)? else {
                return Err(ApiError::not_found("job not found"));
            };
            if job.status != "queued" {
                tx.commit().map_err(Self::log_db_error)?;
                return Ok(job);
            }
            if let Some(next_at) = job.next_attempt_at {
                if next_at > now {
                    tx.commit().map_err(Self::log_db_error)?;
                    return Ok(job);
                }
            }
            if job.deadline_at <= now {
                self.metrics
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .record_failure("deadline_exceeded");
                let error = json!({"code":"deadline_exceeded","message":"job deadline reached","retryable":false,"retry_after_ms":0});
                tx.execute(
                    "UPDATE core.jobs SET status='failed', finished_at=$2, lease_owner=NULL, lease_expires_at=NULL, error=$3 WHERE id=$1",
                    &[&job_id, &now, &error],
                )
                .map_err(Self::log_db_error)?;
                let updated = fetch_job(&mut tx, job_id, false)
                    .map_err(Self::log_db_error)?
                    .unwrap();
                tx.commit().map_err(Self::log_db_error)?;
                return Ok(updated);
            }
            new_attempt = job.attempt + 1;
            if new_attempt > job.max_attempts {
                self.metrics
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .record_failure("attempts_exhausted");
                let error = json!({"code":"attempts_exhausted","message":"max attempts reached","retryable":false,"retry_after_ms":0});
                tx.execute(
                    "UPDATE core.jobs SET status='failed', finished_at=$2, lease_owner=NULL, lease_expires_at=NULL, error=$3 WHERE id=$1",
                    &[&job_id, &now, &error],
                )
                .map_err(Self::log_db_error)?;
                let updated = fetch_job(&mut tx, job_id, false)
                    .map_err(Self::log_db_error)?
                    .unwrap();
                tx.commit().map_err(Self::log_db_error)?;
                return Ok(updated);
            }
            sub = self.runner_sub(job_id, new_attempt);
            token = self.mint_job_token(&job, &sub, now)?;
            let pre_spec = JobPodSpec {
                job_id: job.id,
                attempt: new_attempt,
                recipe: job.recipe.clone(),
                token: token.clone(),
                image: job.image.clone(),
                limits: job.limits.clone(),
                runtime_class: self.config.runtime_class.clone(),
                namespace: "pemo".to_string(),
                ttl_seconds: job.ttl_seconds,
                deadline_sec: job.budget_struct().deadline_sec,
                env: Vec::new(),
            };
            if let Err(error) = validate_spec(&pre_spec) {
                let err_json = json!({"code": error.code, "message": error.message, "retryable": error.retryable, "retry_after_ms": error.retry_after_ms});
                tx.execute(
                    "UPDATE core.jobs SET status='failed', finished_at=$2, lease_owner=NULL, lease_expires_at=NULL, error=$3 WHERE id=$1",
                    &[&job_id, &now, &err_json],
                )
                .map_err(Self::log_db_error)?;
                tx.commit().map_err(Self::log_db_error)?;
                return Err(self
                    .executor_error_to_api(&error)
                    .with_extra(json!({"job_id": job_id})));
            }
            let lease_expires = now + Duration::seconds(self.config.lease_seconds);
            tx.execute(
                "UPDATE core.jobs SET status='running', attempt=$2, lease_owner=$3, lease_expires_at=$4, heartbeat_at=$5, next_attempt_at=NULL, pod_ref=NULL, started_at=COALESCE(started_at,$5), error=NULL WHERE id=$1",
                &[&job_id, &new_attempt, &sub, &lease_expires, &now],
            )
            .map_err(Self::log_db_error)?;
            let job = fetch_job(&mut tx, job_id, false)
                .map_err(Self::log_db_error)?
                .unwrap();
            tx.commit().map_err(Self::log_db_error)?;
            job_for_spec = job;
        }
        let spec = JobPodSpec {
            job_id: job_for_spec.id,
            attempt: new_attempt,
            recipe: job_for_spec.recipe.clone(),
            token: token.clone(),
            image: job_for_spec.image.clone(),
            limits: job_for_spec.limits.clone(),
            runtime_class: self.config.runtime_class.clone(),
            namespace: "pemo".to_string(),
            ttl_seconds: job_for_spec.ttl_seconds,
            deadline_sec: job_for_spec.budget_struct().deadline_sec,
            env: Vec::new(),
        };
        let dispatch_started = Instant::now();
        let submit_result = self.executor.submit(&spec);
        self.metrics
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .record_dispatch(dispatch_started.elapsed().as_secs_f64() * 1000.0);
        match submit_result {
            Ok(pod_ref) => {
                let mut client = self.db();
                let mut tx = client.transaction().map_err(Self::log_db_error)?;
                if let Some(current) =
                    fetch_job(&mut tx, job_id, true).map_err(Self::log_db_error)?
                {
                    if current.status == "running"
                        && current.attempt == new_attempt
                        && current.lease_owner.as_deref() == Some(sub.as_str())
                    {
                        tx.execute(
                            "UPDATE core.jobs SET pod_ref=$2 WHERE id=$1",
                            &[&job_id, &pod_ref],
                        )
                        .map_err(Self::log_db_error)?;
                    } else {
                        let _ = self.executor.deschedule(job_id, Some(&pod_ref));
                    }
                }
                let job = fetch_job(&mut tx, job_id, false)
                    .map_err(Self::log_db_error)?
                    .unwrap();
                tx.commit().map_err(Self::log_db_error)?;
                Ok(job)
            }
            Err(error) => {
                {
                    let mut metrics = self.metrics.lock().unwrap_or_else(|e| e.into_inner());
                    if error.retryable {
                        metrics.retries_total += 1;
                    } else {
                        metrics.record_failure(&error.code);
                    }
                }
                let mut pod_ref = None;
                {
                    let mut client = self.db();
                    let mut tx = client.transaction().map_err(Self::log_db_error)?;
                    if let Some(current) =
                        fetch_job(&mut tx, job_id, true).map_err(Self::log_db_error)?
                    {
                        pod_ref = current.pod_ref.clone();
                        if current.status == "running" && current.attempt == new_attempt {
                            let err_json = json!({"code": error.code, "message": error.message, "retryable": error.retryable, "retry_after_ms": error.retry_after_ms});
                            if error.retryable {
                                let retry_at = now + Duration::milliseconds(1000);
                                tx.execute(
                                    "UPDATE core.jobs SET status='queued', lease_owner=NULL, lease_expires_at=NULL, next_attempt_at=$2, error=$3 WHERE id=$1",
                                    &[&job_id, &retry_at, &err_json],
                                )
                                .map_err(Self::log_db_error)?;
                            } else {
                                tx.execute(
                                    "UPDATE core.jobs SET status='failed', finished_at=$2, lease_owner=NULL, lease_expires_at=NULL, error=$3 WHERE id=$1",
                                    &[&job_id, &now, &err_json],
                                )
                                .map_err(Self::log_db_error)?;
                            }
                        }
                    }
                    tx.commit().map_err(Self::log_db_error)?;
                }
                let _ = self.executor.deschedule(job_id, pod_ref.as_deref());
                Err(self
                    .executor_error_to_api(&error)
                    .with_extra(json!({"job_id": job_id})))
            }
        }
    }

    pub fn executor_error_to_api(&self, error: &ExecutorError) -> ApiError {
        if error.code == "forbidden_pod_spec" {
            ApiError::new(422, "forbidden_pod_spec", &error.message, false, 0)
        } else {
            ApiError::retryable(
                503,
                "upstream_unavailable",
                &error.message,
                error.retry_after_ms.max(1000),
            )
        }
    }

    fn verify_runner(
        &self,
        claims: &Claims,
        job: &crate::model::Job,
        now: DateTime<Utc>,
    ) -> Result<(), ApiError> {
        if claims.job_id != job.id.to_string() {
            return Err(ApiError::forbidden("token belongs to another job"));
        }
        let terminal = matches!(job.status.as_str(), "succeeded" | "failed" | "cancelled");
        if terminal {
            return Ok(());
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
        if let Some(expires) = job.lease_expires_at {
            if expires < now {
                return Err(ApiError::new(409, "lease_lost", "lease expired", false, 0));
            }
        }
        Ok(())
    }

    pub fn job_context(
        &self,
        id: Uuid,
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
        if !terminal {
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
        }
        let steps = fetch_steps(&mut tx, id).map_err(Self::log_db_error)?;
        let step_values: Vec<Value> = steps.iter().map(|s| s.to_json()).collect();
        tx.commit().map_err(Self::log_db_error)?;
        let mut job_summary = job.summary_json();
        if let Some(obj) = job_summary.as_object_mut() {
            obj.remove("cleaned_at");
        }
        Ok(json!({
            "job": job_summary,
            "lease": {
                "owner": job.lease_owner,
                "expires_at": job.lease_expires_at,
                "heartbeat_at": job.heartbeat_at
            },
            "steps": step_values
        }))
    }

    pub fn heartbeat(
        &self,
        id: Uuid,
        claims: &Claims,
        now: DateTime<Utc>,
    ) -> Result<Value, ApiError> {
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
        let expires = now + Duration::seconds(self.config.lease_seconds);
        tx.execute(
            "UPDATE core.jobs SET lease_expires_at=$2, heartbeat_at=$3 WHERE id=$1",
            &[&id, &expires, &now],
        )
        .map_err(Self::log_db_error)?;
        let budget = job.budget_struct();
        let usage = Usage::from_value(&job.usage);
        tx.commit().map_err(Self::log_db_error)?;
        Ok(json!({
            "lease_expires_at": expires,
            "deadline_at": job.deadline_at,
            "remaining_budget": {
                "turns": budget.max_turns.saturating_sub(usage.turns),
                "tokens": budget.max_tokens.saturating_sub(usage.tokens),
                "cost_usd": (budget.max_cost_usd - usage.cost_usd).max(0.0)
            }
        }))
    }

    pub fn complete(
        &self,
        id: Uuid,
        claims: &Claims,
        body: &Value,
        now: DateTime<Utc>,
    ) -> Result<Value, ApiError> {
        if !body.is_object() && !body.is_null() {
            return Err(ApiError::invalid("body must be an object"));
        }
        if let Some(obj) = body.as_object() {
            for key in obj.keys() {
                if key != "result" {
                    return Err(ApiError::invalid(&format!("unknown field {key}")));
                }
            }
            if let Some(result) = obj.get("result") {
                if !result.is_object() && !result.is_null() {
                    return Err(ApiError::invalid("result must be an object"));
                }
            }
        }
        let mut client = self.db();
        let mut tx = client.transaction().map_err(Self::log_db_error)?;
        let Some(job) = fetch_job(&mut tx, id, true).map_err(Self::log_db_error)? else {
            return Err(ApiError::not_found("job not found"));
        };
        if claims.job_id != job.id.to_string() {
            return Err(ApiError::forbidden("token belongs to another job"));
        }
        if job.status == "succeeded" {
            tx.commit().map_err(Self::log_db_error)?;
            return Ok(json!({"status": "succeeded", "job_id": id, "idempotent": true}));
        }
        if matches!(job.status.as_str(), "failed" | "cancelled") {
            return Err(ApiError::new(
                409,
                "job_terminal",
                "job is terminal",
                false,
                0,
            ));
        }
        self.verify_runner(claims, &job, now)?;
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
        tx.execute(
            "UPDATE core.jobs SET status='succeeded', finished_at=$2, lease_owner=NULL, lease_expires_at=NULL, error=NULL WHERE id=$1",
            &[&id, &now],
        )
        .map_err(Self::log_db_error)?;
        tx.commit().map_err(Self::log_db_error)?;
        Ok(json!({"status": "succeeded", "job_id": id, "idempotent": false}))
    }

    pub fn fail(
        &self,
        id: Uuid,
        claims: &Claims,
        body: &Value,
        now: DateTime<Utc>,
    ) -> Result<Value, ApiError> {
        let obj = body
            .as_object()
            .ok_or_else(|| ApiError::invalid("body must be an object"))?;
        for key in obj.keys() {
            if !["code", "message", "retryable", "retry_after_ms"].contains(&key.as_str()) {
                return Err(ApiError::invalid(&format!("unknown field {key}")));
            }
        }
        let code = obj
            .get("code")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty());
        let message = obj.get("message").and_then(Value::as_str);
        let retryable = obj.get("retryable").and_then(Value::as_bool);
        let (Some(code), Some(message), Some(retryable)) = (code, message, retryable) else {
            return Err(ApiError::invalid(
                "code, message and retryable are required",
            ));
        };
        let retry_after_ms = obj
            .get("retry_after_ms")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        let error_json = json!({"code": code, "message": message, "retryable": retryable, "retry_after_ms": retry_after_ms});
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
        if job.lease_expires_at.map(|e| e < now).unwrap_or(true) && !retryable {
            return Err(ApiError::new(409, "lease_lost", "lease expired", false, 0));
        }
        if job.deadline_at <= now {
            self.metrics
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .record_failure("deadline_exceeded");
            let deadline_error = json!({"code":"deadline_exceeded","message":"job deadline reached","retryable":false,"retry_after_ms":0});
            tx.execute(
                "UPDATE core.jobs SET status='failed', finished_at=$2, lease_owner=NULL, lease_expires_at=NULL, error=$3 WHERE id=$1",
                &[&id, &now, &deadline_error],
            )
            .map_err(Self::log_db_error)?;
            tx.commit().map_err(Self::log_db_error)?;
            let _ = self.executor.deschedule(id, job.pod_ref.as_deref());
            return Ok(
                json!({"status":"failed","job_id": id, "retry_in_ms": 0, "error": deadline_error}),
            );
        }
        if !retryable {
            self.metrics
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .record_failure(code);
            tx.execute(
                "UPDATE core.jobs SET status='failed', finished_at=$2, lease_owner=NULL, lease_expires_at=NULL, error=$3 WHERE id=$1",
                &[&id, &now, &error_json],
            )
            .map_err(Self::log_db_error)?;
            tx.commit().map_err(Self::log_db_error)?;
            let _ = self.executor.deschedule(id, job.pod_ref.as_deref());
            return Ok(
                json!({"status":"failed","job_id": id, "retry_in_ms": 0, "error": error_json}),
            );
        }
        let delay = backoff_ms(job.attempt.max(1), &self.config.backoff_ms);
        let next = now + Duration::milliseconds(delay as i64);
        if job.attempt < job.max_attempts && next < job.deadline_at {
            tx.execute(
                "UPDATE core.jobs SET status='queued', lease_owner=NULL, lease_expires_at=NULL, next_attempt_at=$2, error=$3 WHERE id=$1",
                &[&id, &next, &error_json],
            )
            .map_err(Self::log_db_error)?;
            tx.commit().map_err(Self::log_db_error)?;
            self.metrics
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .retries_total += 1;
            let _ = self.executor.deschedule(id, job.pod_ref.as_deref());
            Ok(json!({"status":"queued","job_id": id, "retry_in_ms": delay, "error": error_json}))
        } else {
            let terminal_error = if next >= job.deadline_at {
                json!({"code":"deadline_exceeded","message":"retry would pass job deadline","retryable":false,"retry_after_ms":0})
            } else {
                error_json.clone()
            };
            self.metrics
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .record_failure(
                    terminal_error
                        .get("code")
                        .and_then(Value::as_str)
                        .unwrap_or("failed"),
                );
            tx.execute(
                "UPDATE core.jobs SET status='failed', finished_at=$2, lease_owner=NULL, lease_expires_at=NULL, error=$3 WHERE id=$1",
                &[&id, &now, &terminal_error],
            )
            .map_err(Self::log_db_error)?;
            tx.commit().map_err(Self::log_db_error)?;
            let _ = self.executor.deschedule(id, job.pod_ref.as_deref());
            Ok(json!({"status":"failed","job_id": id, "retry_in_ms": 0, "error": terminal_error}))
        }
    }

    pub fn cancel(&self, id: Uuid, body: &Value, now: DateTime<Utc>) -> Result<Value, ApiError> {
        let obj = body
            .as_object()
            .ok_or_else(|| ApiError::invalid("body must be an object"))?;
        for key in obj.keys() {
            if key != "reason" {
                return Err(ApiError::invalid(&format!("unknown field {key}")));
            }
        }
        if let Some(reason_value) = obj.get("reason") {
            if !reason_value.is_string() {
                return Err(ApiError::invalid("reason must be a string"));
            }
        }
        let reason = obj
            .get("reason")
            .and_then(Value::as_str)
            .unwrap_or("cancelled")
            .to_string();
        let pod_ref;
        {
            let mut client = self.db();
            let mut tx = client.transaction().map_err(Self::log_db_error)?;
            let Some(job) = fetch_job(&mut tx, id, true).map_err(Self::log_db_error)? else {
                return Err(ApiError::not_found("job not found"));
            };
            if job.status == "cancelled" {
                tx.commit().map_err(Self::log_db_error)?;
                return Ok(json!({"job_id": id, "status": "cancelled", "idempotent": true}));
            }
            if matches!(job.status.as_str(), "succeeded" | "failed") {
                return Err(ApiError::new(
                    409,
                    "job_terminal",
                    "job is terminal",
                    false,
                    0,
                ));
            }
            let error = json!({"code":"cancelled","message": reason, "retryable":false, "retry_after_ms":0});
            tx.execute(
                "UPDATE core.jobs SET status='cancelled', finished_at=$2, lease_owner=NULL, lease_expires_at=NULL, error=$3 WHERE id=$1",
                &[&id, &now, &error],
            )
            .map_err(Self::log_db_error)?;
            pod_ref = job.pod_ref.clone();
            tx.commit().map_err(Self::log_db_error)?;
            self.metrics
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .cancellations_total += 1;
        }
        let _ = self.executor.deschedule(id, pod_ref.as_deref());
        Ok(json!({"job_id": id, "status": "cancelled", "idempotent": false}))
    }

    pub fn trace(&self, id: Uuid) -> Result<Value, ApiError> {
        let mut client = self.db();
        let row = client
            .query_opt(
                &format!("SELECT {JOB_COLUMNS} FROM core.jobs WHERE id=$1"),
                &[&id],
            )
            .map_err(Self::log_db_error)?;
        let Some(row) = row else {
            return Err(ApiError::not_found("job not found"));
        };
        let job = job_from_row(&row);
        let steps = fetch_steps_client(&mut client, id).map_err(Self::log_db_error)?;
        let action_rows = client
            .query(
                "SELECT action_id, connector, operation, idempotency_key, external_id, status, duration_ms FROM core.actions WHERE job_id=$1 ORDER BY created_at ASC",
                &[&id],
            )
            .map_err(Self::log_db_error)?;
        let actions: Vec<Value> = action_rows
            .iter()
            .map(|row| {
                json!({
                    "action_id": row.get::<_, Uuid>("action_id"),
                    "connector": row.get::<_, String>("connector"),
                    "operation": row.get::<_, String>("operation"),
                    "idempotency_key": row.get::<_, String>("idempotency_key"),
                    "external_id": row.get::<_, Option<String>>("external_id"),
                    "status": row.get::<_, String>("status"),
                    "duration_ms": row.get::<_, Option<i32>>("duration_ms")
                })
            })
            .collect();
        Ok(json!({
            "trace_id": job.trace_id,
            "job_id": job.id,
            "recipe": job.recipe,
            "target": job.target,
            "status": job.status,
            "attempt": job.attempt,
            "max_attempts": job.max_attempts,
            "budget": job.budget,
            "usage": job.usage,
            "steps": steps.iter().map(|step| json!({
                "name": step.name,
                "seq": step.seq,
                "input_hash": step.input_hash,
                "output_hash": step.output_hash,
                "usage": step.usage,
                "artifact_refs": step.artifact_refs,
                "created_at": step.created_at
            })).collect::<Vec<_>>(),
            "actions": actions,
            "error": job.error,
            "created_at": job.created_at,
            "started_at": job.started_at,
            "finished_at": job.finished_at
        }))
    }

    pub fn health(&self) -> Result<(), ApiError> {
        let mut client = self.db();
        client.query_one("SELECT 1", &[]).map_err(|_| {
            ApiError::retryable(503, "unavailable", "database health check failed", 1000)
        })?;
        Ok(())
    }

    pub fn reconcile_due_now(&self, now: DateTime<Utc>) -> Result<ReconcileStats, ApiError> {
        let stats = crate::reconcile::reconcile_once(self, now)?;
        {
            let mut metrics = self.metrics.lock().unwrap_or_else(|e| e.into_inner());
            metrics.leases_expired_total += stats.expired_leases;
            metrics.deadline_failures_total += stats.deadlines_failed;
            metrics.retries_total += stats.retries_queued;
            metrics.cleanup_total += stats.cleaned;
            if stats.deadlines_failed > 0 {
                *metrics
                    .failures_total
                    .entry("deadline_exceeded".to_string())
                    .or_insert(0) += stats.deadlines_failed;
            }
        }
        Ok(stats)
    }

    pub fn metrics_snapshot(&self) -> Value {
        self.metrics
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .to_json()
    }

    pub fn metrics_text(&self, now: DateTime<Utc>) -> Result<String, ApiError> {
        let mut client = self.db();
        let mut by_status: BTreeMap<String, i64> = BTreeMap::new();
        for status in ["queued", "running", "succeeded", "failed", "cancelled"] {
            by_status.insert(status.to_string(), 0);
        }
        let rows = client
            .query(
                "SELECT status, count(*)::bigint FROM core.jobs GROUP BY status",
                &[],
            )
            .map_err(Self::log_db_error)?;
        for row in rows {
            by_status.insert(row.get(0), row.get(1));
        }
        let active_leases: i64 = client
            .query_one(
                "SELECT count(*)::bigint FROM core.jobs WHERE status='running' AND lease_owner IS NOT NULL AND lease_expires_at > $1",
                &[&now],
            )
            .map_err(Self::log_db_error)?
            .get(0);
        let snapshot = self.metrics_snapshot();
        let mut out = String::new();
        out.push_str(
            "# HELP pemo_jobs_current Current jobs by status\n# TYPE pemo_jobs_current gauge\n",
        );
        for (status, count) in &by_status {
            out.push_str(&format!(
                "pemo_jobs_current{{status=\"{status}\"}} {count}\n"
            ));
        }
        out.push_str(&format!("pemo_lease_active {active_leases}\n"));
        let counter = |name: &str, help: &str, value: &Value| -> String {
            format!(
                "# HELP {name} {help}\n# TYPE {name} counter\n{name} {}\n",
                value.as_f64().unwrap_or(0.0)
            )
        };
        out.push_str(&counter(
            "pemo_jobs_created_total",
            "Jobs created",
            &snapshot["jobs_created_total"],
        ));
        out.push_str(&counter(
            "pemo_quota_rejections_total",
            "Admission quota rejections",
            &snapshot["quota_rejections_total"],
        ));
        out.push_str(&counter(
            "pemo_dispatch_total",
            "Executor dispatches",
            &snapshot["dispatch_total"],
        ));
        out.push_str("# HELP pemo_dispatch_duration_ms Dispatch duration in milliseconds\n# TYPE pemo_dispatch_duration_ms gauge\n");
        out.push_str(&format!(
            "pemo_dispatch_duration_ms_avg {}\npemo_dispatch_duration_ms_p50 {}\npemo_dispatch_duration_ms_p95 {}\n",
            snapshot["dispatch_duration_ms"]["avg"],
            snapshot["dispatch_duration_ms"]["p50"],
            snapshot["dispatch_duration_ms"]["p95"]
        ));
        out.push_str(&counter(
            "pemo_retries_total",
            "Retry scheduling events",
            &snapshot["retries_total"],
        ));
        out.push_str("# HELP pemo_failures_total Terminal failures by code\n# TYPE pemo_failures_total counter\n");
        if let Some(map) = snapshot["failures_total"].as_object() {
            for (code, value) in map {
                out.push_str(&format!(
                    "pemo_failures_total{{code=\"{}\"}} {}\n",
                    code,
                    value.as_u64().unwrap_or(0)
                ));
            }
        }
        out.push_str(&counter(
            "pemo_cancellations_total",
            "Cancelled jobs",
            &snapshot["cancellations_total"],
        ));
        out.push_str(&counter(
            "pemo_cleanup_total",
            "TTL cleaned jobs",
            &snapshot["cleanup_total"],
        ));
        out.push_str(&counter(
            "pemo_leases_expired_total",
            "Expired runner leases",
            &snapshot["leases_expired_total"],
        ));
        out.push_str(&counter(
            "pemo_deadline_failures_total",
            "Jobs failed at deadline",
            &snapshot["deadline_failures_total"],
        ));
        Ok(out)
    }

    pub fn dashboard(&self, now: DateTime<Utc>) -> Result<Value, ApiError> {
        let mut client = self.db();
        let mut jobs_by_status = serde_json::Map::new();
        for status in ["queued", "running", "succeeded", "failed", "cancelled"] {
            jobs_by_status.insert(status.to_string(), json!(0));
        }
        let rows = client
            .query(
                "SELECT status, count(*)::bigint FROM core.jobs GROUP BY status",
                &[],
            )
            .map_err(Self::log_db_error)?;
        for row in rows {
            let status: String = row.get(0);
            let count: i64 = row.get(1);
            jobs_by_status.insert(status, json!(count));
        }
        let active_leases: i64 = client
            .query_one(
                "SELECT count(*)::bigint FROM core.jobs WHERE status='running' AND lease_owner IS NOT NULL AND lease_expires_at > $1",
                &[&now],
            )
            .map_err(Self::log_db_error)?
            .get(0);
        let job_rows = client
            .query(
                &format!("SELECT {JOB_COLUMNS} FROM core.jobs ORDER BY created_at DESC, id DESC LIMIT 50"),
                &[],
            )
            .map_err(Self::log_db_error)?;
        let jobs: Vec<crate::model::Job> = job_rows.iter().map(job_from_row).collect();
        let job_ids: Vec<Uuid> = jobs.iter().map(|job| job.id).collect();
        let mut action_map: BTreeMap<Uuid, Vec<Value>> = BTreeMap::new();
        let mut step_counts: BTreeMap<Uuid, i64> = BTreeMap::new();
        let mut check_map: BTreeMap<Uuid, Vec<Value>> = BTreeMap::new();
        if !job_ids.is_empty() {
            let action_rows = client
                .query(
                    "SELECT job_id, action_id, connector, operation, idempotency_key, external_id, status, duration_ms                      FROM core.actions WHERE job_id = ANY($1::uuid[]) ORDER BY created_at ASC",
                    &[&job_ids],
                )
                .map_err(Self::log_db_error)?;
            for row in action_rows {
                let job_id: Uuid = row.get(0);
                action_map.entry(job_id).or_default().push(json!({
                    "action_id": row.get::<_, Uuid>(1),
                    "connector": row.get::<_, String>(2),
                    "operation": row.get::<_, String>(3),
                    "idempotency_key": row.get::<_, String>(4),
                    "external_id": row.get::<_, Option<String>>(5),
                    "status": row.get::<_, String>(6),
                    "duration_ms": row.get::<_, Option<i32>>(7),
                }));
            }
            let step_rows = client
                .query(
                    "SELECT job_id, count(*)::bigint FROM core.job_steps WHERE job_id = ANY($1::uuid[]) GROUP BY job_id",
                    &[&job_ids],
                )
                .map_err(Self::log_db_error)?;
            for row in step_rows {
                step_counts.insert(row.get(0), row.get(1));
            }
            let check_rows = client
                .query(
                    "SELECT job_id, name, seq, output FROM core.job_steps WHERE job_id = ANY($1::uuid[]) ORDER BY job_id, seq ASC",
                    &[&job_ids],
                )
                .map_err(Self::log_db_error)?;
            for row in check_rows {
                let job_id: Uuid = row.get(0);
                let name: String = row.get(1);
                let seq: i32 = row.get(2);
                let output: Value = row.get(3);
                if let Some(check_name) = output.get("check_name").and_then(Value::as_str) {
                    check_map.entry(job_id).or_default().push(json!({
                        "step": name,
                        "seq": seq,
                        "check_name": check_name,
                        "passed": output.get("passed").cloned().unwrap_or(Value::Null),
                        "exit_code": output.get("exit_code").cloned().unwrap_or(Value::Null),
                        "log_artifact": output.get("log_artifact").cloned().unwrap_or(Value::Null),
                    }));
                }
            }
        }
        let recent_jobs: Vec<Value> = jobs
            .iter()
            .map(|job| {
                let mut value = job.summary_json();
                value["steps_count"] = json!(step_counts.get(&job.id).copied().unwrap_or(0));
                value["actions"] = json!(action_map.get(&job.id).cloned().unwrap_or_default());
                value["checks"] = json!(check_map.get(&job.id).cloned().unwrap_or_default());
                value
            })
            .collect();
        Ok(json!({
            "generated_at": now.to_rfc3339(),
            "jobs_by_status": jobs_by_status,
            "active_leases": active_leases,
            "metrics": self.metrics_snapshot(),
            "recent_jobs": recent_jobs,
        }))
    }
}
