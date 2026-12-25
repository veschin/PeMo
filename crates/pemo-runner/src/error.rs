use serde_json::{json, Value};

#[derive(Clone, Debug, PartialEq)]
pub struct RunnerError {
    pub code: String,
    pub message: String,
    pub retryable: bool,
    pub retry_after_ms: u64,
    pub status: Option<u16>,
}

impl RunnerError {
    pub fn new(
        code: &str,
        message: impl Into<String>,
        retryable: bool,
        retry_after_ms: u64,
    ) -> Self {
        Self {
            code: code.to_string(),
            message: message.into(),
            retryable,
            retry_after_ms,
            status: None,
        }
    }

    pub fn with_status(mut self, status: u16) -> Self {
        self.status = Some(status);
        self
    }

    pub fn invalid_recipe(message: impl Into<String>) -> Self {
        Self::new("invalid_recipe", message, false, 0)
    }

    pub fn budget_exceeded(message: impl Into<String>) -> Self {
        Self::new("budget_exceeded", message, false, 0)
    }

    pub fn policy_violation(message: impl Into<String>) -> Self {
        Self::new("policy_violation", message, false, 0)
    }

    pub fn verification_failed(message: impl Into<String>) -> Self {
        Self::new("verification_failed", message, false, 0)
    }

    pub fn checks_failed(message: impl Into<String>) -> Self {
        Self::new("checks_failed", message, false, 0)
    }

    pub fn stale_base(message: impl Into<String>) -> Self {
        Self::new("stale_base", message, false, 0)
    }

    pub fn invalid_step_output(message: impl Into<String>) -> Self {
        Self::new("invalid_step_output", message, false, 0)
    }

    pub fn artifact_mismatch(message: impl Into<String>) -> Self {
        Self::new("artifact_mismatch", message, false, 0)
    }

    pub fn artifact_too_large(message: impl Into<String>) -> Self {
        Self::new("artifact_too_large", message, false, 0)
    }

    pub fn workspace_unavailable(message: impl Into<String>) -> Self {
        Self::new("workspace_unavailable", message, false, 0)
    }

    pub fn orchestrator_unavailable(message: impl Into<String>) -> Self {
        Self::new("orchestrator_unavailable", message, true, 1000)
    }

    pub fn pi_protocol_error(message: impl Into<String>) -> Self {
        Self::new("pi_protocol_error", message, false, 0)
    }

    pub fn pi_timeout(message: impl Into<String>) -> Self {
        Self::new("pi_timeout", message, false, 0)
    }

    pub fn pi_crashed(message: impl Into<String>) -> Self {
        Self::new("pi_crashed", message, false, 0)
    }

    pub fn pi_unavailable(message: impl Into<String>) -> Self {
        Self::new("pi_unavailable", message, false, 0)
    }

    pub fn to_fail_body(&self) -> Value {
        json!({
            "code": self.code,
            "message": self.message,
            "retryable": self.retryable,
            "retry_after_ms": self.retry_after_ms,
        })
    }

    pub fn from_envelope(value: &Value, status: u16) -> Option<Self> {
        let error = value.get("error")?;
        let code = error.get("code")?.as_str()?.to_string();
        let message = error
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let retryable = error
            .get("retryable")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let retry_after_ms = error
            .get("retry_after_ms")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        Some(Self::new(&code, message, retryable, retry_after_ms).with_status(status))
    }
}

impl std::fmt::Display for RunnerError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for RunnerError {}
