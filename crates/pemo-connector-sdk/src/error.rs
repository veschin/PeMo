use serde_json::{json, Value};

#[derive(Clone, Debug)]
pub struct SdkError {
    pub status: u16,
    pub code: String,
    pub message: String,
    pub retryable: bool,
    pub retry_after_ms: u64,
    pub details: Vec<Value>,
}

impl SdkError {
    pub fn new(
        status: u16,
        code: &str,
        message: impl Into<String>,
        retryable: bool,
        retry_after_ms: u64,
    ) -> Self {
        Self {
            status,
            code: code.to_string(),
            message: message.into(),
            retryable,
            retry_after_ms,
            details: Vec::new(),
        }
    }

    pub fn detail(mut self, path: &str, detail_code: &str, message: &str) -> Self {
        self.details
            .push(json!({"path": path, "code": detail_code, "message": message}));
        self
    }

    pub fn invalid_input(message: impl Into<String>) -> Self {
        Self::new(400, "invalid_input", message, false, 0)
    }

    pub fn invalid_field(path: &str, message: &str) -> Self {
        Self::new(400, "invalid_input", message, false, 0).detail(path, "invalid_input", message)
    }

    pub fn idempotency_key_required() -> Self {
        Self::new(
            400,
            "idempotency_key_required",
            "mutation requires a valid X-Idempotency-Key header (1..=200 ASCII chars)",
            false,
            0,
        )
    }

    pub fn unauthorized(message: impl Into<String>) -> Self {
        Self::new(401, "unauthorized", message, false, 0)
    }

    pub fn forbidden(message: impl Into<String>) -> Self {
        Self::new(403, "forbidden", message, false, 0)
    }

    pub fn not_found(message: impl Into<String>) -> Self {
        Self::new(404, "not_found", message, false, 0)
    }

    pub fn unknown_operation(name: &str) -> Self {
        Self::new(
            404,
            "unknown_operation",
            format!("operation {name} is not in the manifest"),
            false,
            0,
        )
    }

    pub fn conflict(message: impl Into<String>) -> Self {
        Self::new(409, "conflict", message, false, 0)
    }

    pub fn sync_in_progress() -> Self {
        Self::new(
            409,
            "sync_in_progress",
            "another sync for this connector is running",
            true,
            500,
        )
    }

    pub fn idempotency_in_progress() -> Self {
        Self::new(
            409,
            "idempotency_in_progress",
            "the same idempotency key is currently executing",
            true,
            250,
        )
    }

    pub fn ambiguous_external_object() -> Self {
        Self::new(
            409,
            "ambiguous_external_object",
            "reconciliation matched more than one external object",
            false,
            0,
        )
    }

    pub fn target_mismatch(message: impl Into<String>) -> Self {
        Self::new(422, "target_mismatch", message, false, 0)
    }

    pub fn manifest_invalid(message: impl Into<String>) -> Self {
        Self::new(422, "manifest_invalid", message, false, 0)
    }

    pub fn upstream_rate_limited(retry_after_ms: u64) -> Self {
        Self::new(
            429,
            "upstream_rate_limited",
            "external system rate limit or connector burst limit",
            true,
            retry_after_ms.max(1),
        )
    }

    pub fn rate_limited(retry_after_ms: u64) -> Self {
        Self::new(
            429,
            "rate_limited",
            "connector queue limit reached for this runner",
            true,
            retry_after_ms.max(1),
        )
    }

    pub fn upstream_unavailable(message: impl Into<String>) -> Self {
        Self::new(503, "upstream_unavailable", message, true, 1000)
    }

    pub fn upstream_timeout(message: impl Into<String>) -> Self {
        Self::new(504, "upstream_timeout", message, true, 1000)
    }

    pub fn upstream_response_invalid(message: impl Into<String>) -> Self {
        Self::new(502, "upstream_response_invalid", message, false, 0)
    }

    pub fn cursor_invalid(message: impl Into<String>) -> Self {
        Self::new(422, "cursor_invalid", message, false, 0)
    }

    pub fn empty_snapshot() -> Self {
        Self::new(
            422,
            "empty_snapshot",
            "full snapshot unexpectedly returned zero facts",
            false,
            0,
        )
    }

    pub fn duplicate_key_conflict(message: impl Into<String>) -> Self {
        Self::new(409, "duplicate_key_conflict", message, false, 0)
    }

    pub fn sync_failed(message: impl Into<String>) -> Self {
        Self::new(422, "sync_failed", message, false, 0)
    }

    pub fn internal(message: impl Into<String>) -> Self {
        Self::new(500, "internal_error", message, true, 1000)
    }

    pub fn with_detail_code(mut self, path: &str, code: &str, message: &str) -> Self {
        self.details
            .push(json!({"path": path, "code": code, "message": message}));
        self
    }

    pub fn to_json(&self) -> Value {
        let mut error = serde_json::Map::new();
        error.insert("code".into(), json!(self.code));
        error.insert("message".into(), json!(self.message));
        error.insert("retryable".into(), json!(self.retryable));
        error.insert("retry_after_ms".into(), json!(self.retry_after_ms));
        if !self.details.is_empty() {
            error.insert("details".into(), json!(self.details));
        }
        json!({"error": error})
    }
}

impl std::fmt::Display for SdkError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for SdkError {}
