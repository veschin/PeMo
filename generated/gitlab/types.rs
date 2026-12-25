use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub enum MergeRequestState {
    #[serde(rename = "opened")]
    Opened,
    #[serde(rename = "merged")]
    Merged,
    #[serde(rename = "closed")]
    Closed,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct BranchKey {
    pub project_id: i64,
    pub name: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct CommitKey {
    pub project_id: i64,
    pub id: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct MergeRequestKey {
    pub project_id: i64,
    pub iid: i64,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct ProjectKey {
    pub id: i64,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct RepositoryFileKey {
    pub project_id: i64,
    pub file_path: String,
    pub r#ref: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Branch {
    pub name: String,
    pub project_id: i64,
    pub sha: String,
    pub short_id: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Commit {
    pub actions: serde_json::Value,
    pub branch: String,
    pub id: String,
    pub project_id: i64,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct MergeRequest {
    #[serde(default)]
    pub description: Option<String>,
    pub id: i64,
    pub iid: i64,
    #[serde(default)]
    pub merged_at: Option<String>,
    pub project_id: i64,
    pub sha: String,
    pub source_branch: String,
    pub state: MergeRequestState,
    pub target_branch: String,
    #[serde(default)]
    pub title: Option<String>,
    pub web_url: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Project {
    pub archived: bool,
    pub default_branch: String,
    pub id: i64,
    pub name: String,
    pub path_with_namespace: String,
    pub web_url: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct RepositoryFile {
    pub content: String,
    pub file_path: String,
    pub last_commit_id: String,
    pub project_id: i64,
    pub r#ref: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct CreateCommitInput {
    pub actions: Vec<serde_json::Value>,
    pub branch: String,
    pub commit_message: String,
    pub project_id: i64,
    #[serde(default)]
    pub start_branch: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct CreateMergeRequestInput {
    #[serde(default)]
    pub description: Option<String>,
    pub project_id: i64,
    pub source_branch: String,
    pub target_branch: String,
    pub title: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct GetBranchInput {
    pub branch: String,
    pub project_id: i64,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct GetDeltaInput {
    #[serde(default)]
    pub exclude: Option<String>,
    #[serde(default)]
    pub existing: Option<String>,
    #[serde(default)]
    pub paths: Option<String>,
    pub project_id: i64,
    #[serde(default)]
    pub r#ref: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct GetDeltaOutput {
    pub base_sha: String,
    pub files: serde_json::Value,
    pub r#ref: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct GetFileInput {
    pub file_path: String,
    pub project_id: i64,
    #[serde(default)]
    pub r#ref: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct GetProjectInput {
    pub project_id: i64,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct GetSnapshotInput {
    pub project_id: i64,
    #[serde(default)]
    pub r#ref: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct GetSnapshotOutput {
    pub base_sha: String,
    pub files: serde_json::Value,
    pub r#ref: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct GetSourceVersionInput {
    #[serde(default)]
    pub exclude: Option<String>,
    #[serde(default)]
    pub paths: Option<String>,
    pub project_id: i64,
    #[serde(default)]
    pub r#ref: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct GetSourceVersionOutput {
    pub base_sha: String,
    pub r#ref: String,
    pub source_version: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct ListMergeRequestsInput {
    pub project_id: i64,
    #[serde(default)]
    pub state: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct MergeMergeRequestInput {
    pub iid: i64,
    pub project_id: i64,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct MergeMergeRequestOutput {
    pub iid: i64,
    pub merged_at: String,
    pub state: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct VersionOutput {
    pub enterprise: bool,
    pub revision: String,
    pub version: String,
}
