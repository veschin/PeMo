use base64::Engine as _;
use pemo_connector_sdk::{
    start_connector, ConnectorConfig, ConnectorHandle, ConnectorHooks, ConnectorSpec, FactRecord,
    SdkError, SyncClient, SyncContext, SyncSource,
};
use serde_json::{json, Value};
use std::sync::Arc;

use crate::types::{Branch, MergeRequest, Project};

pub const MANIFEST_YAML: &str = include_str!("../../pemo-connector-build/manifests/gitlab.yaml");
pub const DDL_SQL: &str = include_str!("../../../generated/gitlab/ddl.sql");

pub struct GitlabHooks;

impl ConnectorHooks for GitlabHooks {
    fn transform_wire(&self, entity: Option<&str>, field: &str, value: Value) -> Value {
        if entity == Some("repository_file") && field == "content" {
            if let Some(text) = value.as_str() {
                if let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(text) {
                    if let Ok(decoded) = String::from_utf8(bytes) {
                        return Value::String(decoded);
                    }
                }
            }
        }
        value
    }
}

/// GitLab reference connector sync uses only the connector SDK runtime and
/// the generated contract types from `generated/gitlab`.
pub struct GitlabSync;

fn project_id_of(target: &Value) -> Result<i64, SdkError> {
    target
        .get("key")
        .and_then(Value::as_str)
        .and_then(|s| s.parse::<i64>().ok())
        .ok_or_else(|| SdkError::sync_failed("repository target key must be a numeric project id"))
}

fn decode_typed<T: serde::de::DeserializeOwned + serde::Serialize>(
    data: &Value,
    what: &str,
) -> Result<Value, SdkError> {
    let typed: T = serde_json::from_value(data.clone())
        .map_err(|e| SdkError::upstream_response_invalid(format!("{what}: {e}")))?;
    serde_json::to_value(typed).map_err(|e| SdkError::sync_failed(e.to_string()))
}

impl SyncSource for GitlabSync {
    fn fetch(&self, client: &SyncClient, ctx: &mut SyncContext) -> Result<(), SdkError> {
        let target = ctx.target().clone();
        let project_id = project_id_of(&target)?;
        let reference = ctx
            .input("ref")
            .and_then(Value::as_str)
            .unwrap_or("main")
            .to_string();

        let project = client
            .read("get_project", json!({"project_id": project_id}), &target)?
            .data;
        let project_payload = decode_typed::<Project>(&project, "project")?;
        ctx.upsert(
            "project",
            FactRecord {
                entity: "project".into(),
                stable_key: Default::default(),
                record_version: None,
                payload: project_payload,
                content_hash: None,
            },
        )?;

        let branch = client
            .read(
                "get_branch",
                json!({"project_id": project_id, "branch": reference}),
                &target,
            )?
            .data;
        let branch_payload = decode_typed::<Branch>(&branch, "branch")?;
        ctx.upsert(
            "branch",
            FactRecord {
                entity: "branch".into(),
                stable_key: Default::default(),
                record_version: None,
                payload: branch_payload,
                content_hash: None,
            },
        )?;

        let merge_requests = client
            .read(
                "list_merge_requests",
                json!({"project_id": project_id}),
                &target,
            )?
            .data;
        if let Some(items) = merge_requests.as_array() {
            for item in items {
                let payload = decode_typed::<MergeRequest>(item, "merge_request")?;
                ctx.upsert(
                    "merge_request",
                    FactRecord {
                        entity: "merge_request".into(),
                        stable_key: Default::default(),
                        record_version: None,
                        payload,
                        content_hash: None,
                    },
                )?;
            }
        }
        ctx.log(json!({"event":"gitlab_sync_fetched","project_id":project_id,"ref":reference}));
        Ok(())
    }
}

pub fn connector_spec(base_url: Option<String>) -> ConnectorSpec {
    ConnectorSpec {
        manifest_yaml: MANIFEST_YAML.to_string(),
        ddl_sql: DDL_SQL.to_string(),
        hooks: Arc::new(GitlabHooks),
        sync_source: Arc::new(GitlabSync),
        base_url,
    }
}

pub fn start(config: ConnectorConfig) -> Result<ConnectorHandle, SdkError> {
    start_connector(connector_spec(config.base_url.clone()), config)
}

pub fn run_from_env() -> Result<ConnectorHandle, SdkError> {
    start(ConnectorConfig::from_env())
}
