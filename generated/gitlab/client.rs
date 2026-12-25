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

fn query_value<T: serde::Serialize>(value: &T) -> String {
    let text = serde_json::to_string(value).unwrap_or_default();
    let trimmed = text.trim_matches('"');
    trimmed.replace(' ', "%20").replace('#', "%23")
}

pub struct GitlabClient<T: ConnectorTransport> {
    transport: T,
}

impl<T: ConnectorTransport> GitlabClient<T> {
    pub fn new(transport: T) -> Self {
        Self { transport }
    }

    pub fn create_commit(
        &self,
        input: CreateCommitInput,
        idempotency_key: IdempotencyKey,
    ) -> Result<Commit, ClientError> {
        let mut path = String::from("/api/v4/projects/{project_id}/repository/commits");
        path = path.replace("{project_id}", &input.project_id.to_string());
        let response = self.transport.call(
            "POST",
            &path,
            Some(
                serde_json::to_value(&input)
                    .map_err(|e| ClientError::new("invalid_input", e.to_string()))?,
            ),
            Some(idempotency_key.as_str()),
        )?;
        let data = response.get("data").cloned().unwrap_or(response);
        serde_json::from_value::<Commit>(data)
            .map_err(|e| ClientError::new("upstream_response_invalid", e.to_string()))
    }

    pub fn create_merge_request(
        &self,
        input: CreateMergeRequestInput,
        idempotency_key: IdempotencyKey,
    ) -> Result<MergeRequest, ClientError> {
        let mut path = String::from("/api/v4/projects/{project_id}/merge_requests");
        path = path.replace("{project_id}", &input.project_id.to_string());
        let response = self.transport.call(
            "POST",
            &path,
            Some(
                serde_json::to_value(&input)
                    .map_err(|e| ClientError::new("invalid_input", e.to_string()))?,
            ),
            Some(idempotency_key.as_str()),
        )?;
        let data = response.get("data").cloned().unwrap_or(response);
        serde_json::from_value::<MergeRequest>(data)
            .map_err(|e| ClientError::new("upstream_response_invalid", e.to_string()))
    }

    pub fn get_branch(&self, input: GetBranchInput) -> Result<Branch, ClientError> {
        let mut path = String::from("/api/v4/projects/{project_id}/repository/branches/{branch}");
        path = path.replace("{branch}", input.branch.as_str());
        path = path.replace("{project_id}", &input.project_id.to_string());
        let response = self.transport.call("GET", &path, None, None)?;
        let data = response.get("data").cloned().unwrap_or(response);
        serde_json::from_value::<Branch>(data)
            .map_err(|e| ClientError::new("upstream_response_invalid", e.to_string()))
    }

    pub fn get_delta(&self, input: GetDeltaInput) -> Result<GetDeltaOutput, ClientError> {
        let mut path = String::from("/api/v4/projects/{project_id}/repository/delta");
        path = path.replace("{project_id}", &input.project_id.to_string());
        let mut query: Vec<String> = Vec::new();
        if let Some(value) = &input.exclude {
            query.push(format!("exclude={}", query_value(value)));
        }
        if let Some(value) = &input.existing {
            query.push(format!("existing={}", query_value(value)));
        }
        if let Some(value) = &input.paths {
            query.push(format!("paths={}", query_value(value)));
        }
        if let Some(value) = &input.r#ref {
            query.push(format!("ref={}", query_value(value)));
        }
        if !query.is_empty() {
            path.push('?');
            path.push_str(&query.join("&"));
        }
        let response = self.transport.call("GET", &path, None, None)?;
        let data = response.get("data").cloned().unwrap_or(response);
        serde_json::from_value::<GetDeltaOutput>(data)
            .map_err(|e| ClientError::new("upstream_response_invalid", e.to_string()))
    }

    pub fn get_file(&self, input: GetFileInput) -> Result<RepositoryFile, ClientError> {
        let mut path = String::from("/api/v4/projects/{project_id}/repository/files/{file_path}");
        path = path.replace("{file_path}", input.file_path.as_str());
        path = path.replace("{project_id}", &input.project_id.to_string());
        let mut query: Vec<String> = Vec::new();
        if let Some(value) = &input.r#ref {
            query.push(format!("ref={}", query_value(value)));
        }
        if !query.is_empty() {
            path.push('?');
            path.push_str(&query.join("&"));
        }
        let response = self.transport.call("GET", &path, None, None)?;
        let data = response.get("data").cloned().unwrap_or(response);
        serde_json::from_value::<RepositoryFile>(data)
            .map_err(|e| ClientError::new("upstream_response_invalid", e.to_string()))
    }

    pub fn get_project(&self, input: GetProjectInput) -> Result<Project, ClientError> {
        let mut path = String::from("/api/v4/projects/{project_id}");
        path = path.replace("{project_id}", &input.project_id.to_string());
        let response = self.transport.call("GET", &path, None, None)?;
        let data = response.get("data").cloned().unwrap_or(response);
        serde_json::from_value::<Project>(data)
            .map_err(|e| ClientError::new("upstream_response_invalid", e.to_string()))
    }

    pub fn get_snapshot(&self, input: GetSnapshotInput) -> Result<GetSnapshotOutput, ClientError> {
        let mut path = String::from("/api/v4/projects/{project_id}/repository/snapshot");
        path = path.replace("{project_id}", &input.project_id.to_string());
        let mut query: Vec<String> = Vec::new();
        if let Some(value) = &input.r#ref {
            query.push(format!("ref={}", query_value(value)));
        }
        if !query.is_empty() {
            path.push('?');
            path.push_str(&query.join("&"));
        }
        let response = self.transport.call("GET", &path, None, None)?;
        let data = response.get("data").cloned().unwrap_or(response);
        serde_json::from_value::<GetSnapshotOutput>(data)
            .map_err(|e| ClientError::new("upstream_response_invalid", e.to_string()))
    }

    pub fn get_source_version(
        &self,
        input: GetSourceVersionInput,
    ) -> Result<GetSourceVersionOutput, ClientError> {
        let mut path = String::from("/api/v4/projects/{project_id}/repository/source_version");
        path = path.replace("{project_id}", &input.project_id.to_string());
        let mut query: Vec<String> = Vec::new();
        if let Some(value) = &input.exclude {
            query.push(format!("exclude={}", query_value(value)));
        }
        if let Some(value) = &input.paths {
            query.push(format!("paths={}", query_value(value)));
        }
        if let Some(value) = &input.r#ref {
            query.push(format!("ref={}", query_value(value)));
        }
        if !query.is_empty() {
            path.push('?');
            path.push_str(&query.join("&"));
        }
        let response = self.transport.call("GET", &path, None, None)?;
        let data = response.get("data").cloned().unwrap_or(response);
        serde_json::from_value::<GetSourceVersionOutput>(data)
            .map_err(|e| ClientError::new("upstream_response_invalid", e.to_string()))
    }

    pub fn list_merge_requests(
        &self,
        input: ListMergeRequestsInput,
    ) -> Result<Vec<MergeRequest>, ClientError> {
        let mut path = String::from("/api/v4/projects/{project_id}/merge_requests");
        path = path.replace("{project_id}", &input.project_id.to_string());
        let mut query: Vec<String> = Vec::new();
        if let Some(value) = &input.state {
            query.push(format!("state={}", query_value(value)));
        }
        if !query.is_empty() {
            path.push('?');
            path.push_str(&query.join("&"));
        }
        let response = self.transport.call("GET", &path, None, None)?;
        let data = response.get("data").cloned().unwrap_or(response);
        let items = data.get("items").cloned().unwrap_or(data);
        serde_json::from_value::<Vec<MergeRequest>>(items)
            .map_err(|e| ClientError::new("upstream_response_invalid", e.to_string()))
    }

    pub fn list_projects(&self) -> Result<Vec<Project>, ClientError> {
        let path = String::from("/api/v4/projects");
        let response = self.transport.call("GET", &path, None, None)?;
        let data = response.get("data").cloned().unwrap_or(response);
        let items = data.get("items").cloned().unwrap_or(data);
        serde_json::from_value::<Vec<Project>>(items)
            .map_err(|e| ClientError::new("upstream_response_invalid", e.to_string()))
    }

    pub fn merge_merge_request(
        &self,
        input: MergeMergeRequestInput,
        idempotency_key: IdempotencyKey,
    ) -> Result<MergeMergeRequestOutput, ClientError> {
        let mut path = String::from("/api/v4/projects/{project_id}/merge_requests/{iid}/merge");
        path = path.replace("{iid}", &input.iid.to_string());
        path = path.replace("{project_id}", &input.project_id.to_string());
        let response = self.transport.call(
            "PUT",
            &path,
            Some(
                serde_json::to_value(&input)
                    .map_err(|e| ClientError::new("invalid_input", e.to_string()))?,
            ),
            Some(idempotency_key.as_str()),
        )?;
        let data = response.get("data").cloned().unwrap_or(response);
        serde_json::from_value::<MergeMergeRequestOutput>(data)
            .map_err(|e| ClientError::new("upstream_response_invalid", e.to_string()))
    }

    pub fn version(&self) -> Result<VersionOutput, ClientError> {
        let path = String::from("/api/v4/version");
        let response = self.transport.call("GET", &path, None, None)?;
        let data = response.get("data").cloned().unwrap_or(response);
        serde_json::from_value::<VersionOutput>(data)
            .map_err(|e| ClientError::new("upstream_response_invalid", e.to_string()))
    }
}
