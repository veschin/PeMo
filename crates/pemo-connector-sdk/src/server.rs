use chrono::{DateTime, Utc};
use pemo_connector_build::parse_manifest;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::auth::{check_policy, check_target_bindings, verify_runner_token, ClaimsInfo};
use crate::error::SdkError;
use crate::http::{HttpServer, Request, Response};
use crate::journal;
use crate::ops::{ConnectorHooks, Priority, Runtime};
use crate::store::{connect, jsonb_row};
use crate::sync::{run_sync, SyncSource};
use crate::telemetry::{Telemetry, TraceContext};

#[derive(Clone, Debug)]
pub struct ConnectorConfig {
    pub addr: String,
    pub db_url: String,
    pub secret: String,
    pub trigger_token: String,
    pub upstream_token: String,
    pub upstream_host: Option<String>,
    pub base_url: Option<String>,
    pub action_lease_secs: i64,
    pub max_concurrent: usize,
    pub endpoint_timeout: Duration,
    pub telemetry_file: Option<String>,
    pub telemetry_disabled: bool,
}

impl Default for ConnectorConfig {
    fn default() -> Self {
        Self {
            addr: "0.0.0.0:8080".into(),
            db_url: "postgres://pemo:pemo@postgres:5432/pemo".into(),
            secret: "pemo-dev-secret".into(),
            trigger_token: "pemo-trigger-token".into(),
            upstream_token: "pemo-fixture-token".into(),
            upstream_host: None,
            base_url: None,
            action_lease_secs: 30,
            max_concurrent: 8,
            endpoint_timeout: Duration::from_secs(30),
            telemetry_file: None,
            telemetry_disabled: false,
        }
    }
}

impl ConnectorConfig {
    pub fn from_env() -> Self {
        let mut config = Self::default();
        if let Ok(v) = std::env::var("PEMO_CONNECTOR_ADDR") {
            config.addr = v;
        }
        if let Ok(v) = std::env::var("DATABASE_URL") {
            config.db_url = v;
        }
        if let Ok(v) = std::env::var("PEMO_INTERNAL_SECRET") {
            config.secret = v;
        }
        if let Ok(v) = std::env::var("PEMO_TRIGGER_TOKEN") {
            config.trigger_token = v;
        }
        if let Ok(v) = std::env::var("PEMO_UPSTREAM_TOKEN") {
            config.upstream_token = v;
        }
        if let Ok(v) = std::env::var("PEMO_UPSTREAM_HOST") {
            if !v.is_empty() {
                config.upstream_host = Some(v);
            }
        }
        if let Ok(v) = std::env::var("PEMO_BASE_URL") {
            if !v.is_empty() {
                config.base_url = Some(v);
            }
        }
        if let Ok(v) = std::env::var("PEMO_ACTION_LEASE_SECS") {
            if let Ok(secs) = v.parse() {
                config.action_lease_secs = secs;
            }
        }
        if let Ok(v) = std::env::var("PEMO_MAX_CONCURRENT_CALLS") {
            if let Ok(n) = v.parse() {
                config.max_concurrent = n;
            }
        }
        if let Ok(v) = std::env::var("PEMO_OPERATION_TIMEOUT_SECS") {
            if let Ok(secs) = v.parse::<u64>() {
                config.endpoint_timeout = Duration::from_secs(secs);
            }
        }
        if let Ok(v) = std::env::var("PEMO_TELEMETRY_FILE") {
            if !v.is_empty() {
                config.telemetry_file = Some(v);
            }
        }
        if let Ok(v) = std::env::var("PEMO_TELEMETRY_DISABLED") {
            config.telemetry_disabled = matches!(v.trim(), "1" | "true" | "yes");
        }
        config
    }
}

pub struct ConnectorSpec {
    pub manifest_yaml: String,
    pub ddl_sql: String,
    pub hooks: Arc<dyn ConnectorHooks>,
    pub sync_source: Arc<dyn SyncSource>,
    pub base_url: Option<String>,
}

pub struct ServerState {
    pub runtime: Arc<Runtime>,
    pub config: ConnectorConfig,
    pub sync_source: Arc<dyn SyncSource>,
    pub telemetry: Arc<Telemetry>,
}

pub struct ConnectorHandle {
    pub addr: std::net::SocketAddr,
    pub runtime: Arc<Runtime>,
    pub config: ConnectorConfig,
    pub telemetry: Arc<Telemetry>,
    pub sync_source: Arc<dyn SyncSource>,
    pub db_url: String,
    _server: HttpServer,
}

impl ConnectorHandle {
    pub fn run_sync(&self, target: Option<&str>) -> Result<Vec<Value>, SdkError> {
        run_sync(
            &self.runtime,
            &self.db_url,
            self.sync_source.as_ref(),
            target,
        )
    }
}

fn apply_ddl(db_url: &str, ddl: &str) -> Result<(), SdkError> {
    let mut client = connect(db_url)?;
    let storage = include_str!("../../../docs/contracts/storage.sql");
    let mut tx = client
        .transaction()
        .map_err(|e| SdkError::internal(format!("cannot start schema transaction: {e}")))?;
    tx.query_one(
        "SELECT pg_advisory_xact_lock(hashtext($1))",
        &[&"pemo-schema-init"],
    )
    .map_err(|e| SdkError::internal(format!("cannot lock schema init: {e}")))?;
    tx.batch_execute(storage)
        .map_err(|e| SdkError::internal(format!("cannot apply core schema: {e}")))?;
    if !ddl.trim().is_empty() {
        tx.batch_execute(ddl)
            .map_err(|e| SdkError::internal(format!("cannot apply connector DDL: {e}")))?;
    }
    tx.commit()
        .map_err(|e| SdkError::internal(format!("cannot commit schema: {e}")))?;
    Ok(())
}

fn build_runtime(
    spec: &ConnectorSpec,
    config: &ConnectorConfig,
) -> Result<(Arc<Runtime>, Arc<Telemetry>), SdkError> {
    let value: Value = serde_yaml::from_str(&spec.manifest_yaml)
        .map_err(|e| SdkError::manifest_invalid(format!("invalid manifest YAML: {e}")))?;
    let manifest = parse_manifest(&value).map_err(|e| {
        SdkError::manifest_invalid(format!("{}: {} (at {})", e.code, e.message, e.path))
    })?;
    let telemetry = Arc::new(if config.telemetry_disabled {
        Telemetry::disabled()
    } else {
        Telemetry::new(config.telemetry_file.clone())
    });
    let base_url = config
        .base_url
        .clone()
        .or_else(|| spec.base_url.clone())
        .or_else(|| manifest.base_url.clone());
    let runtime = Runtime::new(
        manifest,
        crate::ops::RuntimeOptions {
            base_url,
            upstream_token: config.upstream_token.clone(),
            upstream_host: config.upstream_host.clone(),
            hooks: spec.hooks.clone(),
            telemetry: telemetry.clone(),
            max_concurrent: config.max_concurrent,
            timeout: config.endpoint_timeout,
        },
    );
    Ok((Arc::new(runtime), telemetry))
}

pub fn start_connector(
    spec: ConnectorSpec,
    config: ConnectorConfig,
) -> Result<ConnectorHandle, SdkError> {
    let (runtime, telemetry) = build_runtime(&spec, &config)?;
    apply_ddl(&config.db_url, &spec.ddl_sql)?;
    let state = Arc::new(ServerState {
        runtime: runtime.clone(),
        config: config.clone(),
        sync_source: spec.sync_source,
        telemetry: telemetry.clone(),
    });
    let handler_state = state.clone();
    let handler = move |req: &Request| handle_request(&handler_state, req);
    let server = HttpServer::start(&config.addr, handler)
        .map_err(|e| SdkError::internal(format!("cannot bind {}: {e}", config.addr)))?;
    let addr = server.addr;
    let sync_source = state.sync_source.clone();
    Ok(ConnectorHandle {
        addr,
        runtime,
        config: config.clone(),
        telemetry,
        sync_source,
        db_url: config.db_url,
        _server: server,
    })
}

fn bearer(req: &Request) -> Option<String> {
    req.header("authorization")
        .and_then(|value| value.strip_prefix("Bearer "))
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

fn require_claims(state: &ServerState, req: &Request) -> Result<ClaimsInfo, SdkError> {
    let token =
        bearer(req).ok_or_else(|| SdkError::unauthorized("missing Authorization bearer token"))?;
    let now = Utc::now().timestamp().max(0) as u64;
    verify_runner_token(&state.config.secret, &token, now)
}

fn require_admin(state: &ServerState, req: &Request) -> Result<(), SdkError> {
    let token =
        bearer(req).ok_or_else(|| SdkError::unauthorized("missing Authorization bearer token"))?;
    if token == state.config.trigger_token {
        return Ok(());
    }
    let now = Utc::now().timestamp().max(0) as u64;
    verify_runner_token(&state.config.secret, &token, now).map(|_| ())
}

fn with_headers(status: u16, body: Value, trace_id: &str) -> Response {
    let mut response = Response::json(status, body);
    response.headers.push((
        "X-Request-Id".into(),
        uuid::Uuid::new_v4().simple().to_string(),
    ));
    response.headers.push((
        "traceparent".into(),
        format!("00-{trace_id}-0000000000000001-01"),
    ));
    response
}

fn method_not_allowed() -> Response {
    let err = SdkError::new(405, "method_not_allowed", "method not allowed", false, 0);
    Response::json(405, err.to_json())
}

fn normalize_request_target(request_target: &Value, claim_target: &Value) -> Result<(), SdkError> {
    let Some(obj) = request_target.as_object() else {
        return Err(SdkError::invalid_field(
            "target",
            "target must be an object",
        ));
    };
    let claim_type = claim_target
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or("");
    let claim_key = claim_target
        .get("key")
        .and_then(Value::as_str)
        .unwrap_or("");
    let (request_type, request_key) =
        if let (Some(ty), Some(key)) = (obj.get("type").and_then(Value::as_str), obj.get("key")) {
            (ty.to_string(), scalar_text(key))
        } else if let Some(repo) = obj.get("repository") {
            ("repository".to_string(), scalar_text(repo))
        } else if let Some(space) = obj.get("space") {
            ("space".to_string(), scalar_text(space))
        } else if let Some(key) = obj.get("key") {
            (claim_type.to_string(), scalar_text(key))
        } else {
            return Err(SdkError::invalid_field(
                "target",
                "target must contain type/key or repository/space",
            ));
        };
    if request_type != claim_type || request_key != claim_key {
        return Err(SdkError::target_mismatch(
            "request target does not match the authenticated job target",
        ));
    }
    for (field, value) in obj {
        if matches!(field.as_str(), "type" | "key" | "repository" | "space") {
            continue;
        }
        let Some(claim_value) = claim_target.get(field) else {
            return Err(SdkError::target_mismatch(format!(
                "request target field {field} is not in the authenticated target"
            )));
        };
        if scalar_text(value) != scalar_text(claim_value) {
            return Err(SdkError::target_mismatch(format!(
                "request target field {field} does not match the authenticated target"
            )));
        }
    }
    Ok(())
}

fn scalar_text(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        Value::Bool(b) => b.to_string(),
        other => serde_json::to_string(other).unwrap_or_default(),
    }
}

struct OperationSpan<'a> {
    trace: &'a TraceContext,
    claims: &'a ClaimsInfo,
    op_name: &'a str,
    kind: &'a str,
    target: &'a Value,
    started: Instant,
}

impl OperationSpan<'_> {
    fn record(&self, state: &ServerState, outcome: &str, error: Option<&SdkError>) {
        let mut attributes: BTreeMap<String, Value> = BTreeMap::new();
        attributes.insert("connector.name".into(), json!(state.runtime.connector));
        attributes.insert("connector.operation".into(), json!(self.op_name));
        attributes.insert("connector.kind".into(), json!(self.kind));
        attributes.insert(
            "target.type".into(),
            self.target.get("type").cloned().unwrap_or(Value::Null),
        );
        attributes.insert(
            "target.key".into(),
            self.target.get("key").cloned().unwrap_or(Value::Null),
        );
        attributes.insert("outcome".into(), json!(outcome));
        attributes.insert(
            "duration_ms".into(),
            json!(self.started.elapsed().as_secs_f64() * 1000.0),
        );
        attributes.insert("job.id".into(), json!(self.claims.job_id));
        if let Some(err) = error {
            attributes.insert("error.code".into(), json!(err.code));
            attributes.insert("error.retryable".into(), json!(err.retryable));
        }
        state
            .telemetry
            .span(self.trace, "connector.operation", attributes, self.started);
        state.telemetry.metric(
            &format!(
                "connector_operation_duration_ms{{connector=\"{}\",operation=\"{}\",outcome=\"{}\"}}",
                state.runtime.connector, self.op_name, outcome
            ),
            self.started.elapsed().as_secs_f64() * 1000.0,
        );
    }
}

fn record_operation_error(
    state: &Arc<ServerState>,
    trace: &TraceContext,
    claims: &ClaimsInfo,
    op: &pemo_connector_build::Operation,
    started: Instant,
    err: &SdkError,
) {
    let span = OperationSpan {
        trace,
        claims,
        op_name: &op.name,
        kind: if op.kind == "mutation" {
            "mutation"
        } else {
            "read"
        },
        target: &claims.target,
        started,
    };
    span.record(state, "error", Some(err));
}

fn handle_operation(state: &Arc<ServerState>, req: &Request, op_name: &str) -> Response {
    let started = Instant::now();
    let trace = TraceContext::from_parent(req.header("traceparent"));
    let claims = match require_claims(state, req) {
        Ok(claims) => claims,
        Err(err) => return with_headers(err.status, err.to_json(), &trace.trace_id),
    };
    let op = match state.runtime.operation(op_name) {
        Ok(op) => op.clone(),
        Err(err) => return with_headers(err.status, err.to_json(), &trace.trace_id),
    };
    let body = match req.json() {
        Ok(body) => body,
        Err(message) => {
            let err = SdkError::invalid_input(message);
            record_operation_error(state, &trace, &claims, &op, started, &err);
            return with_headers(err.status, err.to_json(), &trace.trace_id);
        }
    };
    let Some(obj) = body.as_object() else {
        let err = SdkError::invalid_input("request body must be a JSON object");
        record_operation_error(state, &trace, &claims, &op, started, &err);
        return with_headers(err.status, err.to_json(), &trace.trace_id);
    };
    for key in obj.keys() {
        if !matches!(key.as_str(), "target" | "input") {
            let err =
                SdkError::invalid_field(key, "unknown request field (allowed: target, input)");
            record_operation_error(state, &trace, &claims, &op, started, &err);
            return with_headers(err.status, err.to_json(), &trace.trace_id);
        }
    }
    let Some(request_target) = obj.get("target") else {
        let err = SdkError::invalid_field("target", "target is required");
        record_operation_error(state, &trace, &claims, &op, started, &err);
        return with_headers(err.status, err.to_json(), &trace.trace_id);
    };
    let Some(raw_input) = obj.get("input") else {
        let err = SdkError::invalid_field("input", "input is required");
        record_operation_error(state, &trace, &claims, &op, started, &err);
        return with_headers(err.status, err.to_json(), &trace.trace_id);
    };
    if let Err(err) = normalize_request_target(request_target, &claims.target) {
        record_operation_error(state, &trace, &claims, &op, started, &err);
        return with_headers(err.status, err.to_json(), &trace.trace_id);
    }
    if let Err(err) = check_policy(&state.runtime.manifest, &op, &claims.recipe, &claims.target) {
        record_operation_error(state, &trace, &claims, &op, started, &err);
        return with_headers(err.status, err.to_json(), &trace.trace_id);
    }
    let input = match state.runtime.validate_input(&op, raw_input) {
        Ok(input) => input,
        Err(err) => {
            record_operation_error(state, &trace, &claims, &op, started, &err);
            return with_headers(err.status, err.to_json(), &trace.trace_id);
        }
    };
    if let Err(err) = check_target_bindings(&op, &input, &claims.target) {
        record_operation_error(state, &trace, &claims, &op, started, &err);
        return with_headers(err.status, err.to_json(), &trace.trace_id);
    }
    if let Err(err) = state
        .runtime
        .hooks
        .validate_operation(&op, &input, &claims.target)
    {
        record_operation_error(state, &trace, &claims, &op, started, &err);
        return with_headers(err.status, err.to_json(), &trace.trace_id);
    }
    if op.kind == "mutation" {
        let header_name = op
            .idempotency
            .as_ref()
            .map(|spec| spec.header.as_str())
            .unwrap_or("X-Idempotency-Key");
        let key = req.header(header_name).unwrap_or("").trim().to_string();
        if key.is_empty() || key.len() > 200 || !key.is_ascii() {
            let err = SdkError::idempotency_key_required();
            record_operation_error(state, &trace, &claims, &op, started, &err);
            return with_headers(err.status, err.to_json(), &trace.trace_id);
        }
        match journal::execute_mutation(
            &state.runtime,
            &state.config.db_url,
            state.config.action_lease_secs,
            &claims,
            &journal::MutationRequest {
                op: &op,
                input: &input,
                target: &claims.target,
                idem_key: &key,
                trace: &trace,
            },
        ) {
            Ok(outcome) => {
                let span = OperationSpan {
                    trace: &trace,
                    claims: &claims,
                    op_name: &op.name,
                    kind: "mutation",
                    target: &claims.target,
                    started,
                };
                span.record(
                    state,
                    if outcome.replayed {
                        "replayed"
                    } else {
                        "success"
                    },
                    None,
                );
                with_headers(
                    outcome.status,
                    json!({
                        "data": outcome.data,
                        "external_id": outcome.external_id,
                        "replayed": outcome.replayed,
                        "audit_id": outcome.audit_id,
                        "trace_id": outcome.trace_id,
                    }),
                    &trace.trace_id,
                )
            }
            Err(err) => {
                let span = OperationSpan {
                    trace: &trace,
                    claims: &claims,
                    op_name: &op.name,
                    kind: "mutation",
                    target: &claims.target,
                    started,
                };
                span.record(state, "error", Some(&err));
                with_headers(err.status, err.to_json(), &trace.trace_id)
            }
        }
    } else {
        match state.runtime.execute_read_with_input(
            &op.name,
            &input,
            &claims.target,
            &trace,
            Priority::Normal,
        ) {
            Ok(result) => {
                let span = OperationSpan {
                    trace: &trace,
                    claims: &claims,
                    op_name: &op.name,
                    kind: "read",
                    target: &claims.target,
                    started,
                };
                span.record(state, "success", None);
                let data = if result.list {
                    json!({"items": result.data, "next_cursor": null})
                } else {
                    result.data
                };
                with_headers(
                    200,
                    json!({"data": data, "replayed": false, "trace_id": trace.trace_id}),
                    &trace.trace_id,
                )
            }
            Err(err) => {
                let span = OperationSpan {
                    trace: &trace,
                    claims: &claims,
                    op_name: &op.name,
                    kind: "read",
                    target: &claims.target,
                    started,
                };
                span.record(state, "error", Some(&err));
                with_headers(err.status, err.to_json(), &trace.trace_id)
            }
        }
    }
}

fn handle_facts(state: &Arc<ServerState>, req: &Request, entity: &str) -> Response {
    let trace = TraceContext::from_parent(req.header("traceparent"));
    if let Err(err) = require_claims(state, req) {
        return with_headers(err.status, err.to_json(), &trace.trace_id);
    }
    let Some(entity_spec) = state.runtime.manifest.entity(entity) else {
        let err = SdkError::not_found(format!("unknown entity {entity}"));
        return with_headers(err.status, err.to_json(), &trace.trace_id);
    };
    let allowed = ["target", "since", "change_kind", "limit", "cursor"];
    for key in req.query.keys() {
        if !allowed.contains(&key.as_str()) {
            let err = SdkError::invalid_field(&format!("query.{key}"), "unknown query parameter");
            return with_headers(err.status, err.to_json(), &trace.trace_id);
        }
    }
    let target = req.query.get("target").cloned();
    let change_kind = req.query.get("change_kind").cloned();
    if let Some(kind) = &change_kind {
        if !matches!(kind.as_str(), "new" | "changed" | "unchanged" | "missing") {
            let err = SdkError::invalid_field("query.change_kind", "invalid change_kind value");
            return with_headers(err.status, err.to_json(), &trace.trace_id);
        }
    }
    let since: Option<DateTime<Utc>> = match req.query.get("since") {
        Some(text) => match DateTime::parse_from_rfc3339(text) {
            Ok(dt) => Some(dt.with_timezone(&Utc)),
            Err(_) => {
                let err = SdkError::invalid_field("query.since", "since must be RFC3339");
                return with_headers(err.status, err.to_json(), &trace.trace_id);
            }
        },
        None => None,
    };
    let limit: i64 = match req.query.get("limit") {
        Some(text) => match text.parse::<i64>() {
            Ok(n) if (1..=1000).contains(&n) => n,
            _ => {
                let err = SdkError::invalid_field("query.limit", "limit must be 1..=1000");
                return with_headers(err.status, err.to_json(), &trace.trace_id);
            }
        },
        None => 100,
    };
    let cursor = req.query.get("cursor").cloned();
    if let Some(c) = &cursor {
        if c.is_empty() || c.len() > 300 {
            let err = SdkError::invalid_field("query.cursor", "invalid cursor");
            return with_headers(err.status, err.to_json(), &trace.trace_id);
        }
    }
    let view = format!(
        "facts.{}_{}_v{}",
        state.runtime.connector,
        entity_spec.name,
        state.runtime.manifest.major_version()
    );
    let sql = format!(
        "SELECT to_jsonb(v) AS row FROM {view} v WHERE \
         ($1::text IS NULL OR v.target_key = $1) AND \
         ($2::text IS NULL OR v.change_kind = $2) AND \
         ($3::timestamptz IS NULL OR v.changed_at >= $3) AND \
         ($4::text IS NULL OR v.entity_key > $4) \
         ORDER BY v.entity_key LIMIT $5"
    );
    let mut client = match connect(&state.config.db_url) {
        Ok(client) => client,
        Err(err) => return with_headers(err.status, err.to_json(), &trace.trace_id),
    };
    let rows = match client.query(
        &sql,
        &[&target, &change_kind, &since, &cursor, &(limit + 1)],
    ) {
        Ok(rows) => rows,
        Err(e) => {
            let err = SdkError::internal(format!("facts query failed: {e}"));
            return with_headers(err.status, err.to_json(), &trace.trace_id);
        }
    };
    let mut items: Vec<Value> = rows.iter().map(jsonb_row).collect();
    let next_cursor = if items.len() as i64 > limit {
        items.truncate(limit as usize);
        items
            .last()
            .and_then(|row| row.get("entity_key"))
            .and_then(Value::as_str)
            .map(str::to_string)
    } else {
        None
    };
    with_headers(
        200,
        json!({"items": items, "next_cursor": next_cursor}),
        &trace.trace_id,
    )
}

const LINK_TYPES: [&str; 5] = [
    "service_repository",
    "finding_repository",
    "page_rag_document",
    "task_repository",
    "repository_scope",
];

fn handle_links(state: &Arc<ServerState>, req: &Request) -> Response {
    let trace = TraceContext::from_parent(req.header("traceparent"));
    if let Err(err) = require_claims(state, req) {
        return with_headers(err.status, err.to_json(), &trace.trace_id);
    }
    let allowed = [
        "from_type",
        "from_id",
        "link_type",
        "to_type",
        "to_id",
        "limit",
        "cursor",
    ];
    for key in req.query.keys() {
        if !allowed.contains(&key.as_str()) {
            let err = SdkError::invalid_field(&format!("query.{key}"), "unknown query parameter");
            return with_headers(err.status, err.to_json(), &trace.trace_id);
        }
    }
    if let Some(link_type) = req.query.get("link_type") {
        if !LINK_TYPES.contains(&link_type.as_str()) {
            let err = SdkError::not_found(format!("unknown link type {link_type}"));
            return with_headers(err.status, err.to_json(), &trace.trace_id);
        }
    }
    let limit: i64 = match req.query.get("limit") {
        Some(text) => match text.parse::<i64>() {
            Ok(n) if (1..=1000).contains(&n) => n,
            _ => {
                let err = SdkError::invalid_field("query.limit", "limit must be 1..=1000");
                return with_headers(err.status, err.to_json(), &trace.trace_id);
            }
        },
        None => 100,
    };
    let offset: i64 = match req.query.get("cursor") {
        Some(text) => match text.parse::<i64>() {
            Ok(n) if n >= 0 => n,
            _ => {
                let err = SdkError::invalid_field("query.cursor", "invalid cursor");
                return with_headers(err.status, err.to_json(), &trace.trace_id);
            }
        },
        None => 0,
    };
    let filter_count = ["from_type", "from_id", "link_type", "to_type", "to_id"]
        .iter()
        .filter(|key| req.query.contains_key(**key))
        .count();
    let from_type = req.query.get("from_type").cloned();
    let from_id = req.query.get("from_id").cloned();
    let link_type = req.query.get("link_type").cloned();
    let to_type = req.query.get("to_type").cloned();
    let to_id = req.query.get("to_id").cloned();
    let sql = "SELECT to_jsonb(l) AS row FROM core.entity_links l WHERE \
        ($1::text IS NULL OR l.from_type = $1) AND \
        ($2::text IS NULL OR l.from_id = $2) AND \
        ($3::text IS NULL OR l.link_type = $3) AND \
        ($4::text IS NULL OR l.to_type = $4) AND \
        ($5::text IS NULL OR l.to_id = $5) \
        ORDER BY l.from_type, l.from_id, l.link_type, l.to_type, l.to_id \
        LIMIT $6 OFFSET $7";
    let mut client = match connect(&state.config.db_url) {
        Ok(client) => client,
        Err(err) => return with_headers(err.status, err.to_json(), &trace.trace_id),
    };
    let rows = match client.query(
        sql,
        &[
            &from_type,
            &from_id,
            &link_type,
            &to_type,
            &to_id,
            &(limit + 1),
            &offset,
        ],
    ) {
        Ok(rows) => rows,
        Err(e) => {
            let err = SdkError::internal(format!("links query failed: {e}"));
            return with_headers(err.status, err.to_json(), &trace.trace_id);
        }
    };
    let mut items: Vec<Value> = rows.iter().map(jsonb_row).collect();
    if items.is_empty() && filter_count > 0 {
        let err = SdkError::not_found("no link matches the query");
        return with_headers(err.status, err.to_json(), &trace.trace_id);
    }
    let more = items.len() as i64 > limit;
    if more {
        items.truncate(limit as usize);
    }
    let next_cursor = if more {
        Some((offset + limit).to_string())
    } else {
        None
    };
    with_headers(
        200,
        json!({"items": items, "next_cursor": next_cursor}),
        &trace.trace_id,
    )
}

fn handle_sync(state: &Arc<ServerState>, req: &Request) -> Response {
    let trace = TraceContext::from_parent(req.header("traceparent"));
    if let Err(err) = require_admin(state, req) {
        return with_headers(err.status, err.to_json(), &trace.trace_id);
    }
    let target = if req.body.is_empty() {
        None
    } else {
        match req.json() {
            Ok(value) => value
                .get("target")
                .and_then(Value::as_str)
                .map(str::to_string),
            Err(message) => {
                let err = SdkError::invalid_input(message);
                return with_headers(err.status, err.to_json(), &trace.trace_id);
            }
        }
    };
    match run_sync(
        &state.runtime,
        &state.config.db_url,
        state.sync_source.as_ref(),
        target.as_deref(),
    ) {
        Ok(runs) => with_headers(200, json!({"ok": true, "runs": runs}), &trace.trace_id),
        Err(err) => with_headers(err.status, err.to_json(), &trace.trace_id),
    }
}

pub fn handle_request(state: &Arc<ServerState>, req: &Request) -> Response {
    let trace = TraceContext::from_parent(req.header("traceparent"));
    let path = req.path.as_str();
    if path == "/healthz" {
        if req.method != "GET" {
            return method_not_allowed();
        }
        return Response::json(200, json!({"ok": true}));
    }
    if path == "/v1/operations" {
        if req.method != "GET" {
            return method_not_allowed();
        }
        if let Err(err) = require_claims(state, req) {
            return with_headers(err.status, err.to_json(), &trace.trace_id);
        }
        let mut ops = Vec::new();
        let mut names: Vec<&str> = state
            .runtime
            .manifest
            .operations
            .iter()
            .map(|op| op.name.as_str())
            .collect();
        names.sort();
        for name in names {
            let op = state.runtime.manifest.operation(name).unwrap();
            ops.push(json!({
                "name": op.name,
                "kind": op.kind,
                "method": op.method,
                "path": op.path,
                "permissions": op.permissions,
                "target_scope": op.target_scope,
                "idempotent": op.kind == "mutation",
                "input": op.input.keys().collect::<Vec<_>>(),
                "list": op.output.list(),
            }));
        }
        return with_headers(200, json!({"operations": ops}), &trace.trace_id);
    }
    if let Some(op_name) = path.strip_prefix("/v1/operations/") {
        if op_name.is_empty() || op_name.contains('/') {
            return with_headers(
                404,
                SdkError::not_found("unknown path").to_json(),
                &trace.trace_id,
            );
        }
        if req.method != "POST" {
            return method_not_allowed();
        }
        return handle_operation(state, req, op_name);
    }
    if let Some(entity) = path.strip_prefix("/v1/facts/") {
        if entity.is_empty() || entity.contains('/') {
            return with_headers(
                404,
                SdkError::not_found("unknown path").to_json(),
                &trace.trace_id,
            );
        }
        if req.method != "GET" {
            return method_not_allowed();
        }
        return handle_facts(state, req, entity);
    }
    if path == "/v1/links" {
        if req.method != "GET" {
            return method_not_allowed();
        }
        return handle_links(state, req);
    }
    if path == "/v1/sync" {
        if req.method != "POST" {
            return method_not_allowed();
        }
        return handle_sync(state, req);
    }
    if path == "/v1/_telemetry" {
        if req.method != "GET" {
            return method_not_allowed();
        }
        if let Err(err) = require_admin(state, req) {
            return with_headers(err.status, err.to_json(), &trace.trace_id);
        }
        return with_headers(200, state.telemetry.snapshot(), &trace.trace_id);
    }
    with_headers(
        404,
        SdkError::not_found("unknown path").to_json(),
        &trace.trace_id,
    )
}
