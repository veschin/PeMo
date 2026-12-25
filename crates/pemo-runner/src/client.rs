use pemo_connector_sdk::http::{self, ClientError};
use serde_json::{json, Value};
use std::time::Duration;

use crate::error::RunnerError;

#[derive(Clone)]
pub struct OrchestratorClient {
    pub base_url: String,
    pub token: String,
}

fn request_json(
    url: &str,
    method: &str,
    token: Option<&str>,
    body: Option<&Value>,
    timeout: Duration,
    headers: &[(&str, &str)],
) -> Result<(u16, Value), RunnerError> {
    let mut request_headers: Vec<(String, String)> = Vec::new();
    if let Some(token) = token {
        request_headers.push(("Authorization".into(), format!("Bearer {token}")));
    }
    for (k, v) in headers {
        request_headers.push(((*k).into(), (*v).into()));
    }
    let body_bytes = body.map(|b| serde_json::to_vec(b).unwrap_or_default());
    match http::request(
        method,
        url,
        &request_headers,
        body_bytes.as_deref(),
        timeout,
    ) {
        Ok(response) => {
            let value = if response.body.is_empty() {
                json!({})
            } else {
                serde_json::from_slice::<Value>(&response.body).unwrap_or_else(
                    |_| json!({"raw": String::from_utf8_lossy(&response.body).to_string()}),
                )
            };
            Ok((response.status, value))
        }
        Err(ClientError::Timeout) => Err(RunnerError::new(
            "orchestrator_timeout",
            "orchestrator request timed out",
            true,
            1000,
        )),
        Err(err) => Err(RunnerError::orchestrator_unavailable(format!(
            "orchestrator request failed: {err:?}"
        ))),
    }
}

impl OrchestratorClient {
    pub fn new(base_url: &str, token: &str) -> Self {
        Self {
            base_url: base_url.trim_end_matches('/').to_string(),
            token: token.to_string(),
        }
    }

    fn call(
        &self,
        method: &str,
        path: &str,
        body: Option<&Value>,
        timeout: Duration,
    ) -> Result<(u16, Value), RunnerError> {
        let url = format!("{}{}", self.base_url, path);
        let (status, value) = request_json(&url, method, Some(&self.token), body, timeout, &[])?;
        if !(200..300).contains(&status) {
            if let Some(err) = RunnerError::from_envelope(&value, status) {
                return Err(err);
            }
            return Err(RunnerError::orchestrator_unavailable(format!(
                "orchestrator returned HTTP {status}"
            )));
        }
        Ok((status, value))
    }

    pub fn get_job(&self, job_id: &str) -> Result<Value, RunnerError> {
        let (_, value) = self.call(
            "GET",
            &format!("/v1/jobs/{job_id}"),
            None,
            Duration::from_secs(10),
        )?;
        Ok(value)
    }

    pub fn heartbeat(&self, job_id: &str) -> Result<Value, RunnerError> {
        let (_, value) = self.call(
            "POST",
            &format!("/v1/jobs/{job_id}/heartbeat"),
            Some(&json!({})),
            Duration::from_secs(5),
        )?;
        Ok(value)
    }

    pub fn save_step(&self, job_id: &str, body: &Value) -> Result<(u16, Value), RunnerError> {
        self.call(
            "POST",
            &format!("/v1/jobs/{job_id}/steps"),
            Some(body),
            Duration::from_secs(5),
        )
    }

    pub fn complete(&self, job_id: &str, result: &Value) -> Result<Value, RunnerError> {
        let (_, value) = self.call(
            "POST",
            &format!("/v1/jobs/{job_id}/complete"),
            Some(&json!({"result": result})),
            Duration::from_secs(5),
        )?;
        Ok(value)
    }

    pub fn fail(&self, job_id: &str, error: &RunnerError) -> Result<Value, RunnerError> {
        let (_, value) = self.call(
            "POST",
            &format!("/v1/jobs/{job_id}/fail"),
            Some(&error.to_fail_body()),
            Duration::from_secs(5),
        )?;
        Ok(value)
    }

    pub fn save_artifact(&self, job_id: &str, body: &Value) -> Result<Value, RunnerError> {
        let (_, value) = self.call(
            "POST",
            &format!("/v1/jobs/{job_id}/artifacts"),
            Some(body),
            Duration::from_secs(10),
        )?;
        Ok(value)
    }

    pub fn get_artifact(&self, job_id: &str, artifact_id: &str) -> Result<Value, RunnerError> {
        let (_, value) = self.call(
            "GET",
            &format!("/v1/jobs/{job_id}/artifacts/{artifact_id}"),
            None,
            Duration::from_secs(10),
        )?;
        Ok(value)
    }
}

pub struct ConnectorReply {
    pub data: Value,
    pub replayed: bool,
    pub status: u16,
}

#[allow(clippy::too_many_arguments)]
pub fn call_connector(
    url: &str,
    operation: &str,
    target: &Value,
    input: &Value,
    token: &str,
    idem_key: Option<&str>,
    traceparent: &str,
    timeout: Duration,
) -> Result<ConnectorReply, RunnerError> {
    let full_url = format!("{}/v1/operations/{}", url.trim_end_matches('/'), operation);
    let mut headers: Vec<(String, String)> = vec![
        ("Authorization".into(), format!("Bearer {token}")),
        ("traceparent".into(), traceparent.to_string()),
    ];
    if let Some(key) = idem_key {
        headers.push(("X-Idempotency-Key".into(), key.to_string()));
    }
    let body = json!({"target": target, "input": input});
    let body_bytes = serde_json::to_vec(&body).unwrap_or_default();
    let response = match http::request("POST", &full_url, &headers, Some(&body_bytes), timeout) {
        Ok(response) => response,
        Err(ClientError::Timeout) => {
            return Err(RunnerError::new(
                "upstream_timeout",
                format!("connector operation {operation} timed out"),
                true,
                1000,
            ))
        }
        Err(err) => {
            return Err(RunnerError::new(
                "upstream_unavailable",
                format!("connector operation {operation} failed: {err:?}"),
                true,
                1000,
            ))
        }
    };
    let value: Value = serde_json::from_slice(&response.body).unwrap_or_else(|_| {
        json!({"error":{"code":"upstream_response_invalid","message":"connector returned a non-JSON body","retryable":false,"retry_after_ms":0}})
    });
    if !(200..300).contains(&response.status) {
        if let Some(err) = RunnerError::from_envelope(&value, response.status) {
            return Err(err);
        }
        return Err(RunnerError::new(
            "connector_error",
            format!("connector returned HTTP {}", response.status),
            response.status >= 500,
            1000,
        ));
    }
    Ok(ConnectorReply {
        data: value.get("data").cloned().unwrap_or(Value::Null),
        replayed: value
            .get("replayed")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        status: response.status,
    })
}

#[allow(clippy::too_many_arguments)]
pub fn read_facts(
    url: &str,
    entity: &str,
    query: &[(String, String)],
    token: &str,
    traceparent: &str,
    timeout: Duration,
) -> Result<Value, RunnerError> {
    let mut path = format!("/v1/facts/{entity}");
    if !query.is_empty() {
        let pairs: Vec<String> = query
            .iter()
            .map(|(k, v)| format!("{}={}", encode_query(k), encode_query(v)))
            .collect();
        path.push('?');
        path.push_str(&pairs.join("&"));
    }
    let url = format!("{}{}", url.trim_end_matches('/'), path);
    let headers = vec![
        ("Authorization".to_string(), format!("Bearer {token}")),
        ("traceparent".to_string(), traceparent.to_string()),
    ];
    match http::request("GET", &url, &headers, None, timeout) {
        Ok(response) => {
            let value: Value = serde_json::from_slice(&response.body).unwrap_or_else(|_| json!({}));
            if (200..300).contains(&response.status) {
                Ok(value)
            } else if let Some(err) = RunnerError::from_envelope(&value, response.status) {
                Err(err)
            } else {
                Err(RunnerError::new(
                    "facts_unavailable",
                    format!("facts endpoint returned HTTP {}", response.status),
                    response.status >= 500,
                    1000,
                ))
            }
        }
        Err(ClientError::Timeout) => Err(RunnerError::new(
            "upstream_timeout",
            "facts request timed out",
            true,
            1000,
        )),
        Err(err) => Err(RunnerError::new(
            "upstream_unavailable",
            format!("facts request failed: {err:?}"),
            true,
            1000,
        )),
    }
}

fn encode_query(value: &str) -> String {
    let mut out = String::new();
    for byte in value.as_bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(*byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}
