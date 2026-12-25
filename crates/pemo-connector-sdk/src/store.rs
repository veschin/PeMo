use pemo_connector_build::{Entity, FieldType};
use postgres::Client;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

use crate::error::SdkError;

pub fn sha256_hex(input: &[u8]) -> String {
    let digest = Sha256::digest(input);
    let mut out = String::with_capacity(64);
    for byte in digest {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

pub fn canonical_json(value: &Value) -> String {
    serde_json::to_string(value).unwrap_or_default()
}

pub fn canonical_hash(value: &Value) -> String {
    sha256_hex(canonical_json(value).as_bytes())
}

pub fn stable_entity_key(entity: &Entity, payload: &Value) -> Result<String, SdkError> {
    let mut parts = Vec::new();
    for field in &entity.stable_key {
        let value = payload.get(field).ok_or_else(|| {
            SdkError::invalid_input(format!(
                "entity {} is missing stable key field {field}",
                entity.name
            ))
        })?;
        let text = match value {
            Value::String(s) => s.clone(),
            Value::Number(n) => n.to_string(),
            Value::Bool(b) => b.to_string(),
            Value::Null => {
                return Err(SdkError::invalid_input(format!(
                    "entity {} stable key {field} is null",
                    entity.name
                )))
            }
            other => canonical_json(other),
        };
        parts.push(format!("{}:{}={}:{}", field.len(), field, text.len(), text));
    }
    Ok(parts.join(";"))
}

pub fn record_version_for(entity: &Entity, payload: &Value, content_hash: &str) -> String {
    if let Some(spec) = &entity.record_version {
        if let Some(field) = &spec.field {
            if let Some(value) = payload.get(field) {
                return match value {
                    Value::String(s) => s.clone(),
                    Value::Number(n) => n.to_string(),
                    Value::Bool(b) => b.to_string(),
                    other => canonical_json(other),
                };
            }
        }
    }
    content_hash.to_string()
}

pub fn pg_config(db_url: &str) -> postgres::Config {
    let mut config = postgres::Config::new();
    if let Some(rest) = db_url
        .strip_prefix("postgres://")
        .or_else(|| db_url.strip_prefix("postgresql://"))
    {
        let enabled_ssl = rest.contains("sslmode=disable");
        let clean = if enabled_ssl {
            rest.split('?').next().unwrap_or(rest)
        } else {
            rest
        };
        let (auth, host_db) = clean.split_once('@').unwrap_or(("", clean));
        let (user, password) = auth.split_once(':').unwrap_or((auth, ""));
        let (host_port, db) = host_db.split_once('/').unwrap_or((host_db, ""));
        let (host, port) = host_port.rsplit_once(':').unwrap_or((host_port, "5432"));
        if !user.is_empty() {
            config.user(user);
        }
        if !password.is_empty() {
            config.password(password);
        }
        if !host.is_empty() {
            config.host(host);
        }
        if let Ok(port) = port.parse::<u16>() {
            config.port(port);
        }
        if !db.is_empty() {
            config.dbname(db);
        }
    }
    config.connect_timeout(std::time::Duration::from_secs(5));
    config
}

pub fn connect(db_url: &str) -> Result<Client, SdkError> {
    pg_config(db_url)
        .connect(postgres::NoTls)
        .map_err(|e| SdkError::internal(format!("database connection failed: {e}")))
}

/// Validate a scalar JSON value against a manifest field type.
pub fn value_matches_type(ty: &FieldType, value: &Value) -> bool {
    match ty {
        FieldType::String | FieldType::Timestamp => value.is_string(),
        FieldType::Int64 => value.as_i64().is_some() || value.as_u64().is_some(),
        FieldType::Bool => value.is_boolean(),
        FieldType::Decimal => value.is_number(),
        FieldType::Json => true,
        FieldType::Array(_) => value.is_array(),
        FieldType::Enum(values) => value
            .as_str()
            .map(|s| values.iter().any(|v| v == s))
            .unwrap_or(false),
    }
}

pub fn field_type_name(ty: &FieldType) -> String {
    match ty {
        FieldType::String => "string".into(),
        FieldType::Int64 => "int64".into(),
        FieldType::Bool => "bool".into(),
        FieldType::Decimal => "decimal".into(),
        FieldType::Timestamp => "timestamp".into(),
        FieldType::Json => "json".into(),
        FieldType::Array(inner) => format!("array<{}>", field_type_name(inner)),
        FieldType::Enum(values) => format!("enum[{}]", values.join(",")),
    }
}

pub fn action_lease_expired(
    created_at: chrono::DateTime<chrono::Utc>,
    now: chrono::DateTime<chrono::Utc>,
    lease_secs: i64,
) -> bool {
    created_at + chrono::Duration::seconds(lease_secs) <= now
}

pub fn row_scalar_text(row: &postgres::Row, index: usize) -> String {
    if let Ok(v) = row.try_get::<_, String>(index) {
        return v;
    }
    if let Ok(v) = row.try_get::<_, bool>(index) {
        return v.to_string();
    }
    if let Ok(v) = row.try_get::<_, i64>(index) {
        return v.to_string();
    }
    if let Ok(v) = row.try_get::<_, i32>(index) {
        return v.to_string();
    }
    if let Ok(v) = row.try_get::<_, Value>(index) {
        return v.to_string();
    }
    String::new()
}

/// Convert a jsonb row returned by `SELECT to_jsonb(v)` into a JSON value.
pub fn jsonb_row(row: &postgres::Row) -> Value {
    row.try_get::<_, Option<Value>>(0)
        .ok()
        .flatten()
        .unwrap_or(Value::Null)
}

pub fn params_map(pairs: &[(&str, Value)]) -> BTreeMap<String, Value> {
    let mut out = BTreeMap::new();
    for (k, v) in pairs {
        out.insert((*k).to_string(), v.clone());
    }
    out
}
