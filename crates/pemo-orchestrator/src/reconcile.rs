use chrono::{DateTime, Duration, Utc};
use pemo_core::ApiError;
use serde_json::json;
use uuid::Uuid;

use crate::model::{backoff_ms, ReconcileStats};
use crate::service::Orchestrator;
use crate::store::{job_from_row, JOB_COLUMNS};

pub fn reconcile_once(
    orchestrator: &Orchestrator,
    now: DateTime<Utc>,
) -> Result<ReconcileStats, ApiError> {
    let mut stats = ReconcileStats {
        deadlines_failed: 0,
        expired_leases: 0,
        retries_queued: 0,
        dispatched: 0,
        cleaned: 0,
    };
    let mut to_deschedule: Vec<(Uuid, Option<String>)> = Vec::new();

    // 1. Deadline expiry.
    {
        let mut client = orchestrator.db();
        let mut tx = client.transaction().map_err(Orchestrator::log_db_error)?;
        let rows = tx
            .query(
                &format!(
                    "SELECT {JOB_COLUMNS} FROM core.jobs WHERE status IN ('queued','running') AND deadline_at <= $1 FOR UPDATE"
                ),
                &[&now],
            )
            .map_err(Orchestrator::log_db_error)?;
        for row in rows {
            let job = job_from_row(&row);
            let error = json!({"code":"deadline_exceeded","message":"job deadline reached","retryable":false,"retry_after_ms":0});
            tx.execute(
                "UPDATE core.jobs SET status='failed', finished_at=$2, lease_owner=NULL, lease_expires_at=NULL, error=$3 WHERE id=$1",
                &[&job.id, &now, &error],
            )
            .map_err(Orchestrator::log_db_error)?;
            stats.deadlines_failed += 1;
            if job.pod_ref.is_some() {
                to_deschedule.push((job.id, job.pod_ref));
            }
        }
        tx.commit().map_err(Orchestrator::log_db_error)?;
    }

    // 2. Lease expiry and retry scheduling.
    {
        let mut client = orchestrator.db();
        let mut tx = client.transaction().map_err(Orchestrator::log_db_error)?;
        let rows = tx
            .query(
                &format!(
                    "SELECT {JOB_COLUMNS} FROM core.jobs WHERE status='running' AND lease_expires_at < $1 FOR UPDATE"
                ),
                &[&now],
            )
            .map_err(Orchestrator::log_db_error)?;
        for row in rows {
            let job = job_from_row(&row);
            stats.expired_leases += 1;
            if job.pod_ref.is_some() {
                to_deschedule.push((job.id, job.pod_ref.clone()));
            }
            let retry_error = json!({"code":"lease_expired","message":"runner lease expired","retryable":true,"retry_after_ms":0});
            let delay = backoff_ms(job.attempt.max(1), &orchestrator.config.backoff_ms);
            let next = now + Duration::milliseconds(delay as i64);
            if job.attempt < job.max_attempts && next < job.deadline_at {
                tx.execute(
                    "UPDATE core.jobs SET status='queued', lease_owner=NULL, lease_expires_at=NULL, next_attempt_at=$2, error=$3 WHERE id=$1",
                    &[&job.id, &next, &retry_error],
                )
                .map_err(Orchestrator::log_db_error)?;
                stats.retries_queued += 1;
            } else {
                let terminal_error = if next >= job.deadline_at {
                    json!({"code":"deadline_exceeded","message":"retry would pass job deadline","retryable":false,"retry_after_ms":0})
                } else {
                    retry_error.clone()
                };
                tx.execute(
                    "UPDATE core.jobs SET status='failed', finished_at=$2, lease_owner=NULL, lease_expires_at=NULL, error=$3 WHERE id=$1",
                    &[&job.id, &now, &terminal_error],
                )
                .map_err(Orchestrator::log_db_error)?;
            }
        }
        tx.commit().map_err(Orchestrator::log_db_error)?;
    }

    for (job_id, pod_ref) in to_deschedule {
        let _ = orchestrator.executor.deschedule(job_id, pod_ref.as_deref());
    }

    // 3. TTL cleanup.
    let cleanup_ids: Vec<(Uuid, Option<String>)> = {
        let mut client = orchestrator.db();
        let mut tx = client.transaction().map_err(Orchestrator::log_db_error)?;
        let rows = tx
            .query(
                &format!(
                    "SELECT {JOB_COLUMNS} FROM core.jobs WHERE status IN ('succeeded','failed','cancelled') AND cleaned_at IS NULL AND finished_at IS NOT NULL AND finished_at + (ttl_seconds * interval '1 second') <= $1 FOR UPDATE"
                ),
                &[&now],
            )
            .map_err(Orchestrator::log_db_error)?;
        let mut ids = Vec::new();
        for row in rows {
            let job = job_from_row(&row);
            ids.push((job.id, job.pod_ref));
        }
        tx.commit().map_err(Orchestrator::log_db_error)?;
        ids
    };
    for (job_id, pod_ref) in cleanup_ids {
        if orchestrator
            .executor
            .deschedule(job_id, pod_ref.as_deref())
            .is_ok()
        {
            let mut client = orchestrator.db();
            if client
                .execute(
                    "UPDATE core.jobs SET cleaned_at=$2 WHERE id=$1 AND cleaned_at IS NULL",
                    &[&job_id, &now],
                )
                .ok()
                .is_some()
            {
                stats.cleaned += 1;
            }
        }
    }

    // 4. Dispatch queued jobs that are due.
    let due_ids: Vec<Uuid> = {
        let mut client = orchestrator.db();
        let rows = client
            .query(
                "SELECT id FROM core.jobs WHERE status='queued' AND (next_attempt_at IS NULL OR next_attempt_at <= $1) ORDER BY created_at ASC LIMIT 32",
                &[&now],
            )
            .map_err(Orchestrator::log_db_error)?;
        rows.iter().map(|row| row.get("id")).collect()
    };
    for job_id in due_ids {
        if let Ok(job) = orchestrator.dispatch_job(job_id, now) {
            if job.status == "running" && job.attempt > 0 {
                stats.dispatched += 1;
            }
        }
    }
    Ok(stats)
}
