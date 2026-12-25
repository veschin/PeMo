use crate::manifest::{Entity, FieldSpec, FieldType, Manifest, Operation, OutputSpec};
use crate::BuildError;
use serde_json::{json, Map, Value};
use std::io::Write;
use std::process::{Command, Stdio};

const KEYWORDS: &[&str] = &[
    "as", "break", "const", "continue", "crate", "else", "enum", "extern", "false", "fn", "for",
    "if", "impl", "in", "let", "loop", "match", "mod", "move", "mut", "pub", "ref", "return",
    "self", "Self", "static", "struct", "super", "trait", "true", "type", "unsafe", "use", "where",
    "while", "async", "await", "dyn", "abstract", "become", "box", "do", "final", "macro",
    "override", "priv", "typeof", "unsized", "virtual", "yield", "try",
];

fn pascal(name: &str) -> String {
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

fn rust_ident(name: &str) -> String {
    if KEYWORDS.contains(&name) {
        format!("r#{name}")
    } else {
        name.to_string()
    }
}

fn enum_type_name(entity: &Entity, field: &str) -> String {
    format!("{}{}", pascal(&entity.name), pascal(field))
}

fn field_rust_type(field: &FieldSpec, entity: Option<&Entity>, field_name: &str) -> String {
    let base = match (&field.ty, entity) {
        (FieldType::Enum(_), Some(entity)) => enum_type_name(entity, field_name),
        (ty, _) => ty.rust_type(),
    };
    if field.required {
        base
    } else {
        format!("Option<{base}>")
    }
}

fn sample_value(ty: &FieldType, field_name: &str, _is_key: bool) -> Value {
    match ty {
        FieldType::String => {
            if field_name.contains("email") {
                json!("fixture@example.invalid")
            } else if field_name.contains("path") || field_name == "file_path" {
                json!("README.md")
            } else if field_name.contains("branch") {
                json!("main")
            } else if field_name == "url"
                || field_name.contains("web_url")
                || field_name.ends_with("_url")
            {
                json!("http://mock-gitlab:8080/demo/fixture")
            } else {
                json!("fixture")
            }
        }
        FieldType::Int64 => {
            if field_name.contains("project") {
                json!(101)
            } else {
                json!(1)
            }
        }
        FieldType::Bool => json!(false),
        FieldType::Decimal => json!(1.0),
        FieldType::Timestamp => json!("2026-01-01T00:00:00Z"),
        FieldType::Json => json!({"fixture": true}),
        FieldType::Array(_) => json!([]),
        FieldType::Enum(values) => json!(values
            .first()
            .cloned()
            .unwrap_or_else(|| "fixture".to_string())),
    }
}

pub fn rustfmt_source(source: &str) -> String {
    let Ok(mut child) = Command::new("rustfmt")
        .args(["--edition", "2021"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
    else {
        return source.to_string();
    };
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(source.as_bytes());
    }
    match child.wait_with_output() {
        Ok(output) if output.status.success() => {
            String::from_utf8(output.stdout).unwrap_or_else(|_| source.to_string())
        }
        _ => source.to_string(),
    }
}

pub fn render_types(manifest: &Manifest) -> Result<String, BuildError> {
    let mut out = String::new();
    out.push_str("use serde::{Deserialize, Serialize};\n\n");
    let mut entities: Vec<&Entity> = manifest.entities.iter().collect();
    entities.sort_by(|a, b| a.name.cmp(&b.name));
    for entity in &entities {
        for (field_name, field) in &entity.fields {
            if let FieldType::Enum(values) = &field.ty {
                out.push_str(&format!(
                    "#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]\npub enum {} {{\n",
                    enum_type_name(entity, field_name)
                ));
                for value in values {
                    out.push_str(&format!(
                        "    #[serde(rename = \"{value}\")]\n    {},\n",
                        pascal(value)
                    ));
                }
                out.push_str("}\n\n");
            }
        }
    }
    for entity in &entities {
        let key_name = format!("{}Key", pascal(&entity.name));
        out.push_str(&format!(
            "#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]\npub struct {key_name} {{\n"
        ));
        for key_field in &entity.stable_key {
            let field = &entity.fields[key_field];
            let ty = field_rust_type(field, Some(entity), key_field);
            out.push_str(&format!("    pub {}: {},\n", rust_ident(key_field), ty));
        }
        out.push_str("}\n\n");
    }
    for entity in &entities {
        let name = pascal(&entity.name);
        out.push_str(&format!(
            "#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]\npub struct {name} {{\n"
        ));
        for (field_name, field) in &entity.fields {
            let ty = field_rust_type(field, Some(entity), field_name);
            if !field.required {
                out.push_str("    #[serde(default)]\n");
            }
            out.push_str(&format!("    pub {}: {},\n", rust_ident(field_name), ty));
        }
        out.push_str("}\n\n");
    }
    let mut operations: Vec<&Operation> = manifest.operations.iter().collect();
    operations.sort_by(|a, b| a.name.cmp(&b.name));
    for op in &operations {
        let input_name = format!("{}Input", pascal(&op.name));
        if !op.input.is_empty() {
            out.push_str(&format!(
                "#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]\npub struct {input_name} {{\n"
            ));
            for (field_name, field) in &op.input {
                let ty = field_rust_type(field, None, field_name);
                if !field.required {
                    out.push_str("    #[serde(default)]\n");
                }
                out.push_str(&format!("    pub {}: {},\n", rust_ident(field_name), ty));
            }
            out.push_str("}\n\n");
        }
        if let OutputSpec::Schema { fields, .. } = &op.output {
            let output_name = format!("{}Output", pascal(&op.name));
            out.push_str(&format!(
                "#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]\npub struct {output_name} {{\n"
            ));
            for (field_name, field) in fields {
                let ty = field_rust_type(field, None, field_name);
                if !field.required {
                    out.push_str("    #[serde(default)]\n");
                }
                out.push_str(&format!("    pub {}: {},\n", rust_ident(field_name), ty));
            }
            out.push_str("}\n\n");
        }
    }
    Ok(out)
}

fn path_expr(field: &FieldSpec, ident: &str) -> String {
    let is_text = matches!(
        field.ty,
        FieldType::String | FieldType::Timestamp | FieldType::Enum(_)
    );
    if field.required {
        if is_text {
            format!("input.{ident}.as_str()")
        } else {
            format!("&input.{ident}.to_string()")
        }
    } else if is_text {
        format!("input.{ident}.as_deref().unwrap_or_default()")
    } else {
        format!("&input.{ident}.map(|v| v.to_string()).unwrap_or_default()")
    }
}

pub fn render_client(manifest: &Manifest) -> Result<String, BuildError> {
    let mut out = String::new();
    out.push_str("use crate::types::*;\n\n");
    out.push_str("#[derive(Debug, Clone, PartialEq, Eq)]\npub struct ClientError {\n    pub code: String,\n    pub message: String,\n    pub retryable: bool,\n    pub retry_after_ms: u64,\n}\n");
    out.push_str("impl ClientError {\n    pub fn new(code: &str, message: impl Into<String>) -> Self {\n        Self { code: code.to_string(), message: message.into(), retryable: false, retry_after_ms: 0 }\n    }\n}\n");
    out.push_str("impl std::fmt::Display for ClientError {\n    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {\n        write!(f, \"{}: {}\", self.code, self.message)\n    }\n}\nimpl std::error::Error for ClientError {}\n\n");
    out.push_str("pub trait ConnectorTransport {\n    fn call(\n        &self,\n        method: &str,\n        path: &str,\n        body: Option<serde_json::Value>,\n        idempotency_key: Option<&str>,\n    ) -> Result<serde_json::Value, ClientError>;\n}\n\n");
    out.push_str("#[derive(Debug, Clone, PartialEq, Eq)]\npub struct IdempotencyKey(String);\n");
    out.push_str("impl IdempotencyKey {\n    pub fn new(value: impl Into<String>) -> Result<Self, ClientError> {\n        let value = value.into();\n        if value.is_empty() || value.len() > 200 || !value.is_ascii() {\n            return Err(ClientError::new(\"idempotency_key_invalid\", \"idempotency key must be 1..=200 ASCII characters\"));\n        }\n        Ok(Self(value))\n    }\n    pub fn as_str(&self) -> &str { &self.0 }\n}\n\n");
    let mut operations: Vec<&Operation> = manifest.operations.iter().collect();
    operations.sort_by(|a, b| a.name.cmp(&b.name));
    let uses_query = operations.iter().any(|op| {
        if op.method != "GET" {
            return false;
        }
        op.input
            .keys()
            .any(|name| !op.path.contains(&format!("{{{name}}}")))
    });
    if uses_query {
        out.push_str(
            "fn query_value<T: serde::Serialize>(value: &T) -> String {\n    let text = serde_json::to_string(value).unwrap_or_default();\n    let trimmed = text.trim_matches('\"');\n    trimmed.replace(' ', \"%20\").replace('#', \"%23\")\n}\n\n",
        );
    }
    let client_name = format!("{}Client", pascal(&manifest.name));
    out.push_str(&format!(
        "pub struct {client_name}<T: ConnectorTransport> {{\n    transport: T,\n}}\n\nimpl<T: ConnectorTransport> {client_name}<T> {{\n    pub fn new(transport: T) -> Self {{\n        Self {{ transport }}\n    }}\n"
    ));
    for op in &operations {
        out.push_str(&render_client_method(manifest, op)?);
    }
    out.push_str("}\n");
    Ok(out)
}

fn render_client_method(manifest: &Manifest, op: &Operation) -> Result<String, BuildError> {
    let is_mutation = op.kind == "mutation";
    let input_ty = format!("{}Input", pascal(&op.name));
    let mut params = Vec::new();
    if !op.input.is_empty() {
        params.push(format!("input: {input_ty}"));
    }
    if is_mutation {
        params.push("idempotency_key: IdempotencyKey".to_string());
    }
    let output_ty = match &op.output {
        OutputSpec::Entity { entity, list, .. } => {
            let base = pascal(entity);
            if *list {
                format!("Vec<{base}>")
            } else {
                base
            }
        }
        OutputSpec::Schema { list, .. } => {
            let base = format!("{}Output", pascal(&op.name));
            if *list {
                format!("Vec<{base}>")
            } else {
                base
            }
        }
    };
    let mut out = String::new();
    out.push_str(&format!(
        "\n    pub fn {}(&self, {}) -> Result<{output_ty}, ClientError> {{\n",
        op.name,
        params.join(", ")
    ));
    let mut path_fields = Vec::new();
    let mut replacements = Vec::new();
    for (field_name, field) in &op.input {
        let placeholder = format!("{{{field_name}}}");
        if op.path.contains(&placeholder) {
            path_fields.push(field_name.clone());
            let expr = path_expr(field, &rust_ident(field_name));
            replacements.push(format!(
                "        path = path.replace({placeholder:?}, {expr});\n"
            ));
        }
    }
    let query_fields: Vec<(&String, &FieldSpec)> = if op.method == "GET" {
        op.input
            .iter()
            .filter(|(name, _)| !path_fields.contains(name))
            .collect()
    } else {
        Vec::new()
    };
    let has_mut_path = !replacements.is_empty() || !query_fields.is_empty();
    out.push_str(&format!(
        "        let {}path = String::from({:?});\n",
        if has_mut_path { "mut " } else { "" },
        op.path
    ));
    for replacement in replacements {
        out.push_str(&replacement);
    }
    if !query_fields.is_empty() {
        out.push_str("        let mut query: Vec<String> = Vec::new();\n");
        for (field_name, field) in &query_fields {
            let ident = rust_ident(field_name);
            if field.required {
                out.push_str(&format!(
                    "        query.push(format!({:?}, query_value(&input.{ident})));\n",
                    format!("{field_name}={{}}")
                ));
            } else {
                out.push_str(&format!(
                    "        if let Some(value) = &input.{ident} {{\n            query.push(format!({:?}, query_value(value)));\n        }}\n",
                    format!("{field_name}={{}}")
                ));
            }
        }
        out.push_str("        if !query.is_empty() {\n            path.push('?');\n            path.push_str(&query.join(\"&\"));\n        }\n");
    }
    let body_expr = if op.method == "GET" {
        "None".to_string()
    } else if op.input.is_empty() {
        "Some(serde_json::json!({}))".to_string()
    } else {
        "Some(serde_json::to_value(&input).map_err(|e| ClientError::new(\"invalid_input\", e.to_string()))?)".to_string()
    };
    let key_expr = if is_mutation {
        "Some(idempotency_key.as_str())"
    } else {
        "None"
    };
    out.push_str(&format!(
        "        let response = self.transport.call({:?}, &path, {body_expr}, {key_expr})?;\n",
        op.method
    ));
    out.push_str("        let data = response.get(\"data\").cloned().unwrap_or(response);\n");
    let envelope = op.output.envelope_field().map(|s| s.to_string());
    let extract_for_list = match &envelope {
        Some(env) => format!(
            "        let items = data.get(\"items\").or_else(|| data.get({env:?})).cloned().unwrap_or(data);\n"
        ),
        None => "        let items = data.get(\"items\").cloned().unwrap_or(data);\n".to_string(),
    };
    let extract_for_single = match &envelope {
        Some(env) => format!("        let data = data.get({env:?}).cloned().unwrap_or(data);\n"),
        None => String::new(),
    };
    let parse = match &op.output {
        OutputSpec::Entity { entity, list, .. } => {
            let ty = pascal(entity);
            if *list {
                format!(
                    "{extract_for_list}        serde_json::from_value::<Vec<{ty}>>(items).map_err(|e| ClientError::new(\"upstream_response_invalid\", e.to_string()))\n"
                )
            } else {
                format!(
                    "{extract_for_single}        serde_json::from_value::<{ty}>(data).map_err(|e| ClientError::new(\"upstream_response_invalid\", e.to_string()))\n"
                )
            }
        }
        OutputSpec::Schema { list, .. } => {
            let ty = format!("{}Output", pascal(&op.name));
            if *list {
                format!(
                    "{extract_for_list}        serde_json::from_value::<Vec<{ty}>>(items).map_err(|e| ClientError::new(\"upstream_response_invalid\", e.to_string()))\n"
                )
            } else {
                format!(
                    "{extract_for_single}        serde_json::from_value::<{ty}>(data).map_err(|e| ClientError::new(\"upstream_response_invalid\", e.to_string()))\n"
                )
            }
        }
    };
    out.push_str(&parse);
    out.push_str("    }\n");
    let _ = manifest;
    Ok(out)
}

fn field_schema(field: &FieldSpec) -> Value {
    let mut map = match field.ty.schema_object() {
        Value::Object(map) => map,
        _ => Map::new(),
    };
    if matches!(field.ty, FieldType::Timestamp) {
        map.insert("format".into(), json!("date-time"));
    }
    if let Some(default) = &field.default {
        map.insert("default".into(), default.clone());
    }
    Value::Object(map)
}

pub fn render_schema(manifest: &Manifest) -> Value {
    let mut defs = Map::new();
    let mut entities: Vec<&Entity> = manifest.entities.iter().collect();
    entities.sort_by(|a, b| a.name.cmp(&b.name));
    for entity in entities {
        let mut properties = Map::new();
        let mut required = Vec::new();
        for (name, field) in &entity.fields {
            properties.insert(name.clone(), field_schema(field));
            if field.required {
                required.push(json!(name));
            }
        }
        defs.insert(
            entity.name.clone(),
            json!({
                "type": "object",
                "additionalProperties": false,
                "properties": properties,
                "required": required
            }),
        );
    }
    let mut operations = Vec::new();
    let mut ops: Vec<&Operation> = manifest.operations.iter().collect();
    ops.sort_by(|a, b| a.name.cmp(&b.name));
    for op in ops {
        let mut input_props = Map::new();
        let mut input_required = Vec::new();
        for (name, field) in &op.input {
            input_props.insert(name.clone(), field_schema(field));
            if field.required {
                input_required.push(json!(name));
            }
        }
        defs.insert(
            format!("{}_input", op.name),
            json!({"type": "object", "additionalProperties": false, "properties": input_props, "required": input_required}),
        );
        let output_ref = match &op.output {
            OutputSpec::Entity { entity, .. } => json!({"$ref": format!("#/$defs/{entity}")}),
            OutputSpec::Schema { fields, .. } => {
                let mut props = Map::new();
                let mut req = Vec::new();
                for (name, field) in fields {
                    props.insert(name.clone(), field_schema(field));
                    if field.required {
                        req.push(json!(name));
                    }
                }
                let def_name = format!("{}_output", op.name);
                defs.insert(def_name.clone(), json!({"type": "object", "additionalProperties": false, "properties": props, "required": req}));
                json!({"$ref": format!("#/$defs/{def_name}")})
            }
        };
        let mut op_entry = Map::new();
        op_entry.insert("kind".into(), json!(op.kind));
        op_entry.insert("method".into(), json!(op.method));
        op_entry.insert("path".into(), json!(op.path));
        op_entry.insert("permissions".into(), json!(op.permissions));
        op_entry.insert(
            "input".into(),
            json!({"$ref": format!("#/$defs/{}_input", op.name)}),
        );
        if op.output.list() {
            op_entry.insert(
                "output".into(),
                json!({"type": "array", "items": output_ref}),
            );
        } else {
            op_entry.insert("output".into(), output_ref);
        }
        operations.push(Value::Object(op_entry));
    }
    json!({
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "title": format!("{} connector contract v{}", manifest.name, manifest.contract_version),
        "type": "object",
        "$defs": defs,
        "x-operations": operations
    })
}

pub fn render_fixtures(manifest: &Manifest) -> Value {
    let mut entities = Map::new();
    let mut list: Vec<&Entity> = manifest.entities.iter().collect();
    list.sort_by(|a, b| a.name.cmp(&b.name));
    for entity in list {
        let mut obj = Map::new();
        for (field_name, field) in &entity.fields {
            obj.insert(
                field_name.clone(),
                sample_value(
                    &field.ty,
                    field_name,
                    entity.stable_key.contains(field_name),
                ),
            );
        }
        entities.insert(entity.name.clone(), Value::Object(obj));
    }
    json!({"connector": manifest.name, "contract_version": manifest.contract_version, "entities": entities})
}

pub fn render_contract_tests(manifest: &Manifest) -> Result<String, BuildError> {
    let mut out = String::new();
    out.push_str("use crate::types::*;\nuse crate::client::*;\n\n");
    let mut entities: Vec<&Entity> = manifest.entities.iter().collect();
    entities.sort_by(|a, b| a.name.cmp(&b.name));
    out.push_str("#[test]\nfn fixtures_deserialize_into_generated_entity_types() {\n");
    for entity in &entities {
        let mut obj = Map::new();
        for (field_name, field) in &entity.fields {
            obj.insert(
                field_name.clone(),
                sample_value(
                    &field.ty,
                    field_name,
                    entity.stable_key.contains(field_name),
                ),
            );
        }
        let text = serde_json::to_string(&Value::Object(obj)).unwrap_or_default();
        out.push_str(&format!(
            "    let _: {} = serde_json::from_str(r###\"{}\"###).expect(\"fixture {} deserializes\");\n",
            pascal(&entity.name),
            text,
            entity.name
        ));
    }
    for entity in &entities {
        for (field_name, field) in &entity.fields {
            if let FieldType::Enum(values) = &field.ty {
                for value in values {
                    out.push_str(&format!(
                        "    assert_eq!(serde_json::to_string(&{}{}::{}).unwrap(), r###\"\"{}\"\"###);\n",
                        pascal(&entity.name),
                        pascal(field_name),
                        pascal(value),
                        value
                    ));
                }
            }
        }
    }
    out.push_str("}\n\n#[test]\nfn generated_key_types_exist() {\n");
    for entity in &entities {
        let key_name = format!("{}Key", pascal(&entity.name));
        let mut fields = Vec::new();
        for key_field in &entity.stable_key {
            let field = &entity.fields[key_field];
            let value = match &field.ty {
                FieldType::String | FieldType::Timestamp => "\"fixture\".to_string()".to_string(),
                FieldType::Int64 => "1".to_string(),
                FieldType::Bool => "false".to_string(),
                FieldType::Decimal => "1.0".to_string(),
                FieldType::Enum(values) => {
                    format!(
                        "{}{}::{}",
                        pascal(&entity.name),
                        pascal(key_field),
                        pascal(values.first().map(|s| s.as_str()).unwrap_or("Fixture"))
                    )
                }
                _ => "serde_json::json!({})".to_string(),
            };
            fields.push(format!("{}: {}", rust_ident(key_field), value));
        }
        out.push_str(&format!(
            "    let _: {} = {} {{ {} }};\n",
            key_name,
            key_name,
            fields.join(", ")
        ));
    }
    out.push_str("}\n\n#[test]\nfn idempotency_key_validation() {\n    assert!(IdempotencyKey::new(\"\").is_err());\n    assert!(IdempotencyKey::new(\"llm-docs:101:abc:mr\").is_ok());\n}\n");
    let _ = manifest;
    Ok(out)
}
