use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct CompletionKey {
    pub id: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Completion {
    pub choices: serde_json::Value,
    pub id: String,
    #[serde(default)]
    pub model: Option<String>,
    pub usage: serde_json::Value,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct ChatCompletionsInput {
    #[serde(default)]
    pub chat_template_kwargs: Option<serde_json::Value>,
    pub messages: Vec<serde_json::Value>,
    pub model: String,
    #[serde(default)]
    pub response_format: Option<serde_json::Value>,
    #[serde(default)]
    pub stream: Option<bool>,
    #[serde(default)]
    pub tools: Option<Vec<serde_json::Value>>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct EmbeddingsInput {
    pub input: serde_json::Value,
    pub model: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct EmbeddingsOutput {
    pub data: serde_json::Value,
    pub usage: serde_json::Value,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct ModelsOutput {
    pub data: serde_json::Value,
    pub object: String,
}
