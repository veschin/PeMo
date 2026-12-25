use pemo_connector_build::{FieldSpec, Manifest, Operation, OutputSpec};
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use crate::error::SdkError;
use crate::http::{self, ClientError};
use crate::store::{canonical_json, field_type_name, value_matches_type};
use crate::telemetry::{Telemetry, TraceContext};

pub trait ConnectorHooks: Send + Sync {
    fn transform_wire(&self, _entity: Option<&str>, _field: &str, value: Value) -> Value {
        value
    }

    fn validate_operation(
        &self,
        _op: &Operation,
        _input: &Value,
        _target: &Value,
    ) -> Result<(), SdkError> {
        Ok(())
    }
}

pub struct DefaultHooks;

impl ConnectorHooks for DefaultHooks {}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Priority {
    High = 0,
    Normal = 1,
    Low = 2,
}

struct Waiter {
    seq: u64,
    priority: Priority,
}

struct SchedState {
    active_global: usize,
    active_per_op: HashMap<String, usize>,
    waiters: Vec<Waiter>,
    seq: u64,
}

pub struct Scheduler {
    state: Mutex<SchedState>,
    cv: Condvar,
    max_global: usize,
    max_wait: Duration,
}

pub struct Permit {
    scheduler: Arc<Scheduler>,
    operation: String,
}

impl Drop for Permit {
    fn drop(&mut self) {
        let mut state = self
            .scheduler
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        state.active_global = state.active_global.saturating_sub(1);
        if let Some(counter) = state.active_per_op.get_mut(&self.operation) {
            *counter = counter.saturating_sub(1);
        }
        self.scheduler.cv.notify_all();
    }
}

impl Scheduler {
    pub fn new(max_global: usize) -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(SchedState {
                active_global: 0,
                active_per_op: HashMap::new(),
                waiters: Vec::new(),
                seq: 0,
            }),
            cv: Condvar::new(),
            max_global: max_global.max(1),
            max_wait: Duration::from_secs(30),
        })
    }

    pub fn acquire(
        self: &Arc<Self>,
        operation: &str,
        max_op: usize,
        priority: Priority,
    ) -> Result<Permit, SdkError> {
        let max_op = max_op.max(1);
        let started = Instant::now();
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let seq = state.seq;
        state.seq += 1;
        let waiter = Waiter { seq, priority };
        let index = state
            .waiters
            .iter()
            .position(|w| (w.priority, w.seq) > (waiter.priority, waiter.seq))
            .unwrap_or(state.waiters.len());
        state.waiters.insert(index, waiter);
        loop {
            let Some(my_index) = state.waiters.iter().position(|w| w.seq == seq) else {
                return Err(SdkError::rate_limited(1000));
            };
            let elapsed = started.elapsed();
            if elapsed >= self.max_wait {
                state.waiters.remove(my_index);
                self.cv.notify_all();
                return Err(SdkError::rate_limited(1000));
            }
            let my_turn = state.waiters.first().map(|w| w.seq == seq).unwrap_or(false);
            let global_ok = state.active_global < self.max_global;
            let op_active = *state.active_per_op.get(operation).unwrap_or(&0);
            let op_ok = op_active < max_op;
            if my_turn && global_ok && op_ok {
                state.waiters.remove(my_index);
                state.active_global += 1;
                *state
                    .active_per_op
                    .entry(operation.to_string())
                    .or_insert(0) += 1;
                self.cv.notify_all();
                return Ok(Permit {
                    scheduler: self.clone(),
                    operation: operation.to_string(),
                });
            }
            let remaining = self.max_wait.saturating_sub(elapsed);
            let wait_for = remaining.min(Duration::from_millis(25));
            let (guard, _) = self
                .cv
                .wait_timeout(state, wait_for)
                .unwrap_or_else(|e| e.into_inner());
            state = guard;
        }
    }

    pub fn queue_depth(&self) -> usize {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .waiters
            .len()
    }
}

#[derive(Clone)]
pub struct Runtime {
    pub manifest: Arc<Manifest>,
    pub connector: String,
    pub base_url: String,
    pub upstream_token: String,
    pub upstream_host: Option<String>,
    pub hooks: Arc<dyn ConnectorHooks>,
    pub telemetry: Arc<Telemetry>,
    pub scheduler: Arc<Scheduler>,
    pub timeout: Duration,
}

pub struct ReadResult {
    pub data: Value,
    pub list: bool,
}

pub struct ExternalReply {
    pub wire: Value,
    pub status: u16,
}

pub struct RuntimeOptions {
    pub base_url: Option<String>,
    pub upstream_token: String,
    pub upstream_host: Option<String>,
    pub hooks: Arc<dyn ConnectorHooks>,
    pub telemetry: Arc<Telemetry>,
    pub max_concurrent: usize,
    pub timeout: Duration,
}

impl Runtime {
    pub fn new(manifest: Manifest, options: RuntimeOptions) -> Self {
        let connector = manifest.name.clone();
        let base_url = options
            .base_url
            .or_else(|| manifest.base_url.clone())
            .unwrap_or_default()
            .trim_end_matches('/')
            .to_string();
        Self {
            manifest: Arc::new(manifest),
            connector,
            base_url,
            upstream_token: options.upstream_token,
            upstream_host: options.upstream_host,
            hooks: options.hooks,
            telemetry: options.telemetry,
            scheduler: Scheduler::new(options.max_concurrent),
            timeout: options.timeout,
        }
    }

    pub fn operation(&self, name: &str) -> Result<&Operation, SdkError> {
        self.manifest
            .operation(name)
            .ok_or_else(|| SdkError::unknown_operation(name))
    }

    pub fn validate_input(&self, op: &Operation, input: &Value) -> Result<Value, SdkError> {
        let Some(obj) = input.as_object() else {
            return Err(SdkError::invalid_field("input", "input must be an object"));
        };
        for key in obj.keys() {
            if !op.input.contains_key(key) {
                return Err(SdkError::invalid_field(
                    &format!("input.{key}"),
                    "unknown input field",
                ));
            }
        }
        let mut out = Map::new();
        for (name, spec) in &op.input {
            match obj.get(name) {
                Some(value) if !value.is_null() => {
                    if !value_matches_type(&spec.ty, value) {
                        return Err(SdkError::invalid_field(
                            &format!("input.{name}"),
                            &format!("expected type {}", field_type_name(&spec.ty)),
                        ));
                    }
                    out.insert(name.clone(), value.clone());
                }
                _ => {
                    if let Some(default) = &spec.default {
                        out.insert(name.clone(), default.clone());
                    } else if spec.required {
                        return Err(SdkError::invalid_field(
                            &format!("input.{name}"),
                            "missing required input field",
                        ));
                    }
                }
            }
        }
        Ok(Value::Object(out))
    }

    fn encode_component(value: &str) -> String {
        let mut out = String::with_capacity(value.len());
        for byte in value.as_bytes() {
            if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
                out.push(*byte as char);
            } else {
                out.push_str(&format!("%{byte:02X}"));
            }
        }
        out
    }

    fn scalar_text(value: &Value) -> String {
        match value {
            Value::String(s) => s.clone(),
            Value::Number(n) => n.to_string(),
            Value::Bool(b) => b.to_string(),
            Value::Null => String::new(),
            other => canonical_json(other),
        }
    }

    pub fn build_external_request(&self, op: &Operation, input: &Value) -> (String, Option<Value>) {
        let mut path = op.path.clone();
        let mut path_fields = Vec::new();
        for name in op.input.keys() {
            let placeholder = format!("{{{name}}}");
            if path.contains(&placeholder) {
                path_fields.push(name.clone());
                let text = input.get(name).map(Self::scalar_text).unwrap_or_default();
                path = path.replace(&placeholder, &Self::encode_component(&text));
            }
        }
        if op.method == "GET" {
            let mut query = Vec::new();
            for name in op.input.keys() {
                if path_fields.contains(name) {
                    continue;
                }
                if let Some(value) = input.get(name) {
                    if !value.is_null() {
                        query.push(format!(
                            "{name}={}",
                            Self::encode_component(&Self::scalar_text(value))
                        ));
                    }
                }
            }
            if !query.is_empty() {
                path.push('?');
                path.push_str(&query.join("&"));
            }
            (path, None)
        } else {
            let mut body = Map::new();
            for (name, value) in input.as_object().into_iter().flatten() {
                if !value.is_null() {
                    body.insert(name.clone(), value.clone());
                }
            }
            (path, Some(Value::Object(body)))
        }
    }

    pub fn call_external(
        &self,
        op: &Operation,
        input: &Value,
        trace: &TraceContext,
        idempotency_key: Option<&str>,
        priority: Priority,
    ) -> Result<ExternalReply, SdkError> {
        let (path, body) = self.build_external_request(op, input);
        let url = format!("{}{}", self.base_url, path);
        let permit = self.scheduler.acquire(&op.name, 8, priority)?;
        let mut headers: Vec<(String, String)> = vec![
            (
                "Authorization".into(),
                format!("Bearer {}", self.upstream_token),
            ),
            (
                "X-Request-Id".into(),
                uuid::Uuid::new_v4().simple().to_string(),
            ),
            ("traceparent".into(), trace.traceparent()),
        ];
        if self.connector == "gitlab" {
            headers.push(("PRIVATE-TOKEN".into(), self.upstream_token.clone()));
        }
        if let Some(key) = idempotency_key {
            headers.push(("X-Idempotency-Key".into(), key.to_string()));
        }
        let body_bytes = body.map(|b| serde_json::to_vec(&b).unwrap_or_default());
        let started = Instant::now();
        let result = http::request_with_host(
            &op.method,
            &url,
            self.upstream_host.as_deref(),
            &headers,
            body_bytes.as_deref(),
            self.timeout,
        );
        drop(permit);
        let mut attributes = BTreeMap::new();
        attributes.insert("connector.name".into(), json!(self.connector));
        attributes.insert("connector.operation".into(), json!(op.name));
        attributes.insert(
            "connector.kind".into(),
            json!(if op.kind == "mutation" {
                "mutation"
            } else {
                "read"
            }),
        );
        attributes.insert(
            "duration_ms".into(),
            json!(started.elapsed().as_secs_f64() * 1000.0),
        );
        let mapped = match result {
            Ok(response) => {
                attributes.insert("upstream.status".into(), json!(response.status));
                if (200..300).contains(&response.status) {
                    if response.body.is_empty() {
                        Ok(ExternalReply {
                            wire: json!({}),
                            status: response.status,
                        })
                    } else {
                        match serde_json::from_slice::<Value>(&response.body) {
                            Ok(wire) => Ok(ExternalReply {
                                wire,
                                status: response.status,
                            }),
                            Err(error) => Err(SdkError::upstream_response_invalid(format!(
                                "external response is not valid JSON: {error}"
                            ))),
                        }
                    }
                } else {
                    Err(map_external_error(op, &response))
                }
            }
            Err(ClientError::Timeout) => {
                attributes.insert("upstream.error".into(), json!("timeout"));
                Err(SdkError::upstream_timeout("external call timed out"))
            }
            Err(ClientError::Connect(message)) | Err(ClientError::Protocol(message)) => {
                attributes.insert("upstream.error".into(), json!(message));
                Err(SdkError::upstream_unavailable(message))
            }
        };
        attributes.insert(
            "outcome".into(),
            json!(if mapped.is_ok() { "success" } else { "error" }),
        );
        if let Err(error) = &mapped {
            attributes.insert("error.code".into(), json!(error.code));
            attributes.insert("error.retryable".into(), json!(error.retryable));
        }
        self.telemetry
            .span(trace, "connector.external", attributes, started);
        mapped
    }

    fn entity_fields_for(&self, op: &Operation) -> (Vec<(String, FieldSpec)>, Option<String>) {
        match &op.output {
            OutputSpec::Entity { entity, .. } => {
                let fields = match self.manifest.entity(entity) {
                    Some(entity) => entity
                        .fields
                        .iter()
                        .map(|(name, spec)| (name.clone(), spec.clone()))
                        .collect(),
                    None => Vec::new(),
                };
                (fields, Some(entity.clone()))
            }
            OutputSpec::Schema { fields, .. } => (
                fields
                    .iter()
                    .map(|(name, spec)| (name.clone(), spec.clone()))
                    .collect(),
                None,
            ),
        }
    }

    fn coerce_value(spec: &FieldSpec, value: Value) -> Value {
        match (&spec.ty, &value) {
            (pemo_connector_build::FieldType::Int64, Value::String(s)) => {
                s.parse::<i64>().map(Value::from).unwrap_or(value)
            }
            (pemo_connector_build::FieldType::Bool, Value::String(s))
                if s == "true" || s == "false" =>
            {
                Value::Bool(s == "true")
            }
            _ => value,
        }
    }

    fn wire_lookup<'a>(wire: &'a Value, path: &str) -> Option<&'a Value> {
        let mut current = wire;
        for part in path.split('.') {
            current = current.get(part)?;
        }
        if current.is_null() {
            None
        } else {
            Some(current)
        }
    }

    fn target_value(target: &Value, path: &str) -> Option<Value> {
        target.get(path).filter(|v| !v.is_null()).cloned()
    }

    pub fn map_single_output(
        &self,
        op: &Operation,
        wire: &Value,
        input: &Value,
        target: &Value,
    ) -> Result<Value, SdkError> {
        let (fields, entity) = self.entity_fields_for(op);
        let mut out = Map::new();
        for (name, spec) in fields {
            let value = match spec.source.as_deref() {
                Some("input") => {
                    if let Some(value) = input.get(&name).filter(|v| !v.is_null()) {
                        Some(value.clone())
                    } else {
                        spec.default.clone()
                    }
                }
                Some("target") => {
                    let path = spec.target_path.as_deref().unwrap_or("key");
                    Self::target_value(target, path)
                }
                _ => {
                    let path = spec.wire_path.as_deref().unwrap_or(name.as_str());
                    match Self::wire_lookup(wire, path) {
                        Some(value) => Some(self.hooks.transform_wire(
                            entity.as_deref(),
                            &name,
                            value.clone(),
                        )),
                        None => spec.default.clone(),
                    }
                }
            };
            match value {
                Some(value) => {
                    let value = Self::coerce_value(&spec, value);
                    if !value_matches_type(&spec.ty, &value) {
                        return Err(SdkError::upstream_response_invalid(format!(
                            "output field {name} does not match type {}",
                            field_type_name(&spec.ty)
                        )));
                    }
                    out.insert(name, value);
                }
                None => {
                    if spec.required {
                        return Err(SdkError::upstream_response_invalid(format!(
                            "required output field {name} is missing"
                        )));
                    }
                }
            }
        }
        Ok(Value::Object(out))
    }

    pub fn map_output(
        &self,
        op: &Operation,
        wire: &Value,
        input: &Value,
        target: &Value,
    ) -> Result<Value, SdkError> {
        if op.output.list() {
            let items = if let Some(envelope) = op.output.envelope_field() {
                wire.get(envelope)
                    .and_then(Value::as_array)
                    .ok_or_else(|| {
                        SdkError::upstream_response_invalid(format!(
                            "expected array at envelope field {envelope}"
                        ))
                    })?
                    .clone()
            } else {
                wire.as_array()
                    .ok_or_else(|| {
                        SdkError::upstream_response_invalid(
                            "expected a JSON array for a list operation",
                        )
                    })?
                    .clone()
            };
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                out.push(self.map_single_output(op, &item, input, target)?);
            }
            Ok(Value::Array(out))
        } else {
            self.map_single_output(op, wire, input, target)
        }
    }

    pub fn extract_external_id(&self, op: &Operation, data: &Value) -> Result<String, SdkError> {
        let Some(field) = &op.external_id_field else {
            return Err(SdkError::upstream_response_invalid(
                "mutation has no external_id_field",
            ));
        };
        let value = data.get(field).ok_or_else(|| {
            SdkError::upstream_response_invalid(format!(
                "external_id_field {field} is missing from the mapped output"
            ))
        })?;
        match value {
            Value::String(s) if !s.is_empty() => Ok(s.clone()),
            Value::Number(n) => Ok(n.to_string()),
            _ => Err(SdkError::upstream_response_invalid(format!(
                "external_id_field {field} is not a scalar"
            ))),
        }
    }

    pub fn execute_read_with_input(
        &self,
        op_name: &str,
        raw_input: &Value,
        target: &Value,
        trace: &TraceContext,
        priority: Priority,
    ) -> Result<ReadResult, SdkError> {
        let op = self.operation(op_name)?;
        let input = self.validate_input(op, raw_input)?;
        self.hooks.validate_operation(op, &input, target)?;
        let reply = self.call_external(op, &input, trace, None, priority)?;
        let data = self.map_output(op, &reply.wire, &input, target)?;
        Ok(ReadResult {
            data,
            list: op.output.list(),
        })
    }

    pub fn execute_read(
        &self,
        op_name: &str,
        raw_input: &Value,
        target: &Value,
    ) -> Result<ReadResult, SdkError> {
        let trace = TraceContext::from_parent(None);
        self.execute_read_with_input(op_name, raw_input, target, &trace, Priority::Normal)
    }

    pub fn reconcile_lookup(
        &self,
        op: &Operation,
        input: &Value,
        target: &Value,
        trace: &TraceContext,
    ) -> Result<Option<Value>, SdkError> {
        let Some(reconcile) = &op.reconcile else {
            return Ok(None);
        };
        let lookup_op = self.operation(&reconcile.lookup_operation)?;
        let mut lookup_input = Map::new();
        for (field, value) in &reconcile.lookup_input {
            let resolved = match value.as_str() {
                Some(text) if input.get(text).is_some() => input.get(text).cloned().unwrap(),
                _ => value.clone(),
            };
            lookup_input.insert(field.clone(), resolved);
        }
        let validated = self.validate_input(lookup_op, &Value::Object(lookup_input))?;
        let reply = match self.call_external(lookup_op, &validated, trace, None, Priority::High) {
            Ok(reply) => reply,
            Err(err) if err.code == "not_found" => return Ok(None),
            Err(err) => return Err(err),
        };
        let data = self.map_output(lookup_op, &reply.wire, &validated, target)?;
        let items = match data {
            Value::Array(items) => items,
            other => vec![other],
        };
        let mut matches = Vec::new();
        for item in items {
            let mut all = true;
            for key in &reconcile.keys {
                let lookup_value = item.get(key);
                let mutation_field = reconcile
                    .lookup_key_map
                    .get(key)
                    .cloned()
                    .unwrap_or_else(|| key.clone());
                let mutation_value = input.get(&mutation_field);
                let (Some(lv), Some(mv)) = (lookup_value, mutation_value) else {
                    all = false;
                    break;
                };
                if Self::scalar_text(lv) != Self::scalar_text(mv) {
                    all = false;
                    break;
                }
            }
            if all {
                matches.push(item);
            }
        }
        if matches.len() > 1 && reconcile.unique {
            return Err(SdkError::ambiguous_external_object());
        }
        Ok(matches.into_iter().next())
    }

    pub fn build_reconciled_output(
        &self,
        op: &Operation,
        matched: &Value,
        input: &Value,
        target: &Value,
    ) -> Result<Value, SdkError> {
        let result_field = op
            .reconcile
            .as_ref()
            .map(|r| r.result_field.clone())
            .unwrap_or_default();
        let result_value = Self::wire_lookup(matched, &result_field).cloned();
        let (fields, _) = self.entity_fields_for(op);
        let mut out = Map::new();
        for (name, spec) in fields {
            let value = match spec.source.as_deref() {
                Some("input") => input
                    .get(&name)
                    .filter(|v| !v.is_null())
                    .cloned()
                    .or_else(|| spec.default.clone()),
                Some("target") => {
                    let path = spec.target_path.as_deref().unwrap_or("key");
                    Self::target_value(target, path)
                }
                _ => {
                    if let Some(value) = matched.get(&name).filter(|v| !v.is_null()) {
                        Some(value.clone())
                    } else if name == result_field
                        || op.external_id_field.as_deref() == Some(name.as_str())
                        || name == "id"
                    {
                        result_value.clone()
                    } else {
                        input.get(&name).filter(|v| !v.is_null()).cloned()
                    }
                }
            };
            match value {
                Some(value) => {
                    let value = Self::coerce_value(&spec, value);
                    if !value_matches_type(&spec.ty, &value) {
                        return Err(SdkError::upstream_response_invalid(format!(
                            "reconciled output field {name} does not match its type"
                        )));
                    }
                    out.insert(name, value);
                }
                None => {
                    if spec.required {
                        return Err(SdkError::upstream_response_invalid(format!(
                            "reconciled output misses {name}"
                        )));
                    }
                }
            }
        }
        let data = Value::Object(out);
        self.extract_external_id(op, &data)?;
        Ok(data)
    }
}

fn map_external_error(_op: &Operation, response: &crate::http::ClientResponse) -> SdkError {
    let status = response.status;
    let body_text = String::from_utf8_lossy(&response.body).to_string();
    let message = extract_external_message(&response.body)
        .unwrap_or_else(|| format!("external API returned HTTP {status}"));
    match status {
        400 => SdkError::new(400, "invalid_input", message, false, 0),
        401 | 403 => SdkError::new(403, "forbidden", message, false, 0),
        404 => SdkError::not_found(message),
        409 => SdkError::conflict(message),
        429 => {
            let retry_after = response
                .headers
                .get("retry-after")
                .and_then(|v| v.parse::<u64>().ok())
                .map(|secs| secs * 1000)
                .unwrap_or(1000);
            SdkError::upstream_rate_limited(retry_after)
        }
        500..=599 => SdkError::upstream_unavailable(message),
        _ => {
            let _ = body_text;
            SdkError::upstream_response_invalid(message)
        }
    }
}

fn extract_external_message(body: &[u8]) -> Option<String> {
    let value: Value = serde_json::from_slice(body).ok()?;
    if let Some(message) = value.get("message").and_then(Value::as_str) {
        return Some(message.to_string());
    }
    if let Some(message) = value
        .pointer("/error/message")
        .and_then(Value::as_str)
        .or_else(|| value.pointer("/error").and_then(Value::as_str))
    {
        return Some(message.to_string());
    }
    if let Some(items) = value.get("errorMessages").and_then(Value::as_array) {
        let joined: Vec<String> = items
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_string)
            .collect();
        if !joined.is_empty() {
            return Some(joined.join("; "));
        }
    }
    None
}
