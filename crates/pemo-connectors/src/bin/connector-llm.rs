use pemo_connector_sdk::{start_connector, ConnectorConfig};
use pemo_connectors::llm_spec;
use std::thread;
use std::time::Duration;

fn env_flag(name: &str) -> bool {
    matches!(
        std::env::var(name).ok().as_deref(),
        Some("1" | "true" | "yes" | "TRUE" | "YES")
    )
}

fn main() {
    let mut config = ConnectorConfig::from_env();
    if config.base_url.is_none() {
        if let Ok(base_url) = std::env::var("PEMO_LLM_BASE_URL") {
            if !base_url.trim().is_empty() {
                config.base_url = Some(base_url.trim().to_string());
            }
        }
    }
    let provider_key = ["PEMO_UPSTREAM_TOKEN", "ZAI_API_KEY", "PEMO_LLM_API_KEY"]
        .iter()
        .filter_map(|name| std::env::var(name).ok())
        .find(|value| !value.trim().is_empty());
    if let Some(key) = provider_key {
        config.upstream_token = key.trim().to_string();
    } else if env_flag("PEMO_LLM_REQUIRE_KEY") {
        eprintln!("connector-llm failed: provider_auth_missing");
        std::process::exit(2);
    }
    match start_connector(llm_spec(config.base_url.clone()), config) {
        Ok(handle) => {
            eprintln!(
                "connector-llm listening on {} (db {})",
                handle.addr, handle.db_url
            );
            loop {
                thread::sleep(Duration::from_secs(3600));
            }
        }
        Err(err) => {
            eprintln!("connector-llm failed: {}", err.to_json());
            std::process::exit(1);
        }
    }
}
