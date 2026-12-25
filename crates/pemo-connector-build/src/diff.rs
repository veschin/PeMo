use crate::ddl;
use crate::manifest::{Entity, FieldSpec, FieldType, Manifest, Operation, OutputSpec};
use crate::BuildError;
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;
use std::fmt::Write;

#[derive(Clone, Debug)]
pub struct ManifestChange {
    pub path: String,
    pub kind: String,
    pub code: String,
    pub message: String,
}

#[derive(Clone, Debug)]
pub struct DiffReport {
    pub compatible: bool,
    pub breaking: bool,
    pub major_bumped: bool,
    pub old_version: String,
    pub new_version: String,
    pub changes: Vec<ManifestChange>,
}

impl DiffReport {
    pub fn to_json(&self) -> Value {
        json!({
            "compatible": self.compatible,
            "breaking": self.breaking,
            "major_bumped": self.major_bumped,
            "old_version": self.old_version,
            "new_version": self.new_version,
            "changes": self.changes.iter().map(|change| json!({
                "path": change.path,
                "kind": change.kind,
                "code": change.code,
                "message": change.message,
            })).collect::<Vec<_>>(),
        })
    }
}

fn major_of(version: &str) -> u64 {
    version
        .split('.')
        .next()
        .and_then(|part| part.parse::<u64>().ok())
        .unwrap_or(0)
}

fn field_type_signature(ty: &FieldType) -> Value {
    match ty {
        FieldType::String => json!("string"),
        FieldType::Int64 => json!("int64"),
        FieldType::Bool => json!("bool"),
        FieldType::Decimal => json!("decimal"),
        FieldType::Timestamp => json!("timestamp"),
        FieldType::Json => json!("json"),
        FieldType::Array(inner) => json!({"array": field_type_signature(inner)}),
        FieldType::Enum(values) => json!({"enum": values}),
    }
}

fn field_signature(field: &FieldSpec) -> Value {
    json!({
        "type": field_type_signature(&field.ty),
        "required": field.required,
        "default": field.default,
        "source": field.source,
        "wire_path": field.wire_path,
        "target_path": field.target_path,
    })
}

fn field_types_equal(left: &FieldType, right: &FieldType) -> bool {
    field_type_signature(left) == field_type_signature(right)
}

fn enum_values(ty: &FieldType) -> Option<&Vec<String>> {
    match ty {
        FieldType::Enum(values) => Some(values),
        _ => None,
    }
}

fn output_signature(output: &OutputSpec) -> Value {
    match output {
        OutputSpec::Entity {
            entity,
            list,
            envelope_field,
        } => json!({
            "entity": entity,
            "list": list,
            "envelope_field": envelope_field,
        }),
        OutputSpec::Schema {
            fields,
            list,
            envelope_field,
        } => json!({
            "schema": fields.iter().map(|(name, spec)| (name.clone(), field_signature(spec))).collect::<BTreeMap<_, _>>(),
            "list": list,
            "envelope_field": envelope_field,
        }),
    }
}

fn push_change(
    changes: &mut Vec<ManifestChange>,
    path: String,
    kind: &str,
    code: &str,
    message: String,
) {
    changes.push(ManifestChange {
        path,
        kind: kind.to_string(),
        code: code.to_string(),
        message,
    });
}

fn diff_fields(
    changes: &mut Vec<ManifestChange>,
    base_path: &str,
    old_fields: &BTreeMap<String, FieldSpec>,
    new_fields: &BTreeMap<String, FieldSpec>,
) {
    for (name, old_field) in old_fields {
        let path = format!("{base_path}.{name}");
        match new_fields.get(name) {
            None => push_change(
                changes,
                path,
                "breaking",
                "field_removed",
                format!("field {name} was removed"),
            ),
            Some(new_field) => {
                if !field_types_equal(&old_field.ty, &new_field.ty) {
                    if let (Some(old_values), Some(new_values)) =
                        (enum_values(&old_field.ty), enum_values(&new_field.ty))
                    {
                        let removed: Vec<&String> = old_values
                            .iter()
                            .filter(|value| !new_values.contains(value))
                            .collect();
                        if !removed.is_empty() {
                            push_change(
                                changes,
                                path.clone(),
                                "breaking",
                                "enum_values_removed",
                                format!("enum values removed: {removed:?}"),
                            );
                        }
                        let added: Vec<&String> = new_values
                            .iter()
                            .filter(|value| !old_values.contains(value))
                            .collect();
                        if !added.is_empty() {
                            push_change(
                                changes,
                                path.clone(),
                                "compatible",
                                "enum_values_added",
                                format!("enum values added: {added:?}"),
                            );
                        }
                    } else {
                        push_change(
                            changes,
                            path.clone(),
                            "breaking",
                            "field_type_changed",
                            format!(
                                "field {name} type changed from {} to {}",
                                field_type_signature(&old_field.ty),
                                field_type_signature(&new_field.ty)
                            ),
                        );
                    }
                }
                if !old_field.required && new_field.required {
                    let has_default = new_field.default.is_some();
                    push_change(
                        changes,
                        path.clone(),
                        if has_default {
                            "compatible"
                        } else {
                            "breaking"
                        },
                        "field_became_required",
                        format!("field {name} became required"),
                    );
                }
                if old_field.required && !new_field.required {
                    push_change(
                        changes,
                        path.clone(),
                        "compatible",
                        "field_became_optional",
                        format!("field {name} became optional"),
                    );
                }
                if old_field.source != new_field.source
                    || old_field.wire_path != new_field.wire_path
                    || old_field.target_path != new_field.target_path
                {
                    push_change(
                        changes,
                        path.clone(),
                        "breaking",
                        "field_mapping_changed",
                        format!("field {name} source/wire_path/target_path changed"),
                    );
                }
                if old_field.default != new_field.default {
                    push_change(
                        changes,
                        path,
                        "compatible",
                        "field_default_changed",
                        format!("field {name} default changed"),
                    );
                }
            }
        }
    }
    for (name, new_field) in new_fields {
        if old_fields.contains_key(name) {
            continue;
        }
        let path = format!("{base_path}.{name}");
        let breaking = new_field.required && new_field.default.is_none();
        push_change(
            changes,
            path,
            if breaking { "breaking" } else { "compatible" },
            "field_added",
            format!(
                "field {name} added ({}{})",
                if new_field.required {
                    "required"
                } else {
                    "optional"
                },
                if new_field.default.is_some() {
                    ", with default"
                } else {
                    ""
                }
            ),
        );
    }
}

fn diff_entity(changes: &mut Vec<ManifestChange>, old_entity: &Entity, new_entity: &Entity) {
    let base = format!("entities.{}", new_entity.name);
    if old_entity.stable_key != new_entity.stable_key {
        push_change(
            changes,
            format!("{base}.stable_key"),
            "breaking",
            "stable_key_changed",
            format!(
                "stable_key changed from {:?} to {:?}",
                old_entity.stable_key, new_entity.stable_key
            ),
        );
    }
    let old_record_version = old_entity
        .record_version
        .as_ref()
        .map(|spec| json!({"field": spec.field, "fallback": spec.fallback}));
    let new_record_version = new_entity
        .record_version
        .as_ref()
        .map(|spec| json!({"field": spec.field, "fallback": spec.fallback}));
    if old_record_version != new_record_version {
        push_change(
            changes,
            format!("{base}.record_version"),
            "breaking",
            "record_version_changed",
            "record_version rule changed".to_string(),
        );
    }
    diff_fields(
        changes,
        &format!("{base}.fields"),
        &old_entity.fields,
        &new_entity.fields,
    );
}

fn operation_contract_signature(op: &Operation) -> Value {
    json!({
        "kind": op.kind,
        "method": op.method,
        "path": op.path,
        "permissions": op.permissions,
        "target_scope": op.target_scope,
        "target_bindings": op.target_bindings,
        "external_id_field": op.external_id_field,
        "idempotency": op.idempotency.as_ref().map(|spec| json!({"required": spec.required, "header": spec.header, "request_hash": spec.request_hash})),
        "reconcile": op.reconcile.as_ref().map(|spec| json!({"lookup_operation": spec.lookup_operation, "lookup_input": spec.lookup_input, "keys": spec.keys, "lookup_key_map": spec.lookup_key_map, "result_field": spec.result_field, "on_match": spec.on_match, "unique": spec.unique})),
        "output": output_signature(&op.output),
    })
}

fn diff_operation(changes: &mut Vec<ManifestChange>, old_op: &Operation, new_op: &Operation) {
    let base = format!("operations.{}", new_op.name);
    if old_op.kind != new_op.kind {
        push_change(
            changes,
            format!("{base}.kind"),
            "breaking",
            "operation_kind_changed",
            "operation kind changed".into(),
        );
    }
    if old_op.method != new_op.method {
        push_change(
            changes,
            format!("{base}.method"),
            "breaking",
            "operation_method_changed",
            "operation method changed".into(),
        );
    }
    if old_op.path != new_op.path {
        push_change(
            changes,
            format!("{base}.path"),
            "breaking",
            "operation_path_changed",
            "operation path changed".into(),
        );
    }
    if old_op.permissions != new_op.permissions {
        push_change(
            changes,
            format!("{base}.permissions"),
            "breaking",
            "operation_permissions_changed",
            "operation permissions changed".into(),
        );
    }
    if old_op.target_scope != new_op.target_scope {
        push_change(
            changes,
            format!("{base}.target_scope"),
            "breaking",
            "operation_scope_changed",
            "operation target_scope changed".into(),
        );
    }
    if old_op.target_bindings != new_op.target_bindings {
        push_change(
            changes,
            format!("{base}.target_bindings"),
            "breaking",
            "operation_target_bindings_changed",
            "operation target_bindings changed".into(),
        );
    }
    if old_op.external_id_field != new_op.external_id_field {
        push_change(
            changes,
            format!("{base}.external_id_field"),
            "breaking",
            "operation_output_changed",
            "operation external_id_field changed".into(),
        );
    }
    let old_spec = operation_contract_signature(old_op);
    let new_spec = operation_contract_signature(new_op);
    if old_spec["idempotency"] != new_spec["idempotency"] {
        push_change(
            changes,
            format!("{base}.idempotency"),
            "breaking",
            "operation_idempotency_changed",
            "operation idempotency rule changed".into(),
        );
    }
    if old_spec["reconcile"] != new_spec["reconcile"] {
        push_change(
            changes,
            format!("{base}.reconcile"),
            "breaking",
            "operation_reconcile_changed",
            "operation reconcile rule changed".into(),
        );
    }
    if old_spec["output"] != new_spec["output"] {
        push_change(
            changes,
            format!("{base}.output"),
            "breaking",
            "operation_output_changed",
            "operation output shape changed".into(),
        );
    }
    diff_fields(
        changes,
        &format!("{base}.input"),
        &old_op.input,
        &new_op.input,
    );
}

pub fn diff_manifests(old: &Manifest, new: &Manifest) -> DiffReport {
    let mut changes = Vec::new();
    let old_major = major_of(&old.contract_version);
    let new_major = major_of(&new.contract_version);
    let major_bumped = new_major > old_major;
    if new_major < old_major {
        push_change(
            &mut changes,
            "contract_version".into(),
            "breaking",
            "version_downgrade",
            format!(
                "contract_version downgraded from {} to {}",
                old.contract_version, new.contract_version
            ),
        );
    } else if major_bumped {
        push_change(
            &mut changes,
            "contract_version".into(),
            "info",
            "major_version_bump",
            format!(
                "contract_version major bumped from {} to {}",
                old.contract_version, new.contract_version
            ),
        );
    }
    if old.name != new.name {
        push_change(
            &mut changes,
            "name".into(),
            "breaking",
            "connector_renamed",
            format!("connector renamed from {} to {}", old.name, new.name),
        );
    }
    let old_entities: BTreeMap<String, &Entity> = old
        .entities
        .iter()
        .map(|entity| (entity.name.clone(), entity))
        .collect();
    let new_entities: BTreeMap<String, &Entity> = new
        .entities
        .iter()
        .map(|entity| (entity.name.clone(), entity))
        .collect();
    for (name, old_entity) in &old_entities {
        match new_entities.get(name) {
            None => push_change(
                &mut changes,
                format!("entities.{name}"),
                "breaking",
                "entity_removed",
                format!("entity {name} was removed"),
            ),
            Some(new_entity) => diff_entity(&mut changes, old_entity, new_entity),
        }
    }
    for name in new_entities.keys() {
        if !old_entities.contains_key(name) {
            push_change(
                &mut changes,
                format!("entities.{name}"),
                "compatible",
                "entity_added",
                format!("entity {name} added"),
            );
        }
    }
    let old_ops: BTreeMap<String, &Operation> = old
        .operations
        .iter()
        .map(|op| (op.name.clone(), op))
        .collect();
    let new_ops: BTreeMap<String, &Operation> = new
        .operations
        .iter()
        .map(|op| (op.name.clone(), op))
        .collect();
    for (name, old_op) in &old_ops {
        match new_ops.get(name) {
            None => push_change(
                &mut changes,
                format!("operations.{name}"),
                "breaking",
                "operation_removed",
                format!("operation {name} was removed"),
            ),
            Some(new_op) => diff_operation(&mut changes, old_op, new_op),
        }
    }
    for name in new_ops.keys() {
        if !old_ops.contains_key(name) {
            push_change(
                &mut changes,
                format!("operations.{name}"),
                "compatible",
                "operation_added",
                format!("operation {name} added"),
            );
        }
    }
    changes.sort_by(|a, b| {
        a.path
            .cmp(&b.path)
            .then(a.code.cmp(&b.code))
            .then(a.kind.cmp(&b.kind))
    });
    let breaking = changes.iter().any(|change| change.kind == "breaking");
    let compatible = !breaking || (major_bumped && old.name == new.name && new_major >= old_major);
    DiffReport {
        compatible,
        breaking,
        major_bumped,
        old_version: old.contract_version.clone(),
        new_version: new.contract_version.clone(),
        changes,
    }
}

fn sync_state_ddl(out: &mut String) {
    let _ = writeln!(out, "CREATE TABLE IF NOT EXISTS facts.sync_state (");
    let _ = writeln!(out, "    connector text NOT NULL,");
    let _ = writeln!(out, "    target_key text NOT NULL DEFAULT 'global:global',");
    let _ = writeln!(out, "    cursor text,");
    let _ = writeln!(out, "    last_success_run_id bigint NOT NULL,");
    let _ = writeln!(out, "    last_success_at timestamptz NOT NULL,");
    let _ = writeln!(out, "    snapshot_complete boolean NOT NULL,");
    let _ = writeln!(out, "    PRIMARY KEY (connector, target_key)");
    let _ = writeln!(out, ");");
}

fn entity_view_signature(entity: &Entity) -> Value {
    let fields: Map<String, Value> = entity
        .fields
        .iter()
        .map(|(name, field)| (name.clone(), field_signature(field)))
        .collect();
    json!({"fields": fields})
}

pub fn render_migration(old: &Manifest, new: &Manifest) -> Result<String, BuildError> {
    if old.name != new.name {
        return Err(BuildError::new(
            "connector_renamed",
            "migration cannot rename a connector; use a new connector schema",
            "name",
        ));
    }
    let report = diff_manifests(old, new);
    if report.breaking && !report.major_bumped {
        return Err(BuildError::new(
            "incompatible_change_requires_major_bump",
            "manifest contains breaking changes without a contract_version major bump",
            "contract_version",
        ));
    }
    let old_major = old.major_version().to_string();
    let new_major = new.major_version().to_string();
    let mut out = String::new();
    let _ = writeln!(
        out,
        "-- @generated migration by pemo-connector-build. Do not edit."
    );
    let _ = writeln!(out, "BEGIN;");
    let _ = writeln!(out, "CREATE SCHEMA IF NOT EXISTS facts;");
    sync_state_ddl(&mut out);
    let old_entities: BTreeMap<String, &Entity> = old
        .entities
        .iter()
        .map(|entity| (entity.name.clone(), entity))
        .collect();
    let mut new_entities: Vec<&Entity> = new.entities.iter().collect();
    new_entities.sort_by(|a, b| a.name.cmp(&b.name));
    for entity in new_entities {
        let new_view = ddl::render_view(&new.name, entity, &new_major);
        match old_entities.get(&entity.name) {
            None => {
                out.push_str(&ddl::render_entity_table_and_indexes(&new.name, entity));
                out.push_str(&new_view);
            }
            Some(old_entity) => {
                let changed = entity_view_signature(old_entity) != entity_view_signature(entity);
                if report.major_bumped {
                    if old_major == new_major {
                        return Err(BuildError::new(
                            "incompatible_change_requires_major_bump",
                            "major bump did not change the view version",
                            "contract_version",
                        ));
                    }
                    out.push_str(&new_view);
                } else if changed {
                    let view = format!("facts.{}_{}_v{}", new.name, entity.name, new_major);
                    let _ = writeln!(out, "DROP VIEW IF EXISTS {view};");
                    out.push_str(&new_view);
                }
            }
        }
    }
    for name in old_entities.keys() {
        if !new.entities.iter().any(|entity| &entity.name == name) {
            let _ = writeln!(
                out,
                "-- entity {name} removed; base table and historical views retained"
            );
        }
    }
    let _ = writeln!(out, "COMMIT;");
    Ok(out)
}
