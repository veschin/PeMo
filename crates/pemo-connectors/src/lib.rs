use pemo_connector_sdk::{
    ConnectorHooks, ConnectorSpec, SdkError, SyncClient, SyncContext, SyncSource,
};
use std::sync::Arc;

pub const LLM_MANIFEST: &str = include_str!("../manifests/llm.yaml");
pub const LLM_DDL: &str = include_str!("../../../generated/llm/ddl.sql");

/// The LLM connector has no scheduled fact sync; its operations proxy llm.
pub struct NoSync;

impl SyncSource for NoSync {
    fn fetch(&self, _client: &SyncClient, _ctx: &mut SyncContext) -> Result<(), SdkError> {
        Ok(())
    }
}

pub struct LlmHooks;

impl ConnectorHooks for LlmHooks {}

pub fn llm_spec(base_url: Option<String>) -> ConnectorSpec {
    ConnectorSpec {
        manifest_yaml: LLM_MANIFEST.to_string(),
        ddl_sql: LLM_DDL.to_string(),
        hooks: Arc::new(LlmHooks),
        sync_source: Arc::new(NoSync),
        base_url,
    }
}
