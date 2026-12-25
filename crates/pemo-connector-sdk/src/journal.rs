use chrono::{DateTime, Duration, Utc};
use pemo_connector_build::Operation;
use postgres::Client;
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;
use std::thread;
use std::time::{Duration as StdDuration, Instant};
use uuid::Uuid;

use crate::auth::ClaimsInfo;
use crate::error::SdkError;
use crate::ops::{Priority, Runtime};
use crate::store::{canonical_hash, connect, jsonb_row};
use crate::telemetry::TraceContext;

#[derive(Clone, Debug)]
pub struct MutationOutcome {
    pub status: u16,
    pub data: Value,
    pub external_id: String,
    pub replayed: bool,
    pub audit_id: String,
    pub trace_id: String,
}

pub struct MutationRequest<'a> {
    pub op: &'a Operation,
    pub input: &'a Value,
    pub target: &'a Value,
    pub idem_key: &'a str,
    pub trace: &'a TraceContext,
}

#[derive(Clone, Debug)]
struct ActionRow {
    action_id: Uuid,
    request_hash: String,
    status: String,
    external_id: Option<String>,
    response_json: Value,
    created_at: DateTime<Utc>,
}

struct MutationCtx<'a> {
    rt: &'a Runtime,
    db_url: &'a str,
    lease_secs: i64,
    claims: &'a ClaimsInfo,
    req: &'a MutationRequest<'a>,
    request_hash: String,
    request_json: Value,
    job_id: Option<Uuid>,
    started: Instant,
    action_id: Option<Uuid>,
}

impl<'a> MutationCtx<'a> {
    fn elapsed_ms(&self) -> f64 {
        self.started.elapsed().as_secs_f64() * 1000.0
    }

    fn record(
        &self,
        outcome: &str,
        error: Option<&SdkError>,
        external_id: Option<&str>,
        audit_id: Option<Uuid>,
    ) {
        let rt = self.rt;
        let op = self.req.op;
        let target = self.req.target;
        let mut attributes: BTreeMap<String, Value> = BTreeMap::new();
        attributes.insert("connector.name".into(), json!(rt.connector));
        attributes.insert("connector.operation".into(), json!(op.name));
        attributes.insert("connector.kind".into(), json!("mutation"));
        attributes.insert(
            "target.type".into(),
            target.get("type").cloned().unwrap_or(Value::Null),
        );
        attributes.insert(
            "target.key".into(),
            target.get("key").cloned().unwrap_or(Value::Null),
        );
        attributes.insert("idempotency.key".into(), json!(self.req.idem_key));
        attributes.insert("request.hash".into(), json!(self.request_hash));
        attributes.insert("outcome".into(), json!(outcome));
        attributes.insert("duration_ms".into(), json!(self.elapsed_ms()));
        if !self.claims.job_id.is_empty() {
            attributes.insert("job.id".into(), json!(self.claims.job_id));
        }
        if let Some(audit) = audit_id.or(self.action_id) {
            attributes.insert("audit.id".into(), json!(audit.to_string()));
        }
        if let Some(ext) = external_id {
            attributes.insert("external.id".into(), json!(ext));
        }
        if let Some(err) = error {
            attributes.insert("error.code".into(), json!(err.code));
            attributes.insert("error.retryable".into(), json!(err.retryable));
        }
        let effective = if error.is_some() { "error" } else { outcome };
        rt.telemetry.span(
            self.req.trace,
            "connector.mutation",
            attributes,
            self.started,
        );
        rt.telemetry.incr(&format!(
            "connector_mutations_total{{connector=\"{}\",operation=\"{}\",outcome=\"{}\"}}",
            rt.connector, op.name, effective
        ));
    }

    fn error(&self, error: SdkError, external_id: Option<&str>) -> SdkError {
        self.record("error", Some(&error), external_id, None);
        error
    }

    fn replay(&self, row: &ActionRow) -> MutationOutcome {
        let data = row
            .response_json
            .get("data")
            .cloned()
            .unwrap_or_else(|| row.response_json.clone());
        let external_id = row
            .response_json
            .get("external_id")
            .and_then(Value::as_str)
            .map(str::to_string)
            .or_else(|| row.external_id.clone())
            .unwrap_or_default();
        MutationOutcome {
            status: 200,
            data,
            external_id,
            replayed: true,
            audit_id: row.action_id.to_string(),
            trace_id: self.req.trace.trace_id.clone(),
        }
    }

    fn replay_outcome(&self, row: &ActionRow) -> MutationOutcome {
        let outcome = self.replay(row);
        self.record(
            "replayed",
            None,
            Some(&outcome.external_id),
            Some(row.action_id),
        );
        outcome
    }

    fn wait_for_completion(&self) -> Result<MutationOutcome, SdkError> {
        for _ in 0..20 {
            thread::sleep(StdDuration::from_millis(100));
            let mut client = connect(self.db_url)?;
            match fetch_action(&mut client, &self.rt.connector, self.req.idem_key, false)? {
                Some(row) if row.request_hash != self.request_hash => {
                    return Err(self.error(
                        SdkError::conflict("idempotency key was used with a different request"),
                        None,
                    ));
                }
                Some(row) if row.status == "succeeded" => return Ok(self.replay_outcome(&row)),
                Some(row)
                    if row.status == "pending"
                        && !lease_expired(row.created_at, self.lease_secs) =>
                {
                    continue;
                }
                _ => {
                    return Err(self.error(SdkError::idempotency_in_progress(), None));
                }
            }
        }
        Err(self.error(SdkError::idempotency_in_progress(), None))
    }

    fn persist_reconciled(
        &self,
        data: Value,
        external_id: String,
    ) -> Result<MutationOutcome, SdkError> {
        let duration_ms = self.elapsed_ms().round() as i32;
        let response_json = json!({"data": data, "external_id": external_id});
        let mut client = connect(self.db_url)?;
        let mut tx = client
            .transaction()
            .map_err(|e| SdkError::internal(format!("{e:?}")))?;
        let lock_key = format!("{}:{}", self.rt.connector, self.req.idem_key);
        tx.query_one("SELECT pg_advisory_xact_lock(hashtext($1))", &[&lock_key])
            .map_err(|e| SdkError::internal(format!("{e:?}")))?;
        let existing = fetch_action_tx(&mut tx, &self.rt.connector, self.req.idem_key)?;
        let action_id = if let Some(row) = existing {
            if row.request_hash != self.request_hash && row.status == "succeeded" {
                return Err(SdkError::conflict(
                    "idempotency key has a different request",
                ));
            }
            tx.execute(
                "UPDATE core.actions SET status='succeeded', operation=$2, request_hash=$3, target=$4, \
                 job_id=$5, sub=$6, external_id=$7, request_json=$8, response_json=$9, duration_ms=$10, \
                 trace_id=$11, created_at=now() WHERE action_id=$1",
                &[
                    &row.action_id,
                    &self.req.op.name,
                    &self.request_hash,
                    self.req.target,
                    &self.job_id,
                    &self.claims.sub,
                    &external_id,
                    &self.request_json,
                    &response_json,
                    &duration_ms,
                    &self.req.trace.trace_id,
                ],
            )
            .map_err(|e| SdkError::internal(format!("{e:?}")))?;
            row.action_id
        } else {
            let action_id = Uuid::new_v4();
            tx.execute(
                "INSERT INTO core.actions (action_id, connector, operation, idempotency_key, request_hash, \
                 target, job_id, sub, external_id, status, request_json, response_json, duration_ms, trace_id, created_at) \
                 VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,'succeeded',$10,$11,$12,$13,now())",
                &[
                    &action_id,
                    &self.rt.connector,
                    &self.req.op.name,
                    &self.req.idem_key,
                    &self.request_hash,
                    self.req.target,
                    &self.job_id,
                    &self.claims.sub,
                    &external_id,
                    &self.request_json,
                    &response_json,
                    &duration_ms,
                    &self.req.trace.trace_id,
                ],
            )
            .map_err(|e| SdkError::internal(format!("{e:?}")))?;
            action_id
        };
        tx.commit()
            .map_err(|e| SdkError::internal(format!("{e:?}")))?;
        let outcome = MutationOutcome {
            status: 200,
            data,
            external_id,
            replayed: true,
            audit_id: action_id.to_string(),
            trace_id: self.req.trace.trace_id.clone(),
        };
        self.record(
            "replayed",
            None,
            Some(&outcome.external_id),
            Some(action_id),
        );
        Ok(outcome)
    }

    fn reserve(&self) -> Result<Reservation, SdkError> {
        let mut client = connect(self.db_url)?;
        let mut tx = client
            .transaction()
            .map_err(|e| SdkError::internal(format!("{e:?}")))?;
        let lock_key = format!("{}:{}", self.rt.connector, self.req.idem_key);
        tx.query_one("SELECT pg_advisory_xact_lock(hashtext($1))", &[&lock_key])
            .map_err(|e| SdkError::internal(format!("{e:?}")))?;
        let existing = fetch_action_tx(&mut tx, &self.rt.connector, self.req.idem_key)?;
        let action_id = match existing {
            Some(row) => {
                if row.request_hash != self.request_hash {
                    return Err(SdkError::conflict(
                        "idempotency key used with a different request",
                    ));
                }
                if row.status == "succeeded" {
                    return Ok(Reservation::Replay(self.replay(&row)));
                }
                if row.status == "pending" && !lease_expired(row.created_at, self.lease_secs) {
                    return Ok(Reservation::Wait);
                }
                tx.execute(
                    "UPDATE core.actions SET status='pending', operation=$2, request_hash=$3, target=$4, job_id=$5, \
                     sub=$6, external_id=NULL, request_json=$7, response_json='{}'::jsonb, duration_ms=NULL, \
                     trace_id=$8, created_at=now() WHERE action_id=$1",
                    &[
                        &row.action_id,
                        &self.req.op.name,
                        &self.request_hash,
                        self.req.target,
                        &self.job_id,
                        &self.claims.sub,
                        &self.request_json,
                        &self.req.trace.trace_id,
                    ],
                )
                .map_err(|e| SdkError::internal(format!("{e:?}")))?;
                row.action_id
            }
            None => {
                let action_id = Uuid::new_v4();
                tx.execute(
                    "INSERT INTO core.actions (action_id, connector, operation, idempotency_key, request_hash, \
                     target, job_id, sub, status, request_json, created_at, trace_id) \
                     VALUES ($1,$2,$3,$4,$5,$6,$7,$8,'pending',$9,now(),$10)",
                    &[
                        &action_id,
                        &self.rt.connector,
                        &self.req.op.name,
                        &self.req.idem_key,
                        &self.request_hash,
                        self.req.target,
                        &self.job_id,
                        &self.claims.sub,
                        &self.request_json,
                        &self.req.trace.trace_id,
                    ],
                )
                .map_err(|e| SdkError::internal(format!("{e:?}")))?;
                action_id
            }
        };
        tx.commit()
            .map_err(|e| SdkError::internal(format!("{e:?}")))?;
        Ok(Reservation::Reserved(action_id))
    }
}

enum Reservation {
    Reserved(Uuid),
    Replay(MutationOutcome),
    Wait,
}

fn fetch_action(
    client: &mut Client,
    connector: &str,
    key: &str,
    for_update: bool,
) -> Result<Option<ActionRow>, SdkError> {
    let sql = if for_update {
        "SELECT action_id, request_hash, status, external_id, response_json, created_at \
         FROM core.actions WHERE connector=$1 AND idempotency_key=$2 FOR UPDATE"
    } else {
        "SELECT action_id, request_hash, status, external_id, response_json, created_at \
         FROM core.actions WHERE connector=$1 AND idempotency_key=$2"
    };
    let row = client
        .query_opt(sql, &[&connector, &key])
        .map_err(|e| SdkError::internal(format!("journal query failed: {e:?}")))?;
    Ok(row.map(|row| ActionRow {
        action_id: row.get(0),
        request_hash: row.get(1),
        status: row.get(2),
        external_id: row.get(3),
        response_json: row.get(4),
        created_at: row.get(5),
    }))
}

fn fetch_action_tx(
    tx: &mut postgres::Transaction<'_>,
    connector: &str,
    key: &str,
) -> Result<Option<ActionRow>, SdkError> {
    let row = tx
        .query_opt(
            "SELECT action_id, request_hash, status, external_id, response_json, created_at \
             FROM core.actions WHERE connector=$1 AND idempotency_key=$2 FOR UPDATE",
            &[&connector, &key],
        )
        .map_err(|e| SdkError::internal(format!("journal query failed: {e:?}")))?;
    Ok(row.map(|row| ActionRow {
        action_id: row.get(0),
        request_hash: row.get(1),
        status: row.get(2),
        external_id: row.get(3),
        response_json: row.get(4),
        created_at: row.get(5),
    }))
}

fn lease_expired(created_at: DateTime<Utc>, lease_secs: i64) -> bool {
    created_at + Duration::seconds(lease_secs) <= Utc::now()
}

fn redact(value: &Value) -> Value {
    match value {
        Value::Object(map) => {
            let mut out = Map::new();
            for (key, item) in map {
                let lower = key.to_ascii_lowercase();
                if lower.contains("token")
                    || lower.contains("secret")
                    || lower.contains("password")
                    || lower.contains("authorization")
                    || lower.contains("credential")
                {
                    out.insert(key.clone(), json!("***"));
                } else {
                    out.insert(key.clone(), redact(item));
                }
            }
            Value::Object(out)
        }
        Value::Array(items) => Value::Array(items.iter().map(redact).collect()),
        other => other.clone(),
    }
}

fn request_record(operation: &str, target: &Value, input: &Value) -> Value {
    redact(&json!({"operation": operation, "target": target, "input": input}))
}

fn update_failed(db_url: &str, action_id: Uuid, duration_ms: i32, err: &SdkError, trace_id: &str) {
    if let Ok(mut client) = connect(db_url) {
        let error_value = json!({"data": {}, "error": err.to_json()});
        let _ = client.execute(
            "UPDATE core.actions SET status='failed', duration_ms=$2, response_json=$3, trace_id=$4 \
             WHERE action_id=$1",
            &[&action_id, &duration_ms, &error_value, &trace_id],
        );
    }
}

pub fn execute_mutation(
    rt: &Runtime,
    db_url: &str,
    lease_secs: i64,
    claims: &ClaimsInfo,
    req: &MutationRequest<'_>,
) -> Result<MutationOutcome, SdkError> {
    let request_hash = canonical_hash(&json!({
        "operation": req.op.name,
        "target": req.target,
        "input": req.input
    }));
    let ctx = MutationCtx {
        rt,
        db_url,
        lease_secs,
        claims,
        req,
        request_hash,
        request_json: request_record(&req.op.name, req.target, req.input),
        job_id: Uuid::parse_str(&claims.job_id).ok(),
        started: Instant::now(),
        action_id: None,
    };

    // Phase 1: inspect the journal without holding a transaction.
    {
        let mut client = connect(db_url)?;
        if let Some(row) = fetch_action(&mut client, &rt.connector, req.idem_key, false)? {
            if row.request_hash != ctx.request_hash {
                return Err(ctx.error(
                    SdkError::conflict("idempotency key has a different request"),
                    None,
                ));
            }
            if row.status == "succeeded" {
                return Ok(ctx.replay_outcome(&row));
            }
            if row.status == "pending" && !lease_expired(row.created_at, lease_secs) {
                return ctx.wait_for_completion();
            }
            if row.status == "pending"
                && lease_expired(row.created_at, lease_secs)
                && req.op.reconcile.is_none()
            {
                return Err(ctx.error(
                    SdkError::upstream_timeout(
                        "an ambiguous mutation failed without a reconciliation rule",
                    ),
                    None,
                ));
            }
        }
    }

    // Phase 2: reconciliation lookup before reserving or creating.
    if req.op.reconcile.is_some() {
        match rt.reconcile_lookup(req.op, req.input, req.target, req.trace) {
            Ok(Some(matched)) => {
                let data = rt
                    .build_reconciled_output(req.op, &matched, req.input, req.target)
                    .map_err(|err| ctx.error(err, None))?;
                let external_id = rt
                    .extract_external_id(req.op, &data)
                    .map_err(|err| ctx.error(err, None))?;
                return ctx.persist_reconciled(data, external_id);
            }
            Ok(None) => {}
            Err(err) => return Err(ctx.error(err, None)),
        }
    }

    // Phase 3: reserve the single journal row.
    let action_id = match ctx.reserve()? {
        Reservation::Reserved(action_id) => action_id,
        Reservation::Replay(outcome) => {
            ctx.record(
                "replayed",
                None,
                Some(&outcome.external_id),
                Uuid::parse_str(&outcome.audit_id).ok(),
            );
            return Ok(outcome);
        }
        Reservation::Wait => return ctx.wait_for_completion(),
    };
    let ctx = MutationCtx {
        action_id: Some(action_id),
        ..ctx
    };

    // Phase 4: external call, then record the confirmed outcome.
    let external_started = Instant::now();
    let reply = match rt.call_external(
        req.op,
        req.input,
        req.trace,
        Some(req.idem_key),
        Priority::High,
    ) {
        Ok(reply) => reply,
        Err(err) => {
            let duration_ms = (external_started.elapsed().as_secs_f64() * 1000.0).round() as i32;
            let ambiguous_response =
                err.code == "upstream_response_invalid" && req.op.reconcile.is_none();
            if err.code != "upstream_timeout" && !ambiguous_response {
                update_failed(db_url, action_id, duration_ms, &err, &req.trace.trace_id);
            }
            return Err(ctx.error(err, None));
        }
    };
    let data = match rt.map_output(req.op, &reply.wire, req.input, req.target) {
        Ok(data) => data,
        Err(err) => {
            if req.op.reconcile.is_some() {
                let duration_ms =
                    (external_started.elapsed().as_secs_f64() * 1000.0).round() as i32;
                update_failed(db_url, action_id, duration_ms, &err, &req.trace.trace_id);
            }
            return Err(ctx.error(err, None));
        }
    };
    let external_id = match rt.extract_external_id(req.op, &data) {
        Ok(id) => id,
        Err(err) => {
            if req.op.reconcile.is_some() {
                let duration_ms =
                    (external_started.elapsed().as_secs_f64() * 1000.0).round() as i32;
                update_failed(db_url, action_id, duration_ms, &err, &req.trace.trace_id);
            }
            return Err(ctx.error(err, None));
        }
    };
    let duration_ms = (external_started.elapsed().as_secs_f64() * 1000.0).round() as i32;
    let response_json = json!({"data": data, "external_id": external_id});
    {
        let mut client = connect(db_url)?;
        client
            .execute(
                "UPDATE core.actions SET status='succeeded', external_id=$2, response_json=$3, duration_ms=$4, \
                 trace_id=$5 WHERE action_id=$1",
                &[&action_id, &external_id, &response_json, &duration_ms, &req.trace.trace_id],
            )
            .map_err(|e| SdkError::internal(format!("audit update failed: {e:?}")))?;
    }
    let status = if reply.status == 201 { 201 } else { 200 };
    let outcome = MutationOutcome {
        status,
        data,
        external_id,
        replayed: false,
        audit_id: action_id.to_string(),
        trace_id: req.trace.trace_id.clone(),
    };
    ctx.record("success", None, Some(&outcome.external_id), Some(action_id));
    Ok(outcome)
}

pub fn audit_count(db_url: &str, connector: &str, status: &str) -> Result<i64, SdkError> {
    let mut client = connect(db_url)?;
    let row = client
        .query_one(
            "SELECT count(*) FROM core.actions WHERE connector=$1 AND status=$2",
            &[&connector, &status],
        )
        .map_err(|e| SdkError::internal(format!("{e:?}")))?;
    Ok(row.get(0))
}

pub fn jsonb_list(db_url: &str, sql: &str) -> Result<Vec<Value>, SdkError> {
    let mut client = connect(db_url)?;
    let rows = client
        .query(sql, &[])
        .map_err(|e| SdkError::internal(format!("{e:?}")))?;
    Ok(rows.iter().map(jsonb_row).collect())
}
