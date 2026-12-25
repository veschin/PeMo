use crate::BuildError;
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, BTreeSet};

pub const SUPPORTED_MANIFEST_VERSION: u64 = 1;

#[derive(Clone, Debug, PartialEq)]
pub enum FieldType {
    String,
    Int64,
    Bool,
    Decimal,
    Timestamp,
    Json,
    Array(Box<FieldType>),
    Enum(Vec<String>),
}

impl FieldType {
    pub fn schema_object(&self) -> Value {
        match self {
            FieldType::String => json!({"type": "string"}),
            FieldType::Int64 => json!({"type": "integer"}),
            FieldType::Bool => json!({"type": "boolean"}),
            FieldType::Decimal => json!({"type": "number"}),
            FieldType::Timestamp => json!({"type": "string"}),
            FieldType::Json => json!({}),
            FieldType::Array(inner) => json!({"type": "array", "items": inner.schema_object()}),
            FieldType::Enum(values) => json!({"type": "string", "enum": values}),
        }
    }

    pub fn rust_type(&self) -> String {
        match self {
            FieldType::String | FieldType::Timestamp => "String".into(),
            FieldType::Int64 => "i64".into(),
            FieldType::Bool => "bool".into(),
            FieldType::Decimal => "f64".into(),
            FieldType::Json => "serde_json::Value".into(),
            FieldType::Array(inner) => format!("Vec<{}>", inner.rust_type()),
            FieldType::Enum(_) => "String".into(),
        }
    }

    pub fn sql_cast(&self, payload: &str) -> String {
        match self {
            FieldType::Int64 => format!("({payload}->>'{{field}}')::bigint"),
            FieldType::Bool => format!("({payload}->>'{{field}}')::boolean"),
            FieldType::Decimal => format!("({payload}->>'{{field}}')::numeric"),
            FieldType::Timestamp => format!("({payload}->>'{{field}}')::timestamptz"),
            FieldType::Json | FieldType::Array(_) => format!("{payload}->'{{field}}'"),
            FieldType::String | FieldType::Enum(_) => format!("{payload}->>'{{field}}'"),
        }
    }
}

#[derive(Clone, Debug)]
pub struct FieldSpec {
    pub ty: FieldType,
    pub required: bool,
    pub default: Option<Value>,
    pub source: Option<String>,
    pub wire_path: Option<String>,
    pub target_path: Option<String>,
}

#[derive(Clone, Debug)]
pub struct RecordVersionSpec {
    pub field: Option<String>,
    pub fallback: String,
}

#[derive(Clone, Debug)]
pub struct Entity {
    pub name: String,
    pub stable_key: Vec<String>,
    pub fields: BTreeMap<String, FieldSpec>,
    pub record_version: Option<RecordVersionSpec>,
}

#[derive(Clone, Debug)]
pub struct SyncSpec {
    pub mode: String,
    pub allow_empty_full_snapshot: bool,
    pub page_size: u64,
    pub cursor_field: Option<String>,
    pub targets: Vec<Value>,
    pub inputs: BTreeMap<String, Value>,
}

#[derive(Clone, Debug)]
pub struct IdempotencySpec {
    pub required: bool,
    pub header: String,
    pub request_hash: String,
}

#[derive(Clone, Debug)]
pub struct ReconcileSpec {
    pub lookup_operation: String,
    pub lookup_input: BTreeMap<String, Value>,
    pub keys: Vec<String>,
    pub lookup_key_map: BTreeMap<String, String>,
    pub result_field: String,
    pub on_match: String,
    pub unique: bool,
}

#[derive(Clone, Debug)]
pub enum OutputSpec {
    Entity {
        entity: String,
        list: bool,
        envelope_field: Option<String>,
    },
    Schema {
        fields: BTreeMap<String, FieldSpec>,
        list: bool,
        envelope_field: Option<String>,
    },
}

impl OutputSpec {
    pub fn list(&self) -> bool {
        match self {
            OutputSpec::Entity { list, .. } | OutputSpec::Schema { list, .. } => *list,
        }
    }

    pub fn envelope_field(&self) -> Option<&str> {
        match self {
            OutputSpec::Entity { envelope_field, .. }
            | OutputSpec::Schema { envelope_field, .. } => envelope_field.as_deref(),
        }
    }
}

#[derive(Clone, Debug)]
pub struct Operation {
    pub name: String,
    pub kind: String,
    pub method: String,
    pub path: String,
    pub permissions: Vec<String>,
    pub target_scope: String,
    pub target_bindings: BTreeMap<String, String>,
    pub external_id_field: Option<String>,
    pub idempotency: Option<IdempotencySpec>,
    pub reconcile: Option<ReconcileSpec>,
    pub input: BTreeMap<String, FieldSpec>,
    pub output: OutputSpec,
}

#[derive(Clone, Debug)]
pub struct Manifest {
    pub manifest_version: u64,
    pub name: String,
    pub contract_version: String,
    pub schedule: Option<String>,
    pub base_url: Option<String>,
    pub sync: SyncSpec,
    pub entities: Vec<Entity>,
    pub operations: Vec<Operation>,
    pub llm: Option<Value>,
}

impl Manifest {
    pub fn entity(&self, name: &str) -> Option<&Entity> {
        self.entities.iter().find(|e| e.name == name)
    }

    pub fn operation(&self, name: &str) -> Option<&Operation> {
        self.operations.iter().find(|o| o.name == name)
    }

    pub fn major_version(&self) -> &str {
        self.contract_version.split('.').next().unwrap_or("1")
    }

    pub fn to_normalized_json(&self) -> Value {
        let entities = Value::Array(
            self.entities
                .iter()
                .map(|entity| {
                    let fields = Value::Object(
                        entity
                            .fields
                            .iter()
                            .map(|(name, field)| (name.clone(), field_to_json(field)))
                            .collect(),
                    );
                    let mut entity_json = json!({
                        "name": entity.name,
                        "stable_key": entity.stable_key,
                        "fields": fields
                    });
                    if let Some(record_version) = &entity.record_version {
                        entity_json["record_version"] = json!({
                            "field": record_version.field,
                            "fallback": record_version.fallback
                        });
                    }
                    entity_json
                })
                .collect(),
        );
        let operations = Value::Array(
            self.operations
                .iter()
                .map(|op| {
                    let input = Value::Object(
                        op.input.iter().map(|(k, v)| (k.clone(), field_to_json(v))).collect(),
                    );
                    let output = match &op.output {
                        OutputSpec::Entity { entity, list, envelope_field } => {
                            let mut map = Map::new();
                            map.insert("entity".into(), json!(entity));
                            map.insert("list".into(), json!(list));
                            if let Some(env) = envelope_field {
                                map.insert("envelope_field".into(), json!(env));
                            }
                            Value::Object(map)
                        }
                        OutputSpec::Schema { fields, list, envelope_field } => {
                            let schema = Value::Object(
                                fields.iter().map(|(k, v)| (k.clone(), field_to_json(v))).collect(),
                            );
                            let mut map = Map::new();
                            map.insert("schema".into(), schema);
                            map.insert("list".into(), json!(list));
                            if let Some(env) = envelope_field {
                                map.insert("envelope_field".into(), json!(env));
                            }
                            Value::Object(map)
                        }
                    };
                    let mut map = Map::new();
                    map.insert("name".into(), json!(op.name));
                    map.insert("kind".into(), json!(op.kind));
                    map.insert("method".into(), json!(op.method));
                    map.insert("path".into(), json!(op.path));
                    map.insert("permissions".into(), json!(op.permissions));
                    map.insert("target_scope".into(), json!(op.target_scope));
                    map.insert("target_bindings".into(), json!(op.target_bindings));
                    if let Some(external) = &op.external_id_field {
                        map.insert("external_id_field".into(), json!(external));
                    }
                    if let Some(idempotency) = &op.idempotency {
                        map.insert(
                            "idempotency".into(),
                            json!({"required": idempotency.required, "header": idempotency.header, "request_hash": idempotency.request_hash}),
                        );
                    }
                    if let Some(reconcile) = &op.reconcile {
                        map.insert(
                            "reconcile".into(),
                            json!({
                                "lookup_operation": reconcile.lookup_operation,
                                "lookup_input": reconcile.lookup_input,
                                "keys": reconcile.keys,
                                "lookup_key_map": reconcile.lookup_key_map,
                                "result_field": reconcile.result_field,
                                "on_match": reconcile.on_match,
                                "unique": reconcile.unique
                            }),
                        );
                    }
                    map.insert("input".into(), input);
                    map.insert("output".into(), output);
                    Value::Object(map)
                })
                .collect(),
        );
        json!({
            "manifest_version": self.manifest_version,
            "name": self.name,
            "contract_version": self.contract_version,
            "schedule": self.schedule,
            "base_url": self.base_url,
            "sync": {
                "mode": self.sync.mode,
                "allow_empty_full_snapshot": self.sync.allow_empty_full_snapshot,
                "page_size": self.sync.page_size,
                "cursor_field": self.sync.cursor_field,
                "targets": self.sync.targets,
                "inputs": self.sync.inputs
            },
            "entities": entities,
            "operations": operations,
            "llm": self.llm
        })
    }
}

fn field_to_json(field: &FieldSpec) -> Value {
    let mut map = Map::new();
    let ty = match &field.ty {
        FieldType::Enum(values) => json!({"type": "enum", "values": values}),
        other => json!({"type": match other {
            FieldType::String => "string",
            FieldType::Int64 => "int64",
            FieldType::Bool => "bool",
            FieldType::Decimal => "decimal",
            FieldType::Timestamp => "timestamp",
            FieldType::Json => "json",
            FieldType::Array(inner) => return json!({"type": format!("array<{}>", inner.rust_type()), "required": field.required}),
            FieldType::Enum(_) => unreachable!(),
        }}),
    };
    if let Value::Object(ty_map) = ty {
        for (k, v) in ty_map {
            map.insert(k, v);
        }
    }
    map.insert("required".into(), json!(field.required));
    if let Some(default) = &field.default {
        map.insert("default".into(), default.clone());
    }
    if let Some(source) = &field.source {
        map.insert("source".into(), json!(source));
    }
    if let Some(path) = &field.wire_path {
        map.insert("wire_path".into(), json!(path));
    }
    if let Some(path) = &field.target_path {
        map.insert("target_path".into(), json!(path));
    }
    Value::Object(map)
}

fn as_object<'a>(value: &'a Value, path: &str) -> Result<&'a Map<String, Value>, BuildError> {
    value
        .as_object()
        .ok_or_else(|| BuildError::new("manifest_invalid", "expected an object", path.to_string()))
}

fn reject_unknown(
    map: &Map<String, Value>,
    allowed: &[&str],
    path: &str,
) -> Result<(), BuildError> {
    for key in map.keys() {
        if !allowed.contains(&key.as_str()) {
            return Err(BuildError::new(
                "unknown_field",
                format!("unknown field {key}"),
                format!("{path}.{key}"),
            ));
        }
    }
    Ok(())
}

fn require_str<'a>(
    map: &'a Map<String, Value>,
    key: &str,
    path: &str,
) -> Result<&'a str, BuildError> {
    map.get(key)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            BuildError::new(
                "missing_field",
                format!("{key} is required"),
                format!("{path}.{key}"),
            )
        })
}

fn valid_name(name: &str) -> bool {
    let mut chars = name.chars();
    matches!(chars.next(), Some(c) if c.is_ascii_lowercase())
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

fn valid_semver(version: &str) -> bool {
    let parts: Vec<&str> = version.split('.').collect();
    parts.len() == 3
        && parts
            .iter()
            .all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()))
}

fn parse_field_type(value: &Value, path: &str) -> Result<FieldType, BuildError> {
    let obj = as_object(value, path)?;
    let name = require_str(obj, "type", path)?;
    let ty = if let Some(inner) = name
        .strip_prefix("array<")
        .and_then(|s| s.strip_suffix('>'))
    {
        let inner_value = json!({"type": inner});
        FieldType::Array(Box::new(parse_field_type(&inner_value, path)?))
    } else {
        match name {
            "string" => FieldType::String,
            "int64" => FieldType::Int64,
            "bool" => FieldType::Bool,
            "decimal" => FieldType::Decimal,
            "timestamp" => FieldType::Timestamp,
            "json" => FieldType::Json,
            "enum" => {
                let values = obj
                    .get("values")
                    .and_then(Value::as_array)
                    .filter(|items| !items.is_empty())
                    .ok_or_else(|| {
                        BuildError::new(
                            "manifest_invalid",
                            "enum values are required",
                            path.to_string(),
                        )
                    })?;
                let mut out = Vec::new();
                let mut variants = BTreeSet::new();
                for item in values {
                    let s = item.as_str().ok_or_else(|| {
                        BuildError::new(
                            "manifest_invalid",
                            "enum values must be strings",
                            path.to_string(),
                        )
                    })?;
                    let valid_identifier = s
                        .chars()
                        .next()
                        .map(|c| c.is_ascii_alphabetic())
                        .unwrap_or(false)
                        && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
                    if !valid_identifier {
                        return Err(BuildError::new(
                            "manifest_invalid",
                            format!("enum value {s} is not a valid identifier"),
                            path.to_string(),
                        ));
                    }
                    if !variants.insert(pascal_symbol(s)) {
                        return Err(BuildError::new(
                            "symbol_collision",
                            format!("enum values collide after PascalCase: {s}"),
                            path.to_string(),
                        ));
                    }
                    out.push(s.to_string());
                }
                FieldType::Enum(out)
            }
            _ => {
                return Err(BuildError::new(
                    "unknown_type",
                    format!("unknown field type {name}"),
                    path.to_string(),
                ))
            }
        }
    };
    if obj.contains_key("values") && !matches!(ty, FieldType::Enum(_)) {
        return Err(BuildError::new(
            "manifest_invalid",
            "values only allowed for enum",
            path.to_string(),
        ));
    }
    Ok(ty)
}

fn parse_field(value: &Value, path: &str) -> Result<FieldSpec, BuildError> {
    let obj = as_object(value, path)?;
    reject_unknown(
        obj,
        &[
            "type",
            "values",
            "required",
            "default",
            "source",
            "wire_path",
            "target_path",
        ],
        path,
    )?;
    let ty = parse_field_type(value, path)?;
    let required = match obj.get("required") {
        None => false,
        Some(Value::Bool(b)) => *b,
        Some(_) => {
            return Err(BuildError::new(
                "manifest_invalid",
                "required must be boolean",
                path.to_string(),
            ))
        }
    };
    let source = match obj.get("source") {
        None => None,
        Some(Value::String(s)) if matches!(s.as_str(), "wire" | "input" | "target") => {
            Some(s.clone())
        }
        Some(_) => {
            return Err(BuildError::new(
                "manifest_invalid",
                "invalid source",
                path.to_string(),
            ))
        }
    };
    let target_path = match obj.get("target_path") {
        None => None,
        Some(Value::String(s))
            if matches!(
                s.as_str(),
                "key" | "service" | "space" | "page_id" | "jira_project" | "key_prefix"
            ) =>
        {
            Some(s.clone())
        }
        Some(_) => {
            return Err(BuildError::new(
                "manifest_invalid",
                "invalid target_path",
                path.to_string(),
            ))
        }
    };
    if source.as_deref() == Some("target") && target_path.is_none() {
        // default target_path is key; keep None and let generators use key
    }
    let wire_path = match obj.get("wire_path") {
        None => None,
        Some(Value::String(s)) if !s.is_empty() => Some(s.clone()),
        Some(_) => {
            return Err(BuildError::new(
                "manifest_invalid",
                "wire_path must be a non-empty string",
                path.to_string(),
            ))
        }
    };
    Ok(FieldSpec {
        ty,
        required,
        default: obj.get("default").cloned(),
        source,
        wire_path,
        target_path,
    })
}

fn parse_fields(
    value: Option<&Value>,
    path: &str,
) -> Result<BTreeMap<String, FieldSpec>, BuildError> {
    let Some(value) = value else {
        return Ok(BTreeMap::new());
    };
    let obj = as_object(value, path)?;
    let mut fields = BTreeMap::new();
    for (name, spec) in obj {
        if !valid_name(name) {
            return Err(BuildError::new(
                "invalid_name",
                format!("invalid field name {name}"),
                format!("{path}.{name}"),
            ));
        }
        fields.insert(name.clone(), parse_field(spec, &format!("{path}.{name}"))?);
    }
    Ok(fields)
}

fn parse_sync(value: Option<&Value>, path: &str) -> Result<SyncSpec, BuildError> {
    let Some(value) = value else {
        return Ok(SyncSpec {
            mode: "incremental".into(),
            allow_empty_full_snapshot: false,
            page_size: 100,
            cursor_field: None,
            targets: Vec::new(),
            inputs: BTreeMap::new(),
        });
    };
    let obj = as_object(value, path)?;
    reject_unknown(
        obj,
        &[
            "mode",
            "allow_empty_full_snapshot",
            "page_size",
            "cursor_field",
            "targets",
            "inputs",
        ],
        path,
    )?;
    let mode = match obj.get("mode") {
        None => "incremental".to_string(),
        Some(Value::String(mode)) if matches!(mode.as_str(), "incremental" | "full") => {
            mode.clone()
        }
        Some(_) => {
            return Err(BuildError::new(
                "manifest_invalid",
                "sync.mode must be incremental or full",
                format!("{path}.mode"),
            ))
        }
    };
    let allow_empty_full_snapshot = match obj.get("allow_empty_full_snapshot") {
        None => false,
        Some(Value::Bool(value)) => *value,
        Some(_) => {
            return Err(BuildError::new(
                "manifest_invalid",
                "allow_empty_full_snapshot must be boolean",
                format!("{path}.allow_empty_full_snapshot"),
            ))
        }
    };
    let page_size = match obj.get("page_size") {
        None => 100,
        Some(Value::Number(number)) => number.as_u64().filter(|v| *v > 0).ok_or_else(|| {
            BuildError::new(
                "manifest_invalid",
                "page_size must be a positive integer",
                format!("{path}.page_size"),
            )
        })?,
        Some(_) => {
            return Err(BuildError::new(
                "manifest_invalid",
                "page_size must be a positive integer",
                format!("{path}.page_size"),
            ))
        }
    };
    let cursor_field = match obj.get("cursor_field") {
        None | Some(Value::Null) => None,
        Some(Value::String(value)) if !value.is_empty() => Some(value.clone()),
        Some(_) => {
            return Err(BuildError::new(
                "manifest_invalid",
                "cursor_field must be a non-empty string",
                format!("{path}.cursor_field"),
            ))
        }
    };
    let mut targets = Vec::new();
    if let Some(target_values) = obj.get("targets") {
        let list = target_values.as_array().ok_or_else(|| {
            BuildError::new(
                "manifest_invalid",
                "sync.targets must be a list",
                format!("{path}.targets"),
            )
        })?;
        for (index, target) in list.iter().enumerate() {
            let target_path = format!("{path}.targets[{index}]");
            let target_obj = as_object(target, &target_path)?;
            reject_unknown(
                target_obj,
                &[
                    "type",
                    "key",
                    "service",
                    "space",
                    "page_id",
                    "jira_project",
                    "key_prefix",
                    "inputs",
                ],
                &target_path,
            )?;
            let target_type = require_str(target_obj, "type", &target_path)?;
            if !matches!(
                target_type,
                "repository" | "service" | "space" | "project" | "task" | "page" | "global"
            ) {
                return Err(BuildError::new(
                    "manifest_invalid",
                    "invalid sync target type",
                    target_path,
                ));
            }
            require_str(target_obj, "key", &target_path)?;
            if let Some(inputs) = target_obj.get("inputs") {
                let map = as_object(inputs, &format!("{target_path}.inputs"))?;
                for (key, value) in map {
                    if key.is_empty() || value.is_null() {
                        return Err(BuildError::new(
                            "manifest_invalid",
                            "sync target inputs must be non-null values",
                            format!("{target_path}.inputs.{key}"),
                        ));
                    }
                }
            }
            targets.push(target.clone());
        }
    }
    let mut inputs = BTreeMap::new();
    if let Some(input_values) = obj.get("inputs") {
        let map = as_object(input_values, &format!("{path}.inputs"))?;
        for (key, value) in map {
            inputs.insert(key.clone(), value.clone());
        }
    }
    Ok(SyncSpec {
        mode,
        allow_empty_full_snapshot,
        page_size,
        cursor_field,
        targets,
        inputs,
    })
}

fn parse_entity(
    value: &Value,
    path: &str,
    names: &mut BTreeSet<String>,
) -> Result<Entity, BuildError> {
    let obj = as_object(value, path)?;
    reject_unknown(
        obj,
        &["name", "stable_key", "fields", "record_version"],
        path,
    )?;
    let name = require_str(obj, "name", path)?.to_string();
    if !valid_name(&name) {
        return Err(BuildError::new(
            "invalid_name",
            "invalid entity name",
            format!("{path}.name"),
        ));
    }
    if !names.insert(name.clone()) {
        return Err(BuildError::new(
            "duplicate_name",
            format!("duplicate symbol {name}"),
            format!("{path}.name"),
        ));
    }
    let stable_key = obj
        .get("stable_key")
        .and_then(Value::as_array)
        .filter(|items| !items.is_empty())
        .ok_or_else(|| {
            BuildError::new(
                "missing_stable_key",
                "stable_key is required",
                format!("{path}.stable_key"),
            )
        })?;
    let mut keys = Vec::new();
    let mut seen_keys = BTreeSet::new();
    for item in stable_key {
        let key = item.as_str().filter(|s| !s.is_empty()).ok_or_else(|| {
            BuildError::new(
                "manifest_invalid",
                "stable_key entries must be strings",
                format!("{path}.stable_key"),
            )
        })?;
        if !seen_keys.insert(key.to_string()) {
            return Err(BuildError::new(
                "manifest_invalid",
                format!("duplicate stable key {key}"),
                format!("{path}.stable_key"),
            ));
        }
        keys.push(key.to_string());
    }
    let fields = parse_fields(obj.get("fields"), &format!("{path}.fields"))?;
    if fields.is_empty() {
        return Err(BuildError::new(
            "manifest_invalid",
            "entity fields are required",
            format!("{path}.fields"),
        ));
    }
    for key in &keys {
        let Some(field) = fields.get(key) else {
            return Err(BuildError::new(
                "manifest_invalid",
                format!("stable key {key} is not a field"),
                format!("{path}.stable_key"),
            ));
        };
        if matches!(field.ty, FieldType::Array(_) | FieldType::Json) || !field.required {
            return Err(BuildError::new(
                "manifest_invalid",
                format!("stable key {key} must be a required scalar field"),
                format!("{path}.stable_key"),
            ));
        }
    }
    let record_version = match obj.get("record_version") {
        None | Some(Value::Null) => None,
        Some(value) => {
            let rv_path = format!("{path}.record_version");
            let map = as_object(value, &rv_path)?;
            reject_unknown(map, &["field", "fallback"], &rv_path)?;
            let field = match map.get("field") {
                None | Some(Value::Null) => None,
                Some(Value::String(field)) if fields.contains_key(field) => Some(field.clone()),
                Some(_) => {
                    return Err(BuildError::new(
                        "manifest_invalid",
                        "record_version.field must name an entity field",
                        format!("{rv_path}.field"),
                    ))
                }
            };
            let fallback = match map.get("fallback") {
                None => "content_hash".to_string(),
                Some(Value::String(value)) if value == "content_hash" => value.clone(),
                Some(_) => {
                    return Err(BuildError::new(
                        "manifest_invalid",
                        "record_version.fallback must be content_hash",
                        format!("{rv_path}.fallback"),
                    ))
                }
            };
            Some(RecordVersionSpec { field, fallback })
        }
    };
    Ok(Entity {
        name,
        stable_key: keys,
        fields,
        record_version,
    })
}

fn parse_output(value: &Value, path: &str, entities: &[Entity]) -> Result<OutputSpec, BuildError> {
    let obj = as_object(value, path)?;
    reject_unknown(obj, &["entity", "schema", "list", "envelope_field"], path)?;
    let list = match obj.get("list") {
        None => false,
        Some(Value::Bool(value)) => *value,
        Some(_) => {
            return Err(BuildError::new(
                "invalid_output",
                "output.list must be boolean",
                path.to_string(),
            ))
        }
    };
    let envelope_field = match obj.get("envelope_field") {
        None | Some(Value::Null) => None,
        Some(Value::String(value)) if !value.is_empty() => Some(value.clone()),
        Some(_) => {
            return Err(BuildError::new(
                "invalid_output",
                "output.envelope_field must be a non-empty string",
                path.to_string(),
            ))
        }
    };
    let has_entity = obj.contains_key("entity");
    let has_schema = obj.contains_key("schema");
    if has_entity == has_schema {
        return Err(BuildError::new(
            "invalid_output",
            "output must contain exactly one of entity or schema",
            path.to_string(),
        ));
    }
    if has_entity {
        let entity = obj
            .get("entity")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                BuildError::new(
                    "invalid_output",
                    "output.entity must be a string",
                    path.to_string(),
                )
            })?;
        if !entities.iter().any(|e| e.name == entity) {
            return Err(BuildError::new(
                "unknown_entity",
                format!("unknown output entity {entity}"),
                path.to_string(),
            ));
        }
        Ok(OutputSpec::Entity {
            entity: entity.to_string(),
            list,
            envelope_field,
        })
    } else {
        let fields = parse_fields(obj.get("schema"), &format!("{path}.schema"))?;
        if fields.is_empty() {
            return Err(BuildError::new(
                "invalid_output",
                "output.schema must not be empty",
                path.to_string(),
            ));
        }
        Ok(OutputSpec::Schema {
            fields,
            list,
            envelope_field,
        })
    }
}

fn parse_operation(
    value: &Value,
    path: &str,
    entities: &[Entity],
    names: &mut BTreeSet<String>,
) -> Result<Operation, BuildError> {
    let obj = as_object(value, path)?;
    reject_unknown(
        obj,
        &[
            "name",
            "kind",
            "method",
            "path",
            "permissions",
            "target_scope",
            "target_bindings",
            "external_id_field",
            "idempotency",
            "reconcile",
            "input",
            "output",
            "limits",
        ],
        path,
    )?;
    let name = require_str(obj, "name", path)?.to_string();
    if !valid_name(&name) {
        return Err(BuildError::new(
            "invalid_name",
            "invalid operation name",
            format!("{path}.name"),
        ));
    }
    if !names.insert(name.clone()) {
        return Err(BuildError::new(
            "duplicate_name",
            format!("duplicate symbol {name}"),
            format!("{path}.name"),
        ));
    }
    let kind = require_str(obj, "kind", path)?.to_string();
    if !matches!(kind.as_str(), "read" | "mutation") {
        return Err(BuildError::new(
            "invalid_operation",
            "kind must be read or mutation",
            format!("{path}.kind"),
        ));
    }
    let method = require_str(obj, "method", path)?.to_string();
    if !matches!(method.as_str(), "GET" | "POST" | "PUT" | "DELETE") {
        return Err(BuildError::new(
            "invalid_operation",
            "unsupported method",
            format!("{path}.method"),
        ));
    }
    let op_path = require_str(obj, "path", path)?.to_string();
    if !op_path.starts_with('/') {
        return Err(BuildError::new(
            "invalid_operation",
            "path must start with /",
            format!("{path}.path"),
        ));
    }
    let permissions = obj
        .get("permissions")
        .and_then(Value::as_array)
        .filter(|items| !items.is_empty())
        .ok_or_else(|| {
            BuildError::new(
                "invalid_operation",
                "permissions are required",
                format!("{path}.permissions"),
            )
        })?;
    let allowed_permissions = [
        "system:read",
        "project:read",
        "branch:read",
        "branch:write",
        "repository:read",
        "commit:write",
        "merge_request:read",
        "merge_request:write",
        "merge_request:merge",
        "finding:read",
        "space:read",
        "page:read",
        "page:write",
        "page:delete",
        "task:read",
        "task:transition",
        "llm:invoke",
        "embedding:invoke",
        "rag:read",
        "rag:write",
        "rag:delete",
    ];
    let mut permission_list = Vec::new();
    for item in permissions {
        let permission = item.as_str().filter(|s| !s.is_empty()).ok_or_else(|| {
            BuildError::new(
                "invalid_operation",
                "permission must be string",
                format!("{path}.permissions"),
            )
        })?;
        if !allowed_permissions.contains(&permission) {
            return Err(BuildError::new(
                "unknown_permission",
                format!("unknown permission {permission}"),
                format!("{path}.permissions"),
            ));
        }
        permission_list.push(permission.to_string());
    }
    let target_scope = require_str(obj, "target_scope", path)?.to_string();
    if !matches!(
        target_scope.as_str(),
        "repository" | "service" | "space" | "project" | "task" | "page" | "global"
    ) {
        return Err(BuildError::new(
            "invalid_operation",
            "invalid target_scope",
            format!("{path}.target_scope"),
        ));
    }
    let input = parse_fields(obj.get("input"), &format!("{path}.input"))?;
    let mut target_bindings = BTreeMap::new();
    if let Some(bindings) = obj.get("target_bindings") {
        let map = as_object(bindings, &format!("{path}.target_bindings"))?;
        for (field, binding) in map {
            if !input.contains_key(field) {
                return Err(BuildError::new(
                    "manifest_invalid",
                    format!("target binding for unknown input {field}"),
                    format!("{path}.target_bindings"),
                ));
            }
            let target_path = binding
                .as_str()
                .filter(|s| {
                    matches!(
                        *s,
                        "target.key"
                            | "target.service"
                            | "target.jira_project"
                            | "target.space"
                            | "target.page_id"
                            | "target.key_prefix"
                    )
                })
                .ok_or_else(|| {
                    BuildError::new(
                        "invalid_operation",
                        "invalid target binding path",
                        format!("{path}.target_bindings"),
                    )
                })?;
            let _ = target_path;
            target_bindings.insert(field.clone(), binding.as_str().unwrap().to_string());
        }
    }
    if target_scope == "repository"
        && input.contains_key("project_id")
        && !target_bindings.contains_key("project_id")
    {
        return Err(BuildError::new(
            "invalid_operation",
            "project_id requires target_bindings",
            format!("{path}.target_bindings"),
        ));
    }
    let output = parse_output(
        obj.get("output").ok_or_else(|| {
            BuildError::new(
                "invalid_operation",
                "output is required",
                format!("{path}.output"),
            )
        })?,
        &format!("{path}.output"),
        entities,
    )?;
    let external_id_field = match obj.get("external_id_field") {
        None => None,
        Some(value) => {
            let field = value
                .as_str()
                .filter(|s| !s.trim().is_empty())
                .ok_or_else(|| {
                    BuildError::new(
                        "invalid_output",
                        "external_id_field must be a non-empty string",
                        format!("{path}.external_id_field"),
                    )
                })?;
            Some(field.to_string())
        }
    };
    let idempotency = match obj.get("idempotency") {
        None => None,
        Some(value) => {
            let idem_path = format!("{path}.idempotency");
            let map = as_object(value, &idem_path)?;
            reject_unknown(map, &["required", "header", "request_hash"], &idem_path)?;
            let required = map
                .get("required")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let header = map
                .get("header")
                .and_then(Value::as_str)
                .unwrap_or("X-Idempotency-Key")
                .to_string();
            let request_hash = map
                .get("request_hash")
                .and_then(Value::as_str)
                .unwrap_or("canonical_json")
                .to_string();
            Some(IdempotencySpec {
                required,
                header,
                request_hash,
            })
        }
    };
    if kind == "mutation" {
        let Some(idem) = &idempotency else {
            return Err(BuildError::new(
                "unkeyed_mutation_forbidden",
                "mutation requires idempotency.required: true",
                path.to_string(),
            ));
        };
        if !idem.required {
            return Err(BuildError::new(
                "unkeyed_mutation_forbidden",
                "mutation requires idempotency.required: true",
                path.to_string(),
            ));
        }
        let Some(external) = &external_id_field else {
            return Err(BuildError::new(
                "invalid_output",
                "mutation requires external_id_field",
                path.to_string(),
            ));
        };
        let output_fields = match &output {
            OutputSpec::Entity { entity, .. } => {
                &entities.iter().find(|e| &e.name == entity).unwrap().fields
            }
            OutputSpec::Schema { fields, .. } => fields,
        };
        if !output_fields.contains_key(external) {
            return Err(BuildError::new(
                "invalid_output",
                format!("external_id_field {external} not in output"),
                path.to_string(),
            ));
        }
    }
    if kind == "read" && external_id_field.is_some() {
        return Err(BuildError::new(
            "invalid_output",
            "read operations must omit external_id_field",
            path.to_string(),
        ));
    }
    let reconcile = match obj.get("reconcile") {
        None => None,
        Some(value) => {
            let rec_path = format!("{path}.reconcile");
            let map = as_object(value, &rec_path)?;
            reject_unknown(
                map,
                &[
                    "lookup_operation",
                    "lookup_input",
                    "keys",
                    "lookup_key_map",
                    "result_field",
                    "on_match",
                    "unique",
                ],
                &rec_path,
            )?;
            let lookup_operation = require_str(map, "lookup_operation", &rec_path)?.to_string();
            let keys = map
                .get("keys")
                .and_then(Value::as_array)
                .filter(|items| !items.is_empty())
                .ok_or_else(|| {
                    BuildError::new(
                        "invalid_reconcile",
                        "keys are required",
                        format!("{rec_path}.keys"),
                    )
                })?;
            let mut key_list = Vec::new();
            for key in keys {
                key_list.push(
                    key.as_str()
                        .filter(|s| !s.is_empty())
                        .ok_or_else(|| {
                            BuildError::new(
                                "invalid_reconcile",
                                "keys must be strings",
                                format!("{rec_path}.keys"),
                            )
                        })?
                        .to_string(),
                );
            }
            let lookup_input = match map.get("lookup_input") {
                Some(value) => as_object(value, &format!("{rec_path}.lookup_input"))?.clone(),
                None => Map::new(),
            };
            let mut lookup_input_map = BTreeMap::new();
            for (k, v) in lookup_input {
                lookup_input_map.insert(k, v);
            }
            let mut lookup_key_map = BTreeMap::new();
            if let Some(value) = map.get("lookup_key_map") {
                for (k, v) in as_object(value, &format!("{rec_path}.lookup_key_map"))? {
                    let target = v.as_str().ok_or_else(|| {
                        BuildError::new(
                            "invalid_reconcile",
                            "lookup_key_map values must be strings",
                            format!("{rec_path}.lookup_key_map"),
                        )
                    })?;
                    lookup_key_map.insert(k.clone(), target.to_string());
                }
            }
            let result_field = require_str(map, "result_field", &rec_path)?.to_string();
            let on_match = map
                .get("on_match")
                .and_then(Value::as_str)
                .unwrap_or("bind_existing")
                .to_string();
            if on_match != "bind_existing" {
                return Err(BuildError::new(
                    "invalid_reconcile",
                    "unsupported on_match",
                    format!("{rec_path}.on_match"),
                ));
            }
            let unique = match map.get("unique") {
                None => true,
                Some(Value::Bool(value)) => *value,
                Some(_) => {
                    return Err(BuildError::new(
                        "invalid_reconcile",
                        "unique must be boolean",
                        format!("{rec_path}.unique"),
                    ))
                }
            };
            Some(ReconcileSpec {
                lookup_operation,
                lookup_input: lookup_input_map,
                keys: key_list,
                lookup_key_map,
                result_field,
                on_match,
                unique,
            })
        }
    };
    if let Some(limits) = obj.get("limits") {
        validate_operation_limits(limits, &format!("{path}.limits"))?;
    }
    Ok(Operation {
        name,
        kind,
        method,
        path: op_path,
        permissions: permission_list,
        target_scope,
        target_bindings,
        external_id_field,
        idempotency,
        reconcile,
        input,
        output,
    })
}

fn validate_operation_limits(value: &Value, path: &str) -> Result<(), BuildError> {
    let map = as_object(value, path)?;
    reject_unknown(
        map,
        &["max_concurrency", "rate_limit_per_second", "burst"],
        path,
    )?;
    if let Some(value) = map.get("max_concurrency") {
        if value.as_u64().filter(|v| *v > 0).is_none() {
            return Err(BuildError::new(
                "manifest_invalid",
                "limits.max_concurrency must be a positive integer",
                format!("{path}.max_concurrency"),
            ));
        }
    }
    if let Some(value) = map.get("burst") {
        if value.as_u64().filter(|v| *v > 0).is_none() {
            return Err(BuildError::new(
                "manifest_invalid",
                "limits.burst must be a positive integer",
                format!("{path}.burst"),
            ));
        }
    }
    if let Some(value) = map.get("rate_limit_per_second") {
        let valid = value
            .as_f64()
            .map(|v| v.is_finite() && v > 0.0)
            .unwrap_or(false);
        if !valid {
            return Err(BuildError::new(
                "manifest_invalid",
                "limits.rate_limit_per_second must be a positive number",
                format!("{path}.rate_limit_per_second"),
            ));
        }
    }
    Ok(())
}

fn parse_llm(value: &Value, path: &str, name: &str) -> Result<Value, BuildError> {
    if name != "llm" {
        return Err(BuildError::new(
            "manifest_invalid",
            "llm block is only valid for name: llm",
            path.to_string(),
        ));
    }
    let obj = as_object(value, path)?;
    reject_unknown(
        obj,
        &["provider", "model", "base_url", "quotas", "budget_source"],
        path,
    )?;
    for key in ["provider", "model", "base_url", "budget_source"] {
        require_str(obj, key, path)?;
    }
    if obj.get("budget_source").and_then(Value::as_str) != Some("job") {
        return Err(BuildError::new(
            "manifest_invalid",
            "llm.budget_source must be job",
            format!("{path}.budget_source"),
        ));
    }
    let quotas = as_object(
        obj.get("quotas").ok_or_else(|| {
            BuildError::new(
                "manifest_invalid",
                "quotas required",
                format!("{path}.quotas"),
            )
        })?,
        &format!("{path}.quotas"),
    )?;
    reject_unknown(
        quotas,
        &[
            "max_concurrent",
            "max_tokens_per_job",
            "max_cost_usd",
            "deadline_sec",
        ],
        &format!("{path}.quotas"),
    )?;
    let positive_int = |key: &str| -> Result<u64, BuildError> {
        quotas
            .get(key)
            .and_then(Value::as_u64)
            .filter(|v| *v > 0)
            .ok_or_else(|| {
                BuildError::new(
                    "manifest_invalid",
                    format!("llm quota {key} must be a positive integer"),
                    format!("{path}.quotas.{key}"),
                )
            })
    };
    for key in ["max_concurrent", "max_tokens_per_job", "deadline_sec"] {
        positive_int(key)?;
    }
    let cost = quotas.get("max_cost_usd").and_then(Value::as_f64);
    if cost.map(|v| !(v.is_finite() && v >= 0.0)).unwrap_or(true) {
        return Err(BuildError::new(
            "manifest_invalid",
            "llm quota max_cost_usd must be a non-negative number",
            format!("{path}.quotas.max_cost_usd"),
        ));
    }
    Ok(value.clone())
}

fn pascal_symbol(name: &str) -> String {
    name.split('_')
        .filter(|part| !part.is_empty())
        .map(|part| {
            let mut chars = part.chars();
            match chars.next() {
                Some(first) => format!("{}{}", first.to_ascii_uppercase(), chars.as_str()),
                None => String::new(),
            }
        })
        .collect()
}

fn output_fields<'a>(
    entities: &'a [Entity],
    output: &'a OutputSpec,
) -> Result<&'a BTreeMap<String, FieldSpec>, BuildError> {
    match output {
        OutputSpec::Entity { entity, .. } => entities
            .iter()
            .find(|candidate| &candidate.name == entity)
            .map(|candidate| &candidate.fields)
            .ok_or_else(|| BuildError::new("unknown_entity", "unknown output entity", "$")),
        OutputSpec::Schema { fields, .. } => Ok(fields),
    }
}

fn value_matches_type(value: &Value, ty: &FieldType) -> bool {
    match ty {
        FieldType::String | FieldType::Timestamp | FieldType::Enum(_) => value.is_string(),
        FieldType::Int64 => value.as_i64().is_some() || value.as_u64().is_some(),
        FieldType::Bool => value.is_boolean(),
        FieldType::Decimal => value.is_number(),
        FieldType::Json => !value.is_null(),
        FieldType::Array(inner) => value
            .as_array()
            .map(|items| items.iter().all(|item| value_matches_type(item, inner)))
            .unwrap_or(false),
    }
}

fn validate_sync_inputs(
    sync: &SyncSpec,
    entities: &[Entity],
    operations: &[Operation],
) -> Result<(), BuildError> {
    let mut source_input_fields: BTreeSet<String> = BTreeSet::new();
    for entity in entities {
        for (field_name, field) in &entity.fields {
            if field.source.as_deref() == Some("input") {
                source_input_fields.insert(field_name.clone());
            }
        }
    }
    let validate_map = |map: &BTreeMap<String, Value>, path: &str| -> Result<(), BuildError> {
        for (key, value) in map {
            if !source_input_fields.contains(key) {
                return Err(BuildError::new(
                    "manifest_invalid",
                    format!("sync input {key} is not a source: input entity field"),
                    path.to_string(),
                ));
            }
            let matching_fields: Vec<&FieldSpec> = operations
                .iter()
                .filter_map(|op| op.input.get(key))
                .collect();
            if matching_fields.is_empty()
                || !matching_fields
                    .iter()
                    .any(|field| value_matches_type(value, &field.ty))
            {
                return Err(BuildError::new(
                    "manifest_invalid",
                    format!("sync input {key} has invalid type"),
                    path.to_string(),
                ));
            }
        }
        Ok(())
    };
    validate_map(&sync.inputs, "$.sync.inputs")?;
    for (index, target) in sync.targets.iter().enumerate() {
        if let Some(inputs) = target.get("inputs").and_then(Value::as_object) {
            for (key, value) in inputs {
                if !source_input_fields.contains(key) {
                    return Err(BuildError::new(
                        "manifest_invalid",
                        format!("sync target input {key} is unknown"),
                        format!("$.sync.targets[{index}].inputs.{key}"),
                    ));
                }
                let matching_fields: Vec<&FieldSpec> = operations
                    .iter()
                    .filter_map(|op| op.input.get(key))
                    .collect();
                if matching_fields.is_empty()
                    || !matching_fields
                        .iter()
                        .any(|field| value_matches_type(value, &field.ty))
                {
                    return Err(BuildError::new(
                        "manifest_invalid",
                        format!("sync target input {key} has invalid type"),
                        format!("$.sync.targets[{index}].inputs.{key}"),
                    ));
                }
            }
        }
    }
    Ok(())
}

fn validate_reconcile(entities: &[Entity], operations: &[Operation]) -> Result<(), BuildError> {
    for op in operations {
        let Some(reconcile) = &op.reconcile else {
            continue;
        };
        let path = format!("$.operations.{}.reconcile", op.name);
        let Some(lookup) = operations
            .iter()
            .find(|candidate| candidate.name == reconcile.lookup_operation)
        else {
            return Err(BuildError::new(
                "invalid_reconcile",
                "lookup_operation does not exist",
                path,
            ));
        };
        if lookup.kind != "read" {
            return Err(BuildError::new(
                "invalid_reconcile",
                "lookup_operation must be read",
                path,
            ));
        }
        for (lookup_field, value) in &reconcile.lookup_input {
            let Some(input_spec) = lookup.input.get(lookup_field) else {
                return Err(BuildError::new(
                    "invalid_reconcile",
                    format!("lookup_input field {lookup_field} is not in lookup input"),
                    path.clone(),
                ));
            };
            match value {
                Value::String(text) => {
                    if !op.input.contains_key(text) && !value_matches_type(value, &input_spec.ty) {
                        return Err(BuildError::new(
                            "invalid_reconcile",
                            format!("lookup_input value for {lookup_field} is unknown"),
                            path.clone(),
                        ));
                    }
                }
                other if value_matches_type(other, &input_spec.ty) => {}
                _ => {
                    return Err(BuildError::new(
                        "invalid_reconcile",
                        format!("lookup_input value for {lookup_field} has invalid type"),
                        path.clone(),
                    ))
                }
            }
        }
        let lookup_fields = output_fields(entities, &lookup.output)?;
        for key in &reconcile.keys {
            if !lookup_fields.contains_key(key) {
                return Err(BuildError::new(
                    "invalid_reconcile",
                    format!("reconcile key {key} is not in lookup output"),
                    path.clone(),
                ));
            }
            let mapped = reconcile
                .lookup_key_map
                .get(key)
                .map(String::as_str)
                .unwrap_or(key);
            if !op.input.contains_key(mapped) {
                return Err(BuildError::new(
                    "invalid_reconcile",
                    format!("reconcile key {key} is not mapped to a mutation input"),
                    path.clone(),
                ));
            }
        }
        for key in reconcile.lookup_key_map.keys() {
            if !reconcile.keys.contains(key) {
                return Err(BuildError::new(
                    "invalid_reconcile",
                    format!("lookup_key_map key {key} is not in reconcile keys"),
                    path.clone(),
                ));
            }
        }
        let result_root = reconcile.result_field.split('.').next().unwrap_or("");
        if !lookup_fields.contains_key(result_root) {
            return Err(BuildError::new(
                "invalid_reconcile",
                format!(
                    "result_field {} is not in lookup output",
                    reconcile.result_field
                ),
                path,
            ));
        }
    }
    Ok(())
}

pub fn parse_manifest(value: &Value) -> Result<Manifest, BuildError> {
    let obj = as_object(value, "$")?;
    reject_unknown(
        obj,
        &[
            "manifest_version",
            "name",
            "contract_version",
            "schedule",
            "base_url",
            "sync",
            "entities",
            "operations",
            "llm",
        ],
        "$",
    )?;
    let manifest_version = obj
        .get("manifest_version")
        .and_then(Value::as_u64)
        .ok_or_else(|| {
            BuildError::new(
                "manifest_invalid",
                "manifest_version is required",
                "$.manifest_version",
            )
        })?;
    if manifest_version != SUPPORTED_MANIFEST_VERSION {
        return Err(BuildError::new(
            "unsupported_version",
            format!("unsupported manifest_version {manifest_version}"),
            "$.manifest_version",
        ));
    }
    let name = require_str(obj, "name", "$")?.to_string();
    if !valid_name(&name) {
        return Err(BuildError::new(
            "invalid_name",
            "invalid connector name",
            "$.name",
        ));
    }
    let contract_version = require_str(obj, "contract_version", "$")?.to_string();
    if !valid_semver(&contract_version) {
        return Err(BuildError::new(
            "manifest_invalid",
            "contract_version must be semver",
            "$.contract_version",
        ));
    }
    let schedule = match obj.get("schedule") {
        None | Some(Value::Null) => None,
        Some(Value::String(value)) if !value.is_empty() => Some(value.clone()),
        Some(_) => {
            return Err(BuildError::new(
                "manifest_invalid",
                "schedule must be a non-empty string",
                "$.schedule",
            ))
        }
    };
    let base_url = match obj.get("base_url") {
        None | Some(Value::Null) => None,
        Some(Value::String(value))
            if value.starts_with("http://") || value.starts_with("https://") =>
        {
            Some(value.clone())
        }
        Some(_) => {
            return Err(BuildError::new(
                "manifest_invalid",
                "base_url must be an http(s) URL",
                "$.base_url",
            ))
        }
    };
    let sync = parse_sync(obj.get("sync"), "$.sync")?;
    let entity_values = obj
        .get("entities")
        .and_then(Value::as_array)
        .filter(|items| !items.is_empty())
        .ok_or_else(|| {
            BuildError::new("manifest_invalid", "entities are required", "$.entities")
        })?;
    let mut entity_names = BTreeSet::new();
    let mut entities = Vec::new();
    for (index, entity) in entity_values.iter().enumerate() {
        entities.push(parse_entity(
            entity,
            &format!("$.entities[{index}]"),
            &mut entity_names,
        )?);
    }
    let op_values = obj
        .get("operations")
        .and_then(Value::as_array)
        .filter(|items| !items.is_empty())
        .ok_or_else(|| {
            BuildError::new(
                "manifest_invalid",
                "operations are required",
                "$.operations",
            )
        })?;
    let mut op_names = BTreeSet::new();
    let mut operations = Vec::new();
    for (index, op) in op_values.iter().enumerate() {
        operations.push(parse_operation(
            op,
            &format!("$.operations[{index}]"),
            &entities,
            &mut op_names,
        )?);
    }
    validate_reconcile(&entities, &operations)?;
    validate_sync_inputs(&sync, &entities, &operations)?;
    let mut symbols = BTreeSet::new();
    for entity in &entities {
        let entity_pascal = pascal_symbol(&entity.name);
        let key_symbol = format!("{entity_pascal}Key");
        for symbol in [entity_pascal.clone(), key_symbol] {
            if !symbols.insert(symbol.clone()) {
                return Err(BuildError::new(
                    "symbol_collision",
                    format!("generated symbol collision for {symbol}"),
                    "$.entities",
                ));
            }
        }
        for (field_name, field) in &entity.fields {
            if matches!(field.ty, FieldType::Enum(_)) {
                let enum_symbol = format!("{}{}", entity_pascal, pascal_symbol(field_name));
                if !symbols.insert(enum_symbol.clone()) {
                    return Err(BuildError::new(
                        "symbol_collision",
                        format!("generated symbol collision for {enum_symbol}"),
                        "$.entities",
                    ));
                }
            }
        }
    }
    for op in &operations {
        let op_pascal = pascal_symbol(&op.name);
        let mut names = Vec::new();
        if !op.input.is_empty() {
            names.push(format!("{op_pascal}Input"));
        }
        if matches!(op.output, OutputSpec::Schema { .. }) {
            names.push(format!("{op_pascal}Output"));
        }
        for symbol in names {
            if !symbols.insert(symbol.clone()) {
                return Err(BuildError::new(
                    "symbol_collision",
                    format!("generated symbol collision for {symbol}"),
                    "$.operations",
                ));
            }
        }
    }
    let uses_source_target = entities.iter().any(|e| {
        e.fields
            .values()
            .any(|f| f.source.as_deref() == Some("target"))
    });
    if uses_source_target && sync.targets.is_empty() {
        return Err(BuildError::new(
            "manifest_invalid",
            "sync.targets required for source: target fields",
            "$.sync.targets",
        ));
    }
    for entity in &entities {
        for (field_name, field) in &entity.fields {
            if field.source.as_deref() == Some("input")
                && field.required
                && !sync.inputs.contains_key(field_name)
            {
                return Err(BuildError::new(
                    "missing_field",
                    format!("sync.inputs missing required source: input field {field_name}"),
                    format!("$.sync.inputs.{field_name}"),
                ));
            }
        }
    }
    let llm = match obj.get("llm") {
        Some(value) => Some(parse_llm(value, "$.llm", &name)?),
        None => None,
    };
    Ok(Manifest {
        manifest_version,
        name,
        contract_version,
        schedule,
        base_url,
        sync,
        entities,
        operations,
        llm,
    })
}
