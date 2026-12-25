use crate::types::*;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClientError {
    pub code: String,
    pub message: String,
    pub retryable: bool,
    pub retry_after_ms: u64,
}
impl ClientError {
    pub fn new(code: &str, message: impl Into<String>) -> Self {
        Self {
            code: code.to_string(),
            message: message.into(),
            retryable: false,
            retry_after_ms: 0,
        }
    }
}
impl std::fmt::Display for ClientError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}
impl std::error::Error for ClientError {}

pub trait ConnectorTransport {
    fn call(
        &self,
        method: &str,
        path: &str,
        body: Option<serde_json::Value>,
        idempotency_key: Option<&str>,
    ) -> Result<serde_json::Value, ClientError>;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IdempotencyKey(String);
impl IdempotencyKey {
    pub fn new(value: impl Into<String>) -> Result<Self, ClientError> {
        let value = value.into();
        if value.is_empty() || value.len() > 200 || !value.is_ascii() {
            return Err(ClientError::new(
                "idempotency_key_invalid",
                "idempotency key must be 1..=200 ASCII characters",
            ));
        }
        Ok(Self(value))
    }
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

pub struct LlmClient<T: ConnectorTransport> {
    transport: T,
}

impl<T: ConnectorTransport> LlmClient<T> {
    pub fn new(transport: T) -> Self {
        Self { transport }
    }

    pub fn chat_completions(&self, input: ChatCompletionsInput) -> Result<Completion, ClientError> {
        let path = String::from("/v1/chat/completions");
        let response = self.transport.call(
            "POST",
            &path,
            Some(
                serde_json::to_value(&input)
                    .map_err(|e| ClientError::new("invalid_input", e.to_string()))?,
            ),
            None,
        )?;
        let data = response.get("data").cloned().unwrap_or(response);
        serde_json::from_value::<Completion>(data)
            .map_err(|e| ClientError::new("upstream_response_invalid", e.to_string()))
    }

    pub fn embeddings(&self, input: EmbeddingsInput) -> Result<EmbeddingsOutput, ClientError> {
        let path = String::from("/v1/embeddings");
        let response = self.transport.call(
            "POST",
            &path,
            Some(
                serde_json::to_value(&input)
                    .map_err(|e| ClientError::new("invalid_input", e.to_string()))?,
            ),
            None,
        )?;
        let data = response.get("data").cloned().unwrap_or(response);
        serde_json::from_value::<EmbeddingsOutput>(data)
            .map_err(|e| ClientError::new("upstream_response_invalid", e.to_string()))
    }

    pub fn models(&self) -> Result<ModelsOutput, ClientError> {
        let path = String::from("/v1/models");
        let response = self.transport.call("GET", &path, None, None)?;
        let data = response.get("data").cloned().unwrap_or(response);
        serde_json::from_value::<ModelsOutput>(data)
            .map_err(|e| ClientError::new("upstream_response_invalid", e.to_string()))
    }
}
