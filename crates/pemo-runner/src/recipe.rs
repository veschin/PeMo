use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};

use crate::error::RunnerError;

#[derive(Clone, Debug, Default)]
pub struct BudgetSpec {
    pub max_turns: Option<u64>,
    pub max_tokens: Option<u64>,
    pub max_cost_usd: Option<f64>,
    pub deadline_sec: Option<u64>,
}

#[derive(Clone, Debug)]
pub struct InputVersionSpec {
    pub algorithm: String,
    pub paths: Vec<String>,
    pub output_paths: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct MessageSpec {
    pub role: String,
    pub content: String,
}

#[derive(Clone, Debug)]
pub struct ForeachSpec {
    pub list: Vec<Value>,
    pub var: String,
}

#[derive(Clone, Debug)]
pub struct ReadOpSpec {
    pub operation: String,
    pub input: Map<String, Value>,
    pub foreach: Option<ForeachSpec>,
    pub optional: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Step {
    pub name: String,
    pub seq: u32,
    pub kind: String,
    pub input_schema: Value,
    pub output_schema: Value,
    pub views: Vec<String>,
    pub query: Map<String, Value>,
    pub operations: Vec<ReadOpSpec>,
    pub model: Option<String>,
    pub request_messages: Vec<MessageSpec>,
    pub response_schema: Option<Value>,
    pub fixture_marker: Option<String>,
    pub command: Vec<String>,
    pub working_dir: String,
    pub timeout_sec: u64,
    pub env_allowlist: Vec<String>,
    pub check_name: Option<String>,
    pub allow_paths: Vec<String>,
    pub builtin: Option<String>,
    pub broken_source: Option<String>,
    pub broken_content: Option<String>,
    pub env: std::collections::BTreeMap<String, String>,
    pub on_failure: Option<String>,
    pub operation: Option<String>,
    pub idempotency_template: Option<String>,
    pub input_mapping: Map<String, Value>,
    pub output_paths: Vec<String>,
    pub prompt: Option<String>,
    pub tools: Vec<String>,
}

impl Step {
    pub fn output_properties(&self) -> Option<&Map<String, Value>> {
        self.output_schema
            .get("properties")
            .and_then(Value::as_object)
    }

    pub fn input_required(&self) -> Vec<String> {
        self.input_schema
            .get("required")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default()
    }
}

#[derive(Clone, Debug)]
pub struct Recipe {
    pub name: String,
    pub version: String,
    pub target_type: String,
    pub target_required_fields: Vec<String>,
    pub auto_merge: bool,
    pub loop_guard: bool,
    pub input_version: InputVersionSpec,
    pub budget: BudgetSpec,
    pub pi_enabled: bool,
    pub steps: Vec<Step>,
}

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

fn reject_unknown(
    map: &Map<String, Value>,
    allowed: &[&str],
    path: &str,
) -> Result<(), RunnerError> {
    for key in map.keys() {
        if !allowed.contains(&key.as_str()) {
            return Err(RunnerError::invalid_recipe(format!(
                "unknown field {path}.{key}"
            )));
        }
    }
    Ok(())
}

fn as_object<'a>(value: &'a Value, path: &str) -> Result<&'a Map<String, Value>, RunnerError> {
    value
        .as_object()
        .ok_or_else(|| RunnerError::invalid_recipe(format!("{path} must be an object")))
}

fn require_str<'a>(
    map: &'a Map<String, Value>,
    key: &str,
    path: &str,
) -> Result<&'a str, RunnerError> {
    map.get(key)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| RunnerError::invalid_recipe(format!("{path}.{key} is required")))
}

fn positive_u64(value: &Value, path: &str) -> Result<u64, RunnerError> {
    value
        .as_u64()
        .filter(|v| *v > 0)
        .ok_or_else(|| RunnerError::invalid_recipe(format!("{path} must be a positive integer")))
}

fn validate_schema_shape(value: &Value, path: &str, root_object: bool) -> Result<(), RunnerError> {
    let map = as_object(value, path)?;
    let allowed = [
        "type",
        "properties",
        "required",
        "items",
        "enum",
        "additionalProperties",
        "description",
        "default",
    ];
    reject_unknown(map, &allowed, path)?;
    let ty = require_str(map, "type", path)?;
    if !matches!(
        ty,
        "object" | "array" | "string" | "integer" | "number" | "boolean" | "json"
    ) {
        return Err(RunnerError::invalid_recipe(format!(
            "{path}.type {ty} is unknown"
        )));
    }
    if root_object && ty != "object" {
        return Err(RunnerError::invalid_recipe(format!(
            "{path}.type must be object"
        )));
    }
    if let Some(props) = map.get("properties") {
        let props = props.as_object().ok_or_else(|| {
            RunnerError::invalid_recipe(format!("{path}.properties must be an object"))
        })?;
        for (name, schema) in props {
            validate_schema_shape(schema, &format!("{path}.properties.{name}"), false)?;
        }
    }
    if let Some(required) = map.get("required") {
        let required = required.as_array().ok_or_else(|| {
            RunnerError::invalid_recipe(format!("{path}.required must be an array"))
        })?;
        for item in required {
            if item.as_str().map(|s| s.is_empty()).unwrap_or(true) {
                return Err(RunnerError::invalid_recipe(format!(
                    "{path}.required must contain names"
                )));
            }
        }
    }
    if let Some(items) = map.get("items") {
        validate_schema_shape(items, &format!("{path}.items"), false)?;
    }
    if let Some(enum_values) = map.get("enum") {
        if !enum_values.is_array() || enum_values.as_array().map(|a| a.is_empty()).unwrap_or(true) {
            return Err(RunnerError::invalid_recipe(format!(
                "{path}.enum must be a non-empty array"
            )));
        }
    }
    if let Some(extra) = map.get("additionalProperties") {
        if !extra.is_boolean() {
            return Err(RunnerError::invalid_recipe(format!(
                "{path}.additionalProperties must be boolean"
            )));
        }
    }
    Ok(())
}

pub fn validate_value(schema: &Value, value: &Value, path: &str) -> Result<(), String> {
    let Some(map) = schema.as_object() else {
        return Ok(());
    };
    let ty = map.get("type").and_then(Value::as_str).unwrap_or("json");
    let type_ok = match ty {
        "object" => value.is_object(),
        "array" => value.is_array(),
        "string" => value.is_string(),
        "integer" => value.as_i64().is_some() || value.as_u64().is_some(),
        "number" => value.is_number(),
        "boolean" => value.is_boolean(),
        "json" => true,
        _ => false,
    };
    if !type_ok {
        return Err(format!("{path} must be {ty}"));
    }
    if let Some(enum_values) = map.get("enum").and_then(Value::as_array) {
        if !enum_values.contains(value) {
            return Err(format!("{path} must be one of the enum values"));
        }
    }
    if let Some(obj) = value.as_object() {
        if let Some(required) = map.get("required").and_then(Value::as_array) {
            for key in required.iter().filter_map(Value::as_str) {
                if !obj.contains_key(key) {
                    return Err(format!("{path}.{key} is required"));
                }
            }
        }
        if let Some(props) = map.get("properties").and_then(Value::as_object) {
            for (key, subschema) in props {
                if let Some(item) = obj.get(key) {
                    validate_value(subschema, item, &format!("{path}.{key}"))?;
                }
            }
        }
        if map.get("additionalProperties").and_then(Value::as_bool) == Some(false) {
            if let Some(props) = map.get("properties").and_then(Value::as_object) {
                for key in obj.keys() {
                    if !props.contains_key(key) {
                        return Err(format!("{path}.{key} is an unexpected field"));
                    }
                }
            }
        }
    }
    if let Some(items) = value.as_array() {
        if let Some(subschema) = map.get("items") {
            for (index, item) in items.iter().enumerate() {
                validate_value(subschema, item, &format!("{path}[{index}]"))?;
            }
        }
    }
    Ok(())
}

pub fn glob_match(pattern: &str, path: &str) -> bool {
    fn inner(pattern: &[u8], path: &[u8]) -> bool {
        if pattern.is_empty() {
            return path.is_empty();
        }
        if pattern.starts_with(b"**") {
            let rest = &pattern[2..];
            if rest.first() == Some(&b'/') && inner(&rest[1..], path) {
                return true;
            }
            for i in 0..=path.len() {
                if inner(rest, &path[i..]) {
                    return true;
                }
            }
            return false;
        }
        match pattern[0] {
            b'*' => {
                if inner(&pattern[1..], path) {
                    return true;
                }
                for i in 0..path.len() {
                    if path[i] == b'/' {
                        break;
                    }
                    if inner(&pattern[1..], &path[i + 1..]) {
                        return true;
                    }
                }
                false
            }
            b'?' => !path.is_empty() && path[0] != b'/' && inner(&pattern[1..], &path[1..]),
            byte => !path.is_empty() && path[0] == byte && inner(&pattern[1..], &path[1..]),
        }
    }
    inner(pattern.as_bytes(), path.as_bytes())
}

pub fn matches_any(patterns: &[String], path: &str) -> bool {
    patterns.iter().any(|pattern| glob_match(pattern, path))
}

pub fn compute_input_version(recipe: &Recipe, files: &[(String, String)]) -> String {
    let mut selected: Vec<(String, String)> = files
        .iter()
        .filter(|(path, _)| {
            matches_any(&recipe.input_version.paths, path)
                && !matches_any(&recipe.input_version.output_paths, path)
        })
        .cloned()
        .collect();
    selected.sort_by(|a, b| a.0.cmp(&b.0));
    let mut hasher = Sha256::new();
    for (path, content) in selected {
        hasher.update(path.as_bytes());
        hasher.update(b"\0");
        hasher.update(sha256_hex(content.as_bytes()).as_bytes());
        hasher.update(b"\n");
    }
    let digest = hasher.finalize();
    let mut out = String::with_capacity(64);
    for byte in digest {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

pub fn parse_recipe(yaml: &str) -> Result<Recipe, RunnerError> {
    parse_recipe_with_pi(yaml, true)
}

pub fn parse_recipe_with_pi(yaml: &str, pi_image_available: bool) -> Result<Recipe, RunnerError> {
    let value: Value = serde_yaml::from_str(yaml)
        .map_err(|e| RunnerError::invalid_recipe(format!("invalid YAML: {e}")))?;
    let root = as_object(&value, "recipe")?;
    reject_unknown(
        root,
        &[
            "recipe_version",
            "name",
            "version",
            "target",
            "auto_merge",
            "loop_guard",
            "input_version",
            "budget",
            "pi",
            "steps",
        ],
        "recipe",
    )?;
    if root.get("recipe_version").and_then(Value::as_u64) != Some(1) {
        return Err(RunnerError::invalid_recipe("recipe_version must be 1"));
    }
    let name = require_str(root, "name", "recipe")?.to_string();
    if !is_slug(&name) {
        return Err(RunnerError::invalid_recipe(
            "recipe.name must be [a-z][a-z0-9-]*",
        ));
    }
    let version = require_str(root, "version", "recipe")?.to_string();
    if !is_semver(&version) {
        return Err(RunnerError::invalid_recipe("recipe.version must be semver"));
    }
    let target = as_object(
        root.get("target")
            .ok_or_else(|| RunnerError::invalid_recipe("recipe.target is required"))?,
        "recipe.target",
    )?;
    reject_unknown(target, &["type", "required_fields"], "recipe.target")?;
    let target_type = require_str(target, "type", "recipe.target")?.to_string();
    if !matches!(
        target_type.as_str(),
        "repository" | "service" | "space" | "task" | "page" | "project" | "global"
    ) {
        return Err(RunnerError::invalid_recipe("recipe.target.type is unknown"));
    }
    let required_fields = target
        .get("required_fields")
        .and_then(Value::as_array)
        .ok_or_else(|| RunnerError::invalid_recipe("recipe.target.required_fields is required"))?;
    let mut target_required_fields = Vec::new();
    for item in required_fields {
        let field = item.as_str().filter(|s| !s.is_empty()).ok_or_else(|| {
            RunnerError::invalid_recipe("target.required_fields entries must be strings")
        })?;
        target_required_fields.push(field.to_string());
    }
    let auto_merge = root
        .get("auto_merge")
        .map(|v| {
            v.as_bool()
                .ok_or_else(|| RunnerError::invalid_recipe("auto_merge must be boolean"))
        })
        .transpose()?
        .unwrap_or(false);
    let loop_guard = root
        .get("loop_guard")
        .map(|v| {
            v.as_bool()
                .ok_or_else(|| RunnerError::invalid_recipe("loop_guard must be boolean"))
        })
        .transpose()?
        .unwrap_or(true);
    let input_version = parse_input_version(root)?;
    let budget = parse_budget(root)?;
    let mut pi_enabled = false;
    if let Some(pi) = root.get("pi") {
        let pi = as_object(pi, "recipe.pi")?;
        reject_unknown(pi, &["enabled"], "recipe.pi")?;
        pi_enabled = pi
            .get("enabled")
            .map(|v| {
                v.as_bool()
                    .ok_or_else(|| RunnerError::invalid_recipe("pi.enabled must be boolean"))
            })
            .transpose()?
            .unwrap_or(false);
    }
    if pi_enabled && !pi_image_available {
        return Err(RunnerError::invalid_recipe(
            "pi.enabled requires a recipe image that contains Pi/Node 22.19+",
        ));
    }
    let steps_value = root
        .get("steps")
        .and_then(Value::as_array)
        .filter(|items| !items.is_empty())
        .ok_or_else(|| RunnerError::invalid_recipe("recipe.steps must be a non-empty array"))?;
    let mut steps = Vec::new();
    for (index, item) in steps_value.iter().enumerate() {
        steps.push(parse_step(item, &format!("recipe.steps[{index}]"))?);
    }
    steps.sort_by_key(|step| step.seq);
    let mut names = std::collections::BTreeSet::new();
    for (index, step) in steps.iter().enumerate() {
        if step.seq as usize != index + 1 {
            return Err(RunnerError::invalid_recipe(
                "step seq values must be contiguous starting at 1",
            ));
        }
        if !names.insert(step.name.clone()) {
            return Err(RunnerError::invalid_recipe(format!(
                "duplicate step name {}",
                step.name
            )));
        }
    }
    for window in steps.windows(2) {
        let previous = &window[0];
        let current = &window[1];
        let previous_props = previous
            .output_schema
            .get("properties")
            .and_then(Value::as_object);
        for required in current.input_required() {
            let present = previous_props
                .map(|props| props.contains_key(&required))
                .unwrap_or(false);
            if !present {
                return Err(RunnerError::new(
                    "step_type_mismatch",
                    format!(
                        "step {} requires input field {} not produced by step {}",
                        current.name, required, previous.name
                    ),
                    false,
                    0,
                ));
            }
        }
    }
    for step in &steps {
        if step.kind == "mutation" {
            let has_verify = steps
                .iter()
                .any(|candidate| candidate.kind == "verify" && candidate.seq < step.seq);
            if !has_verify {
                return Err(RunnerError::new(
                    "verification_gate_missing",
                    format!("mutation step {} has no preceding verify step", step.name),
                    false,
                    0,
                ));
            }
        }
    }
    if auto_merge && !steps.iter().any(|step| step.kind == "verify") {
        return Err(RunnerError::invalid_recipe(
            "auto_merge requires a verify step",
        ));
    }
    if pi_enabled && !steps.iter().any(|step| step.kind == "pi") {
        return Err(RunnerError::invalid_recipe(
            "pi.enabled requires at least one pi step",
        ));
    }
    Ok(Recipe {
        name,
        version,
        target_type,
        target_required_fields,
        auto_merge,
        loop_guard,
        input_version,
        budget,
        pi_enabled,
        steps,
    })
}

fn parse_input_version(root: &Map<String, Value>) -> Result<InputVersionSpec, RunnerError> {
    let value = root
        .get("input_version")
        .ok_or_else(|| RunnerError::invalid_recipe("recipe.input_version is required"))?;
    let map = as_object(value, "recipe.input_version")?;
    reject_unknown(
        map,
        &["algorithm", "paths", "output_paths"],
        "recipe.input_version",
    )?;
    let algorithm = require_str(map, "algorithm", "recipe.input_version")?.to_string();
    if algorithm != "sha256" {
        return Err(RunnerError::invalid_recipe(
            "input_version.algorithm must be sha256",
        ));
    }
    let paths = string_list(map.get("paths"), "input_version.paths", false)?;
    let output_paths = string_list(map.get("output_paths"), "input_version.output_paths", true)?;
    Ok(InputVersionSpec {
        algorithm,
        paths,
        output_paths,
    })
}

fn parse_budget(root: &Map<String, Value>) -> Result<BudgetSpec, RunnerError> {
    let Some(value) = root.get("budget") else {
        return Ok(BudgetSpec::default());
    };
    let map = value
        .as_object()
        .ok_or_else(|| RunnerError::invalid_recipe("recipe.budget must be an object"))?;
    for key in map.keys() {
        if !matches!(
            key.as_str(),
            "max_turns" | "max_tokens" | "max_cost_usd" | "deadline_sec"
        ) {
            return Err(RunnerError::new(
                "invalid_budget",
                format!("unknown budget field {key}"),
                false,
                0,
            ));
        }
    }
    let mut budget = BudgetSpec::default();
    if let Some(v) = map.get("max_turns") {
        budget.max_turns = Some(v.as_u64().filter(|n| *n > 0).ok_or_else(|| {
            RunnerError::new(
                "invalid_budget",
                "max_turns must be a positive integer",
                false,
                0,
            )
        })?);
    }
    if let Some(v) = map.get("max_tokens") {
        budget.max_tokens = Some(v.as_u64().filter(|n| *n > 0).ok_or_else(|| {
            RunnerError::new(
                "invalid_budget",
                "max_tokens must be a positive integer",
                false,
                0,
            )
        })?);
    }
    if let Some(v) = map.get("max_cost_usd") {
        budget.max_cost_usd = Some(
            v.as_f64()
                .filter(|n| n.is_finite() && *n > 0.0)
                .ok_or_else(|| {
                    RunnerError::new("invalid_budget", "max_cost_usd must be positive", false, 0)
                })?,
        );
    }
    if let Some(v) = map.get("deadline_sec") {
        budget.deadline_sec = Some(v.as_u64().filter(|n| *n > 0 && *n <= 86_400).ok_or_else(
            || RunnerError::new("invalid_budget", "deadline_sec must be 1..=86400", false, 0),
        )?);
    }
    Ok(budget)
}

fn string_list(
    value: Option<&Value>,
    path: &str,
    allow_empty: bool,
) -> Result<Vec<String>, RunnerError> {
    let Some(value) = value else {
        if allow_empty {
            return Ok(Vec::new());
        }
        return Err(RunnerError::invalid_recipe(format!("{path} is required")));
    };
    let items = value
        .as_array()
        .ok_or_else(|| RunnerError::invalid_recipe(format!("{path} must be an array")))?;
    if items.is_empty() && !allow_empty {
        return Err(RunnerError::invalid_recipe(format!(
            "{path} must not be empty"
        )));
    }
    let mut out = Vec::new();
    for item in items {
        let text = item.as_str().filter(|s| !s.is_empty()).ok_or_else(|| {
            RunnerError::invalid_recipe(format!("{path} entries must be strings"))
        })?;
        out.push(text.to_string());
    }
    Ok(out)
}

fn parse_step(value: &Value, path: &str) -> Result<Step, RunnerError> {
    let map = as_object(value, path)?;
    let kind = require_str(map, "kind", path)?.to_string();
    let common = ["name", "seq", "kind", "input", "output"];
    match kind.as_str() {
        "facts" => reject_unknown(
            map,
            &[common.as_slice(), &["views", "query"]].concat(),
            path,
        )?,
        "connector_read" => {
            reject_unknown(map, &[common.as_slice(), &["operations"]].concat(), path)?
        }
        "llm" => reject_unknown(
            map,
            &[
                common.as_slice(),
                &[
                    "model",
                    "request_messages",
                    "response_schema",
                    "fixture_marker",
                ],
            ]
            .concat(),
            path,
        )?,
        "sandbox" => reject_unknown(
            map,
            &[
                common.as_slice(),
                &["command", "working_dir", "timeout_sec", "env_allowlist"],
            ]
            .concat(),
            path,
        )?,
        "verify" => reject_unknown(
            map,
            &[
                common.as_slice(),
                &[
                    "check_name",
                    "command",
                    "builtin",
                    "working_dir",
                    "allow_paths",
                    "broken_source",
                    "broken_content",
                    "env",
                    "on_failure",
                ],
            ]
            .concat(),
            path,
        )?,
        "mutation" => reject_unknown(
            map,
            &[
                common.as_slice(),
                &[
                    "operation",
                    "idempotency_template",
                    "input_mapping",
                    "output_paths",
                ],
            ]
            .concat(),
            path,
        )?,
        "pi" => reject_unknown(
            map,
            &[
                common.as_slice(),
                &["prompt", "tools", "response_schema", "timeout_sec"],
            ]
            .concat(),
            path,
        )?,
        other => {
            return Err(RunnerError::invalid_recipe(format!(
                "{path}.kind {other} is unknown"
            )))
        }
    }
    let name = require_str(map, "name", path)?.to_string();
    if !is_ident(&name) {
        return Err(RunnerError::invalid_recipe(format!(
            "{path}.name must be [a-z][a-z0-9_]*"
        )));
    }
    let seq = positive_u64(
        map.get("seq")
            .ok_or_else(|| RunnerError::invalid_recipe(format!("{path}.seq is required")))?,
        &format!("{path}.seq"),
    )? as u32;
    let input_schema = map
        .get("input")
        .ok_or_else(|| RunnerError::invalid_recipe(format!("{path}.input is required")))?;
    validate_schema_shape(input_schema, &format!("{path}.input"), true)?;
    let output_schema = map
        .get("output")
        .ok_or_else(|| RunnerError::invalid_recipe(format!("{path}.output is required")))?;
    validate_schema_shape(output_schema, &format!("{path}.output"), true)?;
    let mut step = Step {
        name,
        seq,
        kind: kind.clone(),
        input_schema: input_schema.clone(),
        output_schema: output_schema.clone(),
        working_dir: "/workspace".to_string(),
        timeout_sec: 300,
        ..Default::default()
    };
    match kind.as_str() {
        "facts" => {
            step.views = string_list(map.get("views"), &format!("{path}.views"), false)?;
            if let Some(query) = map.get("query") {
                step.query = as_object(query, &format!("{path}.query"))?.clone();
            }
        }
        "connector_read" => {
            let operations = map
                .get("operations")
                .and_then(Value::as_array)
                .filter(|items| !items.is_empty())
                .ok_or_else(|| {
                    RunnerError::invalid_recipe(format!("{path}.operations is required"))
                })?;
            for (index, item) in operations.iter().enumerate() {
                let op_path = format!("{path}.operations[{index}]");
                let op = as_object(item, &op_path)?;
                reject_unknown(op, &["operation", "input", "foreach", "optional"], &op_path)?;
                let operation = require_str(op, "operation", &op_path)?.to_string();
                if !operation.contains('.') {
                    return Err(RunnerError::invalid_recipe(format!(
                        "{op_path}.operation must be <connector>.<operation>"
                    )));
                }
                let input = op
                    .get("input")
                    .map(|v| as_object(v, &format!("{op_path}.input")).cloned())
                    .transpose()?
                    .unwrap_or_default();
                let foreach = if let Some(value) = op.get("foreach") {
                    let fmap = as_object(value, &format!("{op_path}.foreach"))?;
                    reject_unknown(fmap, &["list", "as"], &format!("{op_path}.foreach"))?;
                    let list = fmap
                        .get("list")
                        .and_then(Value::as_array)
                        .cloned()
                        .ok_or_else(|| {
                            RunnerError::invalid_recipe(format!(
                                "{op_path}.foreach.list must be an array"
                            ))
                        })?;
                    let var = require_str(fmap, "as", &format!("{op_path}.foreach"))?.to_string();
                    if !is_ident(&var) {
                        return Err(RunnerError::invalid_recipe(format!(
                            "{op_path}.foreach.as must be an identifier"
                        )));
                    }
                    Some(ForeachSpec { list, var })
                } else {
                    None
                };
                let optional = op
                    .get("optional")
                    .map(|value| {
                        value.as_bool().ok_or_else(|| {
                            RunnerError::invalid_recipe(format!(
                                "{op_path}.optional must be a boolean"
                            ))
                        })
                    })
                    .transpose()?
                    .unwrap_or(false);
                step.operations.push(ReadOpSpec {
                    operation,
                    input,
                    foreach,
                    optional,
                });
            }
        }
        "llm" => {
            step.model = Some(require_str(map, "model", path)?.to_string());
            let messages = map
                .get("request_messages")
                .and_then(Value::as_array)
                .filter(|items| !items.is_empty())
                .ok_or_else(|| {
                    RunnerError::invalid_recipe(format!("{path}.request_messages is required"))
                })?;
            for (index, item) in messages.iter().enumerate() {
                let mpath = format!("{path}.request_messages[{index}]");
                let message = as_object(item, &mpath)?;
                reject_unknown(message, &["role", "content"], &mpath)?;
                let role = require_str(message, "role", &mpath)?.to_string();
                if !matches!(role.as_str(), "system" | "user" | "assistant" | "tool") {
                    return Err(RunnerError::invalid_recipe(format!(
                        "{mpath}.role is invalid"
                    )));
                }
                let content = require_str(message, "content", &mpath)?.to_string();
                step.request_messages.push(MessageSpec { role, content });
            }
            let response_schema = map.get("response_schema").ok_or_else(|| {
                RunnerError::invalid_recipe(format!("{path}.response_schema is required"))
            })?;
            validate_schema_shape(response_schema, &format!("{path}.response_schema"), false)?;
            step.response_schema = Some(response_schema.clone());
            if let Some(marker) = map.get("fixture_marker") {
                step.fixture_marker = Some(
                    marker
                        .as_str()
                        .filter(|s| !s.is_empty())
                        .ok_or_else(|| {
                            RunnerError::invalid_recipe(format!(
                                "{path}.fixture_marker must be a string"
                            ))
                        })?
                        .to_string(),
                );
            }
        }
        "sandbox" => {
            step.command = command_list(map, path)?;
            step.working_dir = map
                .get("working_dir")
                .and_then(Value::as_str)
                .unwrap_or("/workspace")
                .to_string();
            if let Some(v) = map.get("timeout_sec") {
                step.timeout_sec = positive_u64(v, &format!("{path}.timeout_sec"))?;
            }
            step.env_allowlist = string_list(
                map.get("env_allowlist"),
                &format!("{path}.env_allowlist"),
                true,
            )?;
        }
        "verify" => {
            step.check_name = Some(require_str(map, "check_name", path)?.to_string());
            let builtin = match map.get("builtin") {
                None => None,
                Some(value) => {
                    let name = value
                        .as_str()
                        .filter(|name| *name == "docs_check")
                        .ok_or_else(|| {
                            RunnerError::invalid_recipe(format!(
                                "{path}.builtin must be docs_check"
                            ))
                        })?;
                    Some(name.to_string())
                }
            };
            if builtin.is_none() {
                step.command = command_list(map, path)?;
            } else if map.contains_key("command") {
                return Err(RunnerError::invalid_recipe(format!(
                    "{path} cannot set both builtin and command"
                )));
            }
            step.builtin = builtin;
            step.working_dir = require_str(map, "working_dir", path)?.to_string();
            step.allow_paths =
                string_list(map.get("allow_paths"), &format!("{path}.allow_paths"), true)?;
            let on_failure = require_str(map, "on_failure", path)?;
            if on_failure != "fail" {
                return Err(RunnerError::invalid_recipe(format!(
                    "{path}.on_failure must be fail"
                )));
            }
            step.on_failure = Some(on_failure.to_string());
            match (map.get("broken_source"), map.get("broken_content")) {
                (None, None) => {}
                (Some(source), Some(content)) => {
                    let source = source
                        .as_str()
                        .filter(|s| !s.is_empty() && !s.starts_with('/') && !s.contains('\0'))
                        .ok_or_else(|| {
                            RunnerError::invalid_recipe(format!(
                                "{path}.broken_source must be a safe relative path"
                            ))
                        })?;
                    if source
                        .split('/')
                        .any(|part| part.is_empty() || part == "." || part == "..")
                    {
                        return Err(RunnerError::invalid_recipe(format!(
                            "{path}.broken_source must not contain traversal parts"
                        )));
                    }
                    let content = content.as_str().filter(|s| !s.is_empty()).ok_or_else(|| {
                        RunnerError::invalid_recipe(format!(
                            "{path}.broken_content must be a non-empty string"
                        ))
                    })?;
                    step.broken_source = Some(source.to_string());
                    step.broken_content = Some(content.to_string());
                }
                _ => {
                    return Err(RunnerError::invalid_recipe(format!(
                        "{path}.broken_source and {path}.broken_content must be set together"
                    )));
                }
            }
            if let Some(env) = map.get("env") {
                let env = as_object(env, &format!("{path}.env"))?;
                for (key, value) in env {
                    if key.is_empty()
                        || !key
                            .chars()
                            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
                    {
                        return Err(RunnerError::invalid_recipe(format!(
                            "{path}.env.{key} must be an uppercase environment name"
                        )));
                    }
                    let value = value
                        .as_str()
                        .filter(|s| !s.contains('\0'))
                        .ok_or_else(|| {
                            RunnerError::invalid_recipe(format!(
                                "{path}.env.{key} must be a string"
                            ))
                        })?;
                    step.env.insert(key.clone(), value.to_string());
                }
            }
        }
        "mutation" => {
            let operation = require_str(map, "operation", path)?.to_string();
            if !operation.contains('.') {
                return Err(RunnerError::invalid_recipe(format!(
                    "{path}.operation must be <connector>.<operation>"
                )));
            }
            step.operation = Some(operation);
            let template = require_str(map, "idempotency_template", path)?.to_string();
            if !template.contains("{input_hash}") {
                return Err(RunnerError::invalid_recipe(format!(
                    "{path}.idempotency_template must contain {{input_hash}}"
                )));
            }
            step.idempotency_template = Some(template);
            let mapping = map
                .get("input_mapping")
                .map(|v| as_object(v, &format!("{path}.input_mapping")).cloned())
                .transpose()?
                .unwrap_or_default();
            step.input_mapping = mapping;
            let output_paths = map
                .get("output_paths")
                .and_then(Value::as_array)
                .ok_or_else(|| {
                    RunnerError::invalid_recipe(format!("{path}.output_paths is required"))
                })?;
            for item in output_paths {
                let text = item.as_str().filter(|s| !s.is_empty()).ok_or_else(|| {
                    RunnerError::invalid_recipe(format!(
                        "{path}.output_paths entries must be strings"
                    ))
                })?;
                step.output_paths.push(text.to_string());
            }
        }
        "pi" => {
            step.prompt = Some(require_str(map, "prompt", path)?.to_string());
            let tools = map
                .get("tools")
                .and_then(Value::as_array)
                .map(|items| {
                    items
                        .iter()
                        .filter_map(Value::as_str)
                        .map(str::to_string)
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            step.tools = tools;
            let schema = map.get("response_schema").ok_or_else(|| {
                RunnerError::invalid_recipe(format!("{path}.response_schema is required"))
            })?;
            validate_schema_shape(schema, &format!("{path}.response_schema"), false)?;
            step.response_schema = Some(schema.clone());
            if let Some(v) = map.get("timeout_sec") {
                step.timeout_sec = positive_u64(v, &format!("{path}.timeout_sec"))?;
            }
        }
        _ => {}
    }
    Ok(step)
}

fn command_list(map: &Map<String, Value>, path: &str) -> Result<Vec<String>, RunnerError> {
    let command = map
        .get("command")
        .and_then(Value::as_array)
        .filter(|items| !items.is_empty())
        .ok_or_else(|| RunnerError::invalid_recipe(format!("{path}.command is required")))?;
    let mut out = Vec::new();
    for item in command {
        let text = item.as_str().filter(|s| !s.is_empty()).ok_or_else(|| {
            RunnerError::invalid_recipe(format!("{path}.command entries must be strings"))
        })?;
        out.push(text.to_string());
    }
    Ok(out)
}

fn is_slug(name: &str) -> bool {
    let mut chars = name.chars();
    match chars.next() {
        Some(first) if first.is_ascii_lowercase() => {}
        _ => return false,
    }
    chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

fn is_ident(name: &str) -> bool {
    let mut chars = name.chars();
    match chars.next() {
        Some(first) if first.is_ascii_lowercase() => {}
        _ => return false,
    }
    chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

fn is_semver(version: &str) -> bool {
    let parts: Vec<&str> = version.split('.').collect();
    parts.len() == 3
        && parts
            .iter()
            .all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()))
}

pub fn recipe_output_value(step: &Step, full: &Value) -> Value {
    let Some(props) = step.output_properties() else {
        return full.clone();
    };
    let Some(obj) = full.as_object() else {
        return full.clone();
    };
    let mut out = Map::new();
    for key in props.keys() {
        if let Some(value) = obj.get(key) {
            out.insert(key.clone(), value.clone());
        }
    }
    Value::Object(out)
}

pub fn step_input_hash(
    recipe: &Recipe,
    target: &Value,
    job_input_version: &str,
    step: &Step,
    input: &Value,
) -> String {
    sha256_hex(
        canonical_json(&json!({
            "recipe": recipe.name,
            "recipe_version": recipe.version,
            "target": target,
            "job_input_version": job_input_version,
            "step_name": step.name,
            "seq": step.seq,
            "input": input,
        }))
        .as_bytes(),
    )
}
