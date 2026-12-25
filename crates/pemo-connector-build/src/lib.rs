pub mod ddl;
pub mod diff;
pub mod generate;
pub mod manifest;

use std::collections::BTreeMap;
use std::path::Path;

pub use manifest::{parse_manifest, Entity, FieldSpec, FieldType, Manifest, Operation, OutputSpec};

const VALIDATION_CODES: &[&str] = &[
    "unknown_field",
    "missing_field",
    "unsupported_version",
    "invalid_name",
    "duplicate_name",
    "unknown_type",
    "missing_stable_key",
    "unknown_entity",
    "invalid_operation",
    "unkeyed_mutation_forbidden",
    "symbol_collision",
    "unknown_permission",
    "invalid_reconcile",
    "invalid_output",
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BuildError {
    pub code: String,
    pub detail_code: Option<String>,
    pub message: String,
    pub path: String,
}

impl BuildError {
    pub fn new(code: &str, message: impl Into<String>, path: impl Into<String>) -> Self {
        if VALIDATION_CODES.contains(&code) {
            Self {
                code: "manifest_invalid".to_string(),
                detail_code: Some(code.to_string()),
                message: message.into(),
                path: path.into(),
            }
        } else {
            Self {
                code: code.to_string(),
                detail_code: None,
                message: message.into(),
                path: path.into(),
            }
        }
    }

    pub fn detail(&self) -> &str {
        self.detail_code.as_deref().unwrap_or(&self.code)
    }

    pub fn to_json(&self) -> serde_json::Value {
        serde_json::json!({
            "error": {
                "code": self.code,
                "message": self.message,
                "details": [{"path": self.path, "code": self.detail(), "message": self.message}]
            }
        })
    }
}

impl std::fmt::Display for BuildError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {} (at {})", self.code, self.message, self.path)
    }
}

impl std::error::Error for BuildError {}

pub fn load_manifest(path: &Path) -> Result<Manifest, BuildError> {
    let text = std::fs::read_to_string(path).map_err(|e| {
        BuildError::new(
            "manifest_io",
            format!("cannot read manifest: {e}"),
            path.display().to_string(),
        )
    })?;
    let value: serde_json::Value = serde_yaml::from_str(&text).map_err(|e| {
        BuildError::new(
            "manifest_invalid",
            format!("invalid YAML: {e}"),
            path.display().to_string(),
        )
    })?;
    parse_manifest(&value)
}

pub fn generate_all(manifest: &Manifest) -> Result<BTreeMap<String, String>, BuildError> {
    let mut files = BTreeMap::new();
    let normalized = manifest.to_normalized_json();
    files.insert(
        "manifest.json".to_string(),
        format!(
            "{}\n",
            serde_json::to_string_pretty(&normalized).unwrap_or_default()
        ),
    );
    files.insert(
        "types.rs".to_string(),
        generate::rustfmt_source(&generate::render_types(manifest)?),
    );
    files.insert(
        "client.rs".to_string(),
        generate::rustfmt_source(&generate::render_client(manifest)?),
    );
    files.insert(
        "schema.json".to_string(),
        format!(
            "{}\n",
            serde_json::to_string_pretty(&generate::render_schema(manifest)).unwrap_or_default()
        ),
    );
    files.insert("ddl.sql".to_string(), ddl::render_ddl(manifest));
    files.insert(
        "fixtures.json".to_string(),
        format!(
            "{}\n",
            serde_json::to_string_pretty(&generate::render_fixtures(manifest)).unwrap_or_default()
        ),
    );
    files.insert(
        "contract_tests.rs".to_string(),
        generate::rustfmt_source(&generate::render_contract_tests(manifest)?),
    );
    Ok(files)
}

pub fn generate_to_dir(manifest: &Manifest, out: &Path) -> Result<Vec<String>, BuildError> {
    let files = generate_all(manifest)?;
    std::fs::create_dir_all(out).map_err(|e| {
        BuildError::new(
            "write_failed",
            format!("cannot create output directory: {e}"),
            out.display().to_string(),
        )
    })?;
    for (name, content) in &files {
        let path = out.join(name);
        std::fs::write(&path, content).map_err(|e| {
            BuildError::new(
                "write_failed",
                format!("cannot write {}: {e}", path.display()),
                path.display().to_string(),
            )
        })?;
    }
    Ok(files.keys().cloned().collect())
}

pub fn check_drift(manifest: &Manifest, out: &Path) -> Result<(), BuildError> {
    let files = generate_all(manifest)?;
    for (name, expected) in &files {
        let path = out.join(name);
        let actual = std::fs::read_to_string(&path).map_err(|_| {
            BuildError::new(
                "artifact_drift",
                format!("missing generated artifact {name}"),
                path.display().to_string(),
            )
        })?;
        if &actual != expected {
            return Err(BuildError::new(
                "artifact_drift",
                format!("generated artifact {name} differs from manifest"),
                path.display().to_string(),
            ));
        }
    }
    let mut extra: Vec<String> = Vec::new();
    let entries = std::fs::read_dir(out).map_err(|e| {
        BuildError::new(
            "artifact_drift",
            format!("cannot read output directory: {e}"),
            out.display().to_string(),
        )
    })?;
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if !files.contains_key(&name) {
            extra.push(name);
        }
    }
    if !extra.is_empty() {
        extra.sort();
        return Err(BuildError::new(
            "artifact_drift",
            format!("unexpected artifacts: {}", extra.join(", ")),
            out.display().to_string(),
        ));
    }
    Ok(())
}
