use chrono::{DateTime, Utc};
use pemo_core::ApiError;
use postgres::{Client, Row, Transaction};
use uuid::Uuid;

use crate::model::{Job, Step};

pub const JOB_COLUMNS: &str = "id, recipe, target_type, target_key, target, input_version, observed_at, source, status, attempt, max_attempts, image, limits, budget, usage, trace_id, executor, lease_owner, lease_expires_at, heartbeat_at, next_attempt_at, pod_ref, error, created_at, started_at, finished_at, deadline_at, ttl_seconds, cleaned_at";

pub fn apply_schema(client: &mut Client) -> Result<(), ApiError> {
    let schema = include_str!("../../../docs/contracts/storage.sql");
    client.batch_execute(schema).map_err(|e| {
        ApiError::new(
            500,
            "storage_error",
            &format!("apply schema failed: {e}"),
            true,
            1000,
        )
    })
}

pub fn job_from_row(row: &Row) -> Job {
    Job {
        id: row.get("id"),
        recipe: row.get("recipe"),
        target_type: row.get("target_type"),
        target_key: row.get("target_key"),
        target: row.get("target"),
        input_version: row.get("input_version"),
        observed_at: row.get("observed_at"),
        source: row.get("source"),
        status: row.get("status"),
        attempt: row.get("attempt"),
        max_attempts: row.get("max_attempts"),
        image: row.get("image"),
        limits: row.get("limits"),
        budget: row.get("budget"),
        usage: row.get("usage"),
        trace_id: row.get("trace_id"),
        executor: row.get("executor"),
        lease_owner: row.get("lease_owner"),
        lease_expires_at: row.get("lease_expires_at"),
        heartbeat_at: row.get("heartbeat_at"),
        next_attempt_at: row.get("next_attempt_at"),
        pod_ref: row.get("pod_ref"),
        error: row.get("error"),
        created_at: row.get("created_at"),
        started_at: row.get("started_at"),
        finished_at: row.get("finished_at"),
        deadline_at: row.get("deadline_at"),
        ttl_seconds: row.get("ttl_seconds"),
        cleaned_at: row.get("cleaned_at"),
    }
}

pub fn step_from_row(row: &Row) -> Step {
    Step {
        job_id: row.get("job_id"),
        seq: row.get("seq"),
        name: row.get("name"),
        input_hash: row.get("input_hash"),
        output: row.get("output"),
        output_hash: row.get("output_hash"),
        usage: row.get("usage"),
        artifact_refs: row.get("artifact_refs"),
        created_at: row.get("created_at"),
    }
}

pub fn fetch_job(
    tx: &mut Transaction,
    id: Uuid,
    for_update: bool,
) -> Result<Option<Job>, postgres::Error> {
    let sql = if for_update {
        format!("SELECT {JOB_COLUMNS} FROM core.jobs WHERE id = $1 FOR UPDATE")
    } else {
        format!("SELECT {JOB_COLUMNS} FROM core.jobs WHERE id = $1")
    };
    let row = tx.query_opt(sql.as_str(), &[&id])?;
    Ok(row.as_ref().map(job_from_row))
}

pub fn fetch_job_by_key(
    tx: &mut Transaction,
    recipe: &str,
    target_key: &str,
    input_version: &str,
) -> Result<Option<Job>, postgres::Error> {
    let sql = format!(
        "SELECT {JOB_COLUMNS} FROM core.jobs WHERE recipe = $1 AND target_key = $2 AND input_version = $3"
    );
    let row = tx.query_opt(sql.as_str(), &[&recipe, &target_key, &input_version])?;
    Ok(row.as_ref().map(job_from_row))
}

pub fn latest_job_for_target(
    tx: &mut Transaction,
    recipe: &str,
    target_key: &str,
) -> Result<Option<(String, DateTime<Utc>)>, postgres::Error> {
    let row = tx.query_opt(
        "SELECT input_version, observed_at FROM core.jobs WHERE recipe = $1 AND target_key = $2 ORDER BY observed_at DESC, created_at DESC LIMIT 1",
        &[&recipe, &target_key],
    )?;
    Ok(row.map(|r| (r.get("input_version"), r.get("observed_at"))))
}

pub fn fetch_steps(tx: &mut Transaction, job_id: Uuid) -> Result<Vec<Step>, postgres::Error> {
    let rows = tx.query(
        "SELECT job_id, seq, name, input_hash, output, output_hash, usage, artifact_refs, created_at FROM core.job_steps WHERE job_id = $1 ORDER BY seq ASC",
        &[&job_id],
    )?;
    Ok(rows.iter().map(step_from_row).collect())
}

pub fn fetch_steps_client(client: &mut Client, job_id: Uuid) -> Result<Vec<Step>, postgres::Error> {
    let rows = client.query(
        "SELECT job_id, seq, name, input_hash, output, output_hash, usage, artifact_refs, created_at FROM core.job_steps WHERE job_id = $1 ORDER BY seq ASC",
        &[&job_id],
    )?;
    Ok(rows.iter().map(step_from_row).collect())
}
