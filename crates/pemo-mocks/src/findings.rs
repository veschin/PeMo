use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use crate::http::{Request, Response};
use crate::state::MockState;
use crate::util::{error_response, method_not_allowed, not_found, require_auth};

#[derive(Clone)]
pub struct Finding {
    pub id: String,
    pub project_id: String,
    pub severity: String,
    pub package: String,
    pub installed_version: String,
    pub fixed_version: String,
    pub file: String,
}

pub struct FindingsState {
    pub findings: BTreeMap<String, Vec<Finding>>,
}

impl FindingsState {
    pub fn trivy() -> Self {
        let mut findings = BTreeMap::new();
        findings.insert(
            "101".to_string(),
            vec![Finding {
                id: "CVE-2026-0001".into(),
                project_id: "101".into(),
                severity: "HIGH".into(),
                package: "openssl".into(),
                installed_version: "1.0.0".into(),
                fixed_version: "1.0.1".into(),
                file: "src/app.py".into(),
            }],
        );
        findings.insert(
            "102".to_string(),
            vec![Finding {
                id: "CVE-2026-0001".into(),
                project_id: "102".into(),
                severity: "HIGH".into(),
                package: "jackson".into(),
                installed_version: "2.0.0".into(),
                fixed_version: "2.0.1".into(),
                file: "src/main/java/com/demo/Payments.java".into(),
            }],
        );
        Self { findings }
    }

    pub fn svace() -> Self {
        let mut findings = BTreeMap::new();
        findings.insert("101".to_string(), Vec::new());
        findings.insert(
            "102".to_string(),
            vec![Finding {
                id: "SVACE-0001".into(),
                project_id: "102".into(),
                severity: "HIGH".into(),
                package: "com.demo.Payments".into(),
                installed_version: "1.0.0".into(),
                fixed_version: "1.0.1".into(),
                file: "src/main/java/com/demo/Payments.java".into(),
            }],
        );
        Self { findings }
    }
}

fn finding_json(finding: &Finding) -> Value {
    json!({
        "id": finding.id,
        "project_id": finding.project_id,
        "severity": finding.severity,
        "package": finding.package,
        "installed_version": finding.installed_version,
        "fixed_version": finding.fixed_version,
        "file": finding.file
    })
}

pub fn handle_trivy(req: &Request, token: &str, state: &Arc<Mutex<MockState>>) -> Response {
    handle(req, token, state, false)
}

pub fn handle_svace(req: &Request, token: &str, state: &Arc<Mutex<MockState>>) -> Response {
    handle(req, token, state, true)
}

fn handle(req: &Request, token: &str, state: &Arc<Mutex<MockState>>, svace: bool) -> Response {
    let host = if svace { "mock-svace" } else { "mock-trivy" };
    let expected = if svace {
        "/svace/findings"
    } else {
        "/api/v1/findings"
    };
    if req.path != expected {
        return not_found(host);
    }
    if req.method != "GET" {
        return method_not_allowed(host);
    }
    if let Some(r) = require_auth(host, req, token) {
        return r;
    }
    let Some(project) = req.query.get("project").filter(|v| !v.is_empty()) else {
        return error_response(host, 400, "project query parameter is required");
    };
    let guard = state.lock().unwrap_or_else(|e| e.into_inner());
    let table = if svace {
        &guard.svace.findings
    } else {
        &guard.trivy.findings
    };
    let Some(list) = table.get(project) else {
        return not_found(host);
    };
    let findings: Vec<Value> = list.iter().map(finding_json).collect();
    Response::json(200, json!({"findings": findings}))
}
