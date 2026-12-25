use base64::Engine as _;
use chrono::Utc;
use pemo_connector_build::{Entity, Manifest};
use postgres::Client;
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;
use std::sync::Arc;

use crate::error::SdkError;
use crate::ops::{Priority, ReadResult, Runtime};
use crate::store::{
    canonical_hash, connect, field_type_name, record_version_for, sha256_hex, stable_entity_key,
    value_matches_type,
};
use crate::telemetry::TraceContext as SyncTraceContext;
use crate::telemetry::TraceContext;

#[derive(Clone, Debug, Default)]
pub struct SyncFetch {
    pub items: Vec<SyncItem>,
}

#[derive(Clone, Debug)]
pub enum SyncItem {
    Upsert { entity: String, payload: Value },
    Remove { entity: String, keys: Value },
    Cursor(String),
    Event(Value),
}

pub struct SyncClient<'a> {
    pub runtime: &'a Runtime,
}

impl<'a> SyncClient<'a> {
    pub fn read(
        &self,
        op_name: &str,
        input: Value,
        target: &Value,
    ) -> Result<ReadResult, SdkError> {
        let trace = TraceContext::from_parent(None);
        self.runtime
            .execute_read_with_input(op_name, &input, target, &trace, Priority::Low)
    }
}

pub trait SyncSource: Send + Sync {
    /// Fetch external state for one sync target and stage items onto the context.
    fn fetch(&self, client: &SyncClient, ctx: &mut SyncContext) -> Result<(), SdkError>;
}

#[derive(Clone, Debug)]
pub struct FactRecord {
    pub entity: String,
    pub stable_key: BTreeMap<String, Value>,
    pub record_version: Option<String>,
    pub payload: Value,
    pub content_hash: Option<String>,
}

#[derive(Clone, Debug, Default)]
struct Counts {
    seen: u64,
    new: u64,
    changed: u64,
    missing: u64,
    removed: u64,
}

impl Counts {
    fn to_json(&self) -> Value {
        json!({
            "seen": self.seen,
            "new": self.new,
            "changed": self.changed,
            "missing": self.missing,
            "removed": self.removed,
        })
    }
}

struct PendingFact {
    record_version: String,
    content_hash: String,
    payload: Value,
}

pub struct SyncOutcome {
    pub run_id: i64,
    pub target_key: String,
    pub counts: Value,
    pub cursor_before: Option<String>,
    pub cursor_after: Option<String>,
}

impl SyncOutcome {
    pub fn to_json(&self) -> Value {
        json!({
            "run_id": self.run_id,
            "target_key": self.target_key,
            "status": "succeeded",
            "counts": self.counts,
            "cursor_before": self.cursor_before,
            "cursor_after": self.cursor_after,
        })
    }
}

pub struct SyncContext {
    connector: String,
    manifest: Arc<Manifest>,
    target: Value,
    target_key: String,
    inputs: BTreeMap<String, Value>,
    run_id: i64,
    cursor_before: Option<String>,
    cursor_after: Option<String>,
    pending: BTreeMap<(String, String), PendingFact>,
    removed: Vec<(String, String)>,
    explicit_present: BTreeMap<String, Vec<String>>,
    events: Vec<Value>,
    committed: bool,
    counts: Counts,
}

impl SyncContext {
    pub fn run_id(&self) -> i64 {
        self.run_id
    }

    pub fn target(&self) -> &Value {
        &self.target
    }

    pub fn target_key(&self) -> &str {
        &self.target_key
    }

    pub fn input(&self, name: &str) -> Option<&Value> {
        self.inputs.get(name)
    }

    pub fn cursor(&self) -> Option<&str> {
        self.cursor_before.as_deref()
    }

    pub fn set_cursor(&mut self, cursor: String) {
        self.cursor_after = Some(cursor);
    }

    pub fn log(&mut self, event: Value) {
        self.events.push(event);
    }

    fn validate_entity_payload(&self, entity_name: &str, payload: &Value) -> Result<(), SdkError> {
        let Some(entity) = self.manifest.entity(entity_name) else {
            return Err(SdkError::sync_failed(format!(
                "unknown entity {entity_name}"
            )));
        };
        let Some(obj) = payload.as_object() else {
            return Err(SdkError::sync_failed(format!(
                "entity {entity_name} payload must be an object"
            )));
        };
        for key in obj.keys() {
            if !entity.fields.contains_key(key) {
                return Err(SdkError::sync_failed(format!(
                    "entity {entity_name} has unknown field {key}"
                )));
            }
        }
        for (name, spec) in &entity.fields {
            match obj.get(name) {
                Some(value) if !value.is_null() => {
                    if !value_matches_type(&spec.ty, value) {
                        return Err(SdkError::sync_failed(format!(
                            "entity {entity_name} field {name} must be {}",
                            field_type_name(&spec.ty)
                        )));
                    }
                }
                _ => {
                    if spec.required {
                        return Err(SdkError::sync_failed(format!(
                            "entity {entity_name} is missing required field {name}"
                        )));
                    }
                }
            }
        }
        Ok(())
    }

    pub fn upsert(&mut self, entity: &str, record: FactRecord) -> Result<(), SdkError> {
        self.validate_entity_payload(entity, &record.payload)?;
        let entity_spec = self
            .manifest
            .entity(entity)
            .ok_or_else(|| SdkError::sync_failed(format!("unknown entity {entity}")))?;
        let entity_key = if record.stable_key.is_empty() {
            stable_entity_key(entity_spec, &record.payload)?
        } else {
            let mut key_payload = Map::new();
            for field in &entity_spec.stable_key {
                let value =
                    record.stable_key.get(field).cloned().ok_or_else(|| {
                        SdkError::sync_failed(format!("missing stable key {field}"))
                    })?;
                key_payload.insert(field.clone(), value);
            }
            stable_entity_key(entity_spec, &Value::Object(key_payload))?
        };
        let content_hash = record
            .content_hash
            .unwrap_or_else(|| canonical_hash(&record.payload));
        let record_version = record
            .record_version
            .unwrap_or_else(|| record_version_for(entity_spec, &record.payload, &content_hash));
        let key = (entity.to_string(), entity_key.clone());
        if let Some(existing) = self.pending.get(&key) {
            if existing.content_hash != content_hash || existing.record_version != record_version {
                return Err(SdkError::duplicate_key_conflict(format!(
                    "entity {entity} key {entity_key} appeared twice with conflicting content"
                )));
            }
            return Ok(());
        }
        self.pending.insert(
            key,
            PendingFact {
                record_version,
                content_hash,
                payload: record.payload,
            },
        );
        Ok(())
    }

    pub fn remove(&mut self, entity: &str, keys: &Value) -> Result<(), SdkError> {
        let entity_spec = self
            .manifest
            .entity(entity)
            .ok_or_else(|| SdkError::sync_failed(format!("unknown entity {entity}")))?;
        let entity_key = stable_entity_key(entity_spec, keys)?;
        self.removed.push((entity.to_string(), entity_key));
        Ok(())
    }

    pub fn mark_missing(
        &mut self,
        entity: &str,
        present_keys: &[BTreeMap<String, Value>],
    ) -> Result<(), SdkError> {
        let entity_spec = self
            .manifest
            .entity(entity)
            .ok_or_else(|| SdkError::sync_failed(format!("unknown entity {entity}")))?;
        let mut keys = Vec::new();
        for key in present_keys {
            keys.push(stable_entity_key(
                entity_spec,
                &Value::Object(key.clone().into_iter().collect()),
            )?);
        }
        self.explicit_present.insert(entity.to_string(), keys);
        Ok(())
    }

    fn counts_json(&self) -> Value {
        let mut counts = self.counts.to_json();
        if let Some(map) = counts.as_object_mut() {
            map.insert("target_key".into(), json!(self.target_key));
            map.insert("target".into(), self.target.clone());
            map.insert("events".into(), json!(self.events));
            map.insert("run_id".into(), json!(self.run_id));
        }
        counts
    }

    fn error_json(err: &SdkError) -> Value {
        json!({"code": err.code, "message": err.message})
    }

    /// Record a failed run outside the rolled-back transaction.
    pub fn abort(&mut self, db_url: &str, err: &SdkError) {
        let Ok(mut client) = connect(db_url) else {
            return;
        };
        let counts = self.counts_json();
        let error = Self::error_json(err);
        let _ = client.execute(
            "UPDATE core.connector_runs SET status='failed', finished_at=now(), error_json=$2, \
             cursor_after=NULL, counts_json=$3 WHERE run_id=$1 AND status='running'",
            &[&self.run_id, &error, &counts],
        );
        self.aborted_set();
    }

    fn aborted_set(&mut self) {
        self.committed = true;
    }

    pub fn commit(&mut self, db_url: &str) -> Result<SyncOutcome, SdkError> {
        let result = self.commit_inner(db_url);
        if let Err(err) = &result {
            self.abort(db_url, err);
        }
        result
    }

    fn commit_inner(&mut self, db_url: &str) -> Result<SyncOutcome, SdkError> {
        let mut client = connect(db_url)?;
        let mut tx = client
            .transaction()
            .map_err(|e| SdkError::sync_failed(format!("cannot open sync transaction: {e}")))?;
        let run_status: String = tx
            .query_opt(
                "SELECT status FROM core.connector_runs WHERE run_id=$1 FOR UPDATE",
                &[&self.run_id],
            )
            .map_err(|e| SdkError::sync_failed(e.to_string()))?
            .map(|row| row.get(0))
            .unwrap_or_else(|| "missing".to_string());
        if run_status == "cancelled" {
            return Err(SdkError::sync_failed("connector run was cancelled"));
        }
        if run_status != "running" {
            return Err(SdkError::sync_failed(format!(
                "connector run is in state {run_status}"
            )));
        }
        let full = self.manifest.sync.mode == "full";
        if full && self.pending.is_empty() && !self.manifest.sync.allow_empty_full_snapshot {
            return Err(SdkError::empty_snapshot());
        }
        let mut counts = Counts::default();
        let mut present_by_entity: BTreeMap<String, Vec<String>> = BTreeMap::new();
        let entities: Vec<Entity> = self.manifest.entities.clone();
        let mut entities_sorted = entities;
        entities_sorted.sort_by(|a, b| a.name.cmp(&b.name));
        let now = Utc::now();
        for entity in &entities_sorted {
            let table = format!("facts.{}_{}", self.connector, entity.name);
            let matching: Vec<(&String, &PendingFact)> = self
                .pending
                .iter()
                .filter(|((name, _), _)| name == &entity.name)
                .map(|((_, key), fact)| (key, fact))
                .collect();
            let mut present = Vec::new();
            for (entity_key, fact) in matching {
                present.push(entity_key.clone());
                counts.seen += 1;
                let existing = tx
                    .query_opt(
                        &format!(
                            "SELECT content_hash, missing_since IS NOT NULL AS was_missing \
                             FROM {table} WHERE entity_key=$1 FOR UPDATE"
                        ),
                        &[&entity_key],
                    )
                    .map_err(|e| SdkError::sync_failed(e.to_string()))?;
                match existing {
                    None => {
                        tx.execute(
                            &format!(
                                "INSERT INTO {table} (entity_key, target_key, record_version, content_hash, payload, \
                                 first_seen_at, last_seen_at, changed_at, missing_since, first_seen_run_id, \
                                 last_changed_run_id, last_run_id) \
                                 VALUES ($1,$2,$3,$4,$5,$6,$6,$6,NULL,$7,$7,$7)"
                            ),
                            &[
                                entity_key,
                                &self.target_key,
                                &fact.record_version,
                                &fact.content_hash,
                                &fact.payload,
                                &now,
                                &self.run_id,
                            ],
                        )
                        .map_err(|e| SdkError::sync_failed(e.to_string()))?;
                        counts.new += 1;
                    }
                    Some(row) => {
                        let existing_hash: String = row.get(0);
                        let was_missing: bool = row.get(1);
                        if existing_hash != fact.content_hash || was_missing {
                            tx.execute(
                                &format!(
                                    "UPDATE {table} SET record_version=$2, content_hash=$3, payload=$4, \
                                     last_seen_at=$5, changed_at=$5, last_changed_run_id=$6, last_run_id=$6, \
                                     missing_since=NULL WHERE entity_key=$1"
                                ),
                                &[
                                    entity_key,
                                    &fact.record_version,
                                    &fact.content_hash,
                                    &fact.payload,
                                    &now,
                                    &self.run_id,
                                ],
                            )
                            .map_err(|e| SdkError::sync_failed(e.to_string()))?;
                            counts.changed += 1;
                        } else {
                            tx.execute(
                                &format!(
                                    "UPDATE {table} SET last_seen_at=$2, last_run_id=$3 WHERE entity_key=$1"
                                ),
                                &[entity_key, &now, &self.run_id],
                            )
                            .map_err(|e| SdkError::sync_failed(e.to_string()))?;
                        }
                    }
                }
            }
            present_by_entity.insert(entity.name.clone(), present);
        }
        if full {
            for entity in &entities_sorted {
                let table = format!("facts.{}_{}", self.connector, entity.name);
                let present = match self.explicit_present.get(&entity.name) {
                    Some(explicit) => explicit.clone(),
                    None => present_by_entity
                        .get(&entity.name)
                        .cloned()
                        .unwrap_or_default(),
                };
                let updated = tx
                    .execute(
                        &format!(
                            "UPDATE {table} SET missing_since=$2, last_run_id=$3 \
                             WHERE missing_since IS NULL AND NOT (entity_key = ANY($1))"
                        ),
                        &[&present, &now, &self.run_id],
                    )
                    .map_err(|e| SdkError::sync_failed(e.to_string()))?;
                counts.missing += updated;
            }
        }
        for (entity, entity_key) in &self.removed {
            if self.manifest.entity(entity).is_none() {
                return Err(SdkError::sync_failed(format!("unknown entity {entity}")));
            }
            let table = format!("facts.{}_{}", self.connector, entity);
            let removed = tx
                .execute(
                    &format!("DELETE FROM {table} WHERE entity_key=$1"),
                    &[&entity_key],
                )
                .map_err(|e| SdkError::sync_failed(e.to_string()))?;
            if removed > 0 {
                counts.removed += 1;
            }
        }
        let cursor_after = self
            .cursor_after
            .clone()
            .or_else(|| self.cursor_before.clone());
        let new_cursor = self.cursor_after.clone();
        tx.execute(
            "INSERT INTO facts.sync_state (connector, target_key, cursor, last_success_run_id, last_success_at, snapshot_complete) \
             VALUES ($1,$2,$3,$4,now(),true) \
             ON CONFLICT (connector, target_key) DO UPDATE SET \
             cursor = COALESCE(EXCLUDED.cursor, facts.sync_state.cursor), \
             last_success_run_id = EXCLUDED.last_success_run_id, \
             last_success_at = EXCLUDED.last_success_at, \
             snapshot_complete = true",
            &[
                &self.connector,
                &self.target_key,
                &new_cursor,
                &self.run_id,
            ],
        )
        .map_err(|e| SdkError::sync_failed(e.to_string()))?;
        self.counts = Counts {
            seen: counts.seen,
            new: counts.new,
            changed: counts.changed,
            missing: counts.missing,
            removed: counts.removed,
        };
        let counts_json = self.counts_json();
        tx.execute(
            "UPDATE core.connector_runs SET status='succeeded', finished_at=now(), cursor_after=$2, \
             counts_json=$3, error_json=NULL WHERE run_id=$1",
            &[&self.run_id, &cursor_after, &counts_json],
        )
        .map_err(|e| SdkError::sync_failed(e.to_string()))?;
        tx.commit()
            .map_err(|e| SdkError::sync_failed(format!("sync commit failed: {e}")))?;
        self.committed = true;
        Ok(SyncOutcome {
            run_id: self.run_id,
            target_key: self.target_key.clone(),
            counts: self.counts_json(),
            cursor_before: self.cursor_before.clone(),
            cursor_after,
        })
    }
}

pub fn validate_cursor(cursor: &str) -> bool {
    let Some(rest) = cursor.strip_prefix("v1:") else {
        return false;
    };
    if rest.is_empty() || rest.len() > 512 {
        return false;
    }
    let simple = rest
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'));
    let b64 = rest
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '='))
        && base64::engine::general_purpose::URL_SAFE_NO_PAD
            .decode(rest)
            .is_ok();
    simple || b64
}

pub fn encode_cursor(payload: &Value) -> String {
    format!(
        "v1:{}",
        base64::engine::general_purpose::URL_SAFE_NO_PAD
            .encode(serde_json::to_vec(payload).unwrap_or_default())
    )
}

pub fn decode_cursor(cursor: &str) -> Option<Value> {
    let rest = cursor.strip_prefix("v1:")?;
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(rest)
        .ok()?;
    serde_json::from_slice(&bytes).ok()
}

pub fn manifest_targets(manifest: &Manifest) -> Vec<Value> {
    if manifest.sync.targets.is_empty() {
        vec![json!({"type":"global","key":"global"})]
    } else {
        manifest.sync.targets.clone()
    }
}

fn target_key_of(target: &Value) -> String {
    let ty = target
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or("global");
    let key = target
        .get("key")
        .and_then(Value::as_str)
        .unwrap_or("global");
    format!("{ty}:{key}")
}

fn target_inputs(manifest: &Manifest, target: &Value) -> BTreeMap<String, Value> {
    let mut inputs = manifest.sync.inputs.clone();
    if let Some(extra) = target.get("inputs").and_then(Value::as_object) {
        for (k, v) in extra {
            inputs.insert(k.clone(), v.clone());
        }
    }
    inputs
}

fn record_run_failure(
    client: &mut Client,
    run_id: i64,
    err: &SdkError,
    target_key: &str,
    target: &Value,
) {
    let counts = json!({
        "target_key": target_key,
        "target": target,
        "seen": 0, "new": 0, "changed": 0, "missing": 0, "removed": 0,
    });
    let error = json!({"code": err.code, "message": err.message});
    let _ = client.execute(
        "UPDATE core.connector_runs SET status='failed', finished_at=now(), error_json=$2, counts_json=$3 \
         WHERE run_id=$1 AND status='running'",
        &[&run_id, &error, &counts],
    );
}

/// Run sync for every configured target (or one selected target).
pub fn run_sync(
    runtime: &Runtime,
    db_url: &str,
    source: &dyn SyncSource,
    selected_target: Option<&str>,
) -> Result<Vec<Value>, SdkError> {
    let manifest = runtime.manifest.clone();
    let connector = runtime.connector.clone();
    let mut client = connect(db_url)?;
    let lock_name = format!("sync:{connector}");
    let locked: bool = client
        .query_one("SELECT pg_try_advisory_lock(hashtext($1))", &[&lock_name])
        .map_err(|e| SdkError::internal(e.to_string()))?
        .get(0);
    if !locked {
        return Err(SdkError::sync_in_progress());
    }
    // Abandoned running runs become failed; never touch facts or cursors.
    let _ = client.execute(
        "UPDATE core.connector_runs SET status='failed', finished_at=now(), \
         error_json=$2 WHERE connector=$1 AND status='running' \
         AND started_at < now() - interval '5 minutes'",
        &[
            &connector,
            &json!({"code":"abandoned","message":"connector run abandoned"}),
        ],
    );
    let targets = manifest_targets(&manifest);
    let mut outcomes = Vec::new();
    let mut first_error: Option<SdkError> = None;
    for target in targets {
        let started = std::time::Instant::now();
        let target_key = target_key_of(&target);
        if let Some(selected) = selected_target {
            if target_key != selected && target.get("key").and_then(Value::as_str) != Some(selected)
            {
                continue;
            }
        }
        let inputs = target_inputs(&manifest, &target);
        let cursor_before: Option<String> = client
            .query_opt(
                "SELECT cursor FROM facts.sync_state WHERE connector=$1 AND target_key=$2",
                &[&connector, &target_key],
            )
            .map_err(|e| SdkError::internal(e.to_string()))?
            .and_then(|row| row.get::<_, Option<String>>(0));
        let run_id: i64 = client
            .query_one(
                "INSERT INTO core.connector_runs (connector, status, started_at, cursor_before, counts_json) \
                 VALUES ($1,'running',now(),$2,$3) RETURNING run_id",
                &[
                    &connector,
                    &cursor_before,
                    &json!({"target_key": target_key, "target": target}),
                ],
            )
            .map_err(|e| SdkError::internal(e.to_string()))?
            .get(0);
        if let Some(cursor) = &cursor_before {
            if !validate_cursor(cursor) {
                let err = SdkError::cursor_invalid("stored cursor is malformed or unknown version");
                record_run_failure(&mut client, run_id, &err, &target_key, &target);
                if first_error.is_none() {
                    first_error = Some(err);
                }
                continue;
            }
        }
        let mut ctx = SyncContext {
            connector: connector.clone(),
            manifest: manifest.clone(),
            target: target.clone(),
            target_key: target_key.clone(),
            inputs,
            run_id,
            cursor_before: cursor_before.clone(),
            cursor_after: None,
            pending: BTreeMap::new(),
            removed: Vec::new(),
            explicit_present: BTreeMap::new(),
            events: Vec::new(),
            committed: false,
            counts: Counts::default(),
        };
        let sync_client = SyncClient { runtime };
        let mut sync_error: Option<SdkError> = None;
        let mut counts = json!({});
        match source.fetch(&sync_client, &mut ctx) {
            Ok(()) => match ctx.commit(db_url) {
                Ok(outcome) => {
                    counts = outcome.counts.clone();
                    outcomes.push(outcome.to_json());
                }
                Err(err) => {
                    sync_error = Some(err.clone());
                    if first_error.is_none() {
                        first_error = Some(err);
                    }
                }
            },
            Err(err) => {
                ctx.abort(db_url, &err);
                sync_error = Some(err.clone());
                if first_error.is_none() {
                    first_error = Some(err);
                }
            }
        }
        let mut attrs: BTreeMap<String, Value> = BTreeMap::new();
        attrs.insert("connector.name".into(), json!(connector));
        attrs.insert("connector.operation".into(), json!("sync"));
        attrs.insert("connector.kind".into(), json!("sync"));
        attrs.insert(
            "target.type".into(),
            target.get("type").cloned().unwrap_or(Value::Null),
        );
        attrs.insert(
            "target.key".into(),
            target.get("key").cloned().unwrap_or(Value::Null),
        );
        attrs.insert("run.id".into(), json!(run_id));
        attrs.insert(
            "outcome".into(),
            json!(if sync_error.is_none() {
                "success"
            } else {
                "error"
            }),
        );
        attrs.insert("cursor.before".into(), json!(cursor_before));
        attrs.insert("cursor.after".into(), json!(cursor_after_for_span(&ctx)));
        for field in ["seen", "new", "changed", "missing"] {
            attrs.insert(
                format!("facts.{field}"),
                counts.get(field).cloned().unwrap_or(json!(0)),
            );
        }
        attrs.insert(
            "duration_ms".into(),
            json!(started.elapsed().as_secs_f64() * 1000.0),
        );
        if let Some(err) = &sync_error {
            attrs.insert("error.code".into(), json!(err.code));
            attrs.insert("error.retryable".into(), json!(err.retryable));
        }
        runtime.telemetry.span(
            &SyncTraceContext::from_parent(None),
            "connector.sync",
            attrs,
            started,
        );
        runtime.telemetry.incr(&format!(
            "connector_sync_runs_total{{connector=\"{}\",status=\"{}\"}}",
            connector,
            if sync_error.is_none() {
                "succeeded"
            } else {
                "failed"
            }
        ));
        runtime.telemetry.metric(
            "connector_sync_duration_ms",
            started.elapsed().as_secs_f64() * 1000.0,
        );
    }
    let _ = client.execute("SELECT pg_advisory_unlock(hashtext($1))", &[&lock_name]);
    if let Some(err) = first_error {
        return Err(err);
    }
    Ok(outcomes)
}

/// Convenience staging helper for connectors that fetch a batch and then use the SDK context.
pub fn stage_items(ctx: &mut SyncContext, items: Vec<SyncItem>) -> Result<(), SdkError> {
    let mut entity_map: BTreeMap<String, Entity> = BTreeMap::new();
    for entity in &ctx.manifest.entities {
        entity_map.insert(entity.name.clone(), entity.clone());
    }
    for item in items {
        match item {
            SyncItem::Upsert { entity, payload } => {
                ctx.upsert(
                    &entity,
                    FactRecord {
                        entity: entity.clone(),
                        stable_key: BTreeMap::new(),
                        record_version: None,
                        payload,
                        content_hash: None,
                    },
                )?;
            }
            SyncItem::Remove { entity, keys } => {
                ctx.remove(&entity, &keys)?;
            }
            SyncItem::Cursor(cursor) => {
                if !validate_cursor(&cursor) {
                    return Err(SdkError::cursor_invalid("malformed cursor"));
                }
                ctx.set_cursor(cursor);
            }
            SyncItem::Event(event) => ctx.log(event),
        }
    }
    let _ = entity_map;
    Ok(())
}

pub fn sha256_text(text: &str) -> String {
    sha256_hex(text.as_bytes())
}

fn cursor_after_for_span(ctx: &SyncContext) -> Option<String> {
    ctx.cursor_after
        .clone()
        .or_else(|| ctx.cursor_before.clone())
}
