use std::collections::BTreeMap;

use crate::http::Response;

#[derive(Clone)]
pub struct IdemEntry {
    pub input_hash: String,
    pub response: Response,
}

#[derive(Clone, Debug)]
pub struct FailInjection {
    pub host: String,
    pub remaining: u32,
    pub status: Option<u16>,
    pub timeout_ms: Option<u64>,
}

#[derive(Clone, Debug)]
pub struct LatencyInjection {
    pub host: String,
    pub remaining: u32,
    pub delay_ms: u64,
}

#[derive(Clone, Debug)]
pub struct RateLimit {
    pub host: String,
    pub max_requests: u32,
    pub window_ms: u64,
}

#[derive(Clone, Debug)]
pub struct RateWindow {
    pub window_start_ms: u64,
    pub count: u32,
}

#[derive(Clone, Debug, Default)]
pub struct HostCounters {
    pub total: u64,
    pub by_status: BTreeMap<String, u64>,
    pub injected_failures: u64,
    pub rate_limited: u64,
}

impl HostCounters {
    pub fn record(&mut self, status: u16) {
        self.total += 1;
        *self.by_status.entry(status.to_string()).or_insert(0) += 1;
    }

    pub fn to_json(&self) -> serde_json::Value {
        serde_json::json!({
            "total": self.total,
            "by_status": self.by_status,
            "injected_failures": self.injected_failures,
            "rate_limited": self.rate_limited,
        })
    }
}

#[derive(Clone, Debug, Default)]
pub struct AdminState {
    pub fail: Vec<FailInjection>,
    pub latency: Vec<LatencyInjection>,
    pub rate_limits: BTreeMap<String, RateLimit>,
    pub windows: BTreeMap<String, RateWindow>,
    pub counters: BTreeMap<String, HostCounters>,
}

impl AdminState {
    pub fn counter_mut(&mut self, host: &str) -> &mut HostCounters {
        self.counters.entry(host.to_string()).or_default()
    }
}

pub struct MockState {
    pub gitlab: crate::gitlab::GitLabState,
    pub jira: crate::jira::JiraState,
    pub confluence: crate::confluence::ConfluenceState,
    pub llm: crate::llm::LigaState,
    pub trivy: crate::findings::FindingsState,
    pub svace: crate::findings::FindingsState,
    pub rag: crate::rag::RagState,
    pub idempotency: BTreeMap<String, IdemEntry>,
    pub admin: AdminState,
}

impl MockState {
    pub fn new() -> Self {
        Self {
            gitlab: crate::gitlab::GitLabState::new(),
            jira: crate::jira::JiraState::new(),
            confluence: crate::confluence::ConfluenceState::new(),
            llm: crate::llm::LigaState::new(),
            trivy: crate::findings::FindingsState::trivy(),
            svace: crate::findings::FindingsState::svace(),
            rag: crate::rag::RagState::new(),
            idempotency: BTreeMap::new(),
            admin: AdminState::default(),
        }
    }

    pub fn reset(&mut self) {
        *self = Self::new();
    }
}

impl Default for MockState {
    fn default() -> Self {
        Self::new()
    }
}
