use serde_json::{json, Value};

use std::sync::{Arc, Mutex};

use crate::gitlab::{mr_json, BranchState, MergeRequest, HOST};
use crate::http::{Request, Response};
use crate::state::MockState;
use crate::util::{
    canonical_hash, error_response, idem_key, input_hash, not_found, parse_json_body,
    with_idempotency,
};

pub fn create_commit(req: &Request, state: &Arc<Mutex<MockState>>, project_id: u64) -> Response {
    let body = match parse_json_body(HOST, req) {
        Ok(v) => v,
        Err(r) => return r,
    };
    let key = idem_key(req);
    let hash = input_hash(req, Some(&body));
    with_idempotency(state, HOST, key.as_deref(), hash, |st| {
        let project = match st.gitlab.projects.get_mut(&project_id) {
            Some(p) => p,
            None => return Err(not_found(HOST)),
        };
        let Some(branch) = body
            .get("branch")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
        else {
            return Err(error_response(HOST, 400, "Bad Request"));
        };
        let message = body
            .get("commit_message")
            .and_then(Value::as_str)
            .unwrap_or("");
        if message.is_empty() {
            return Err(error_response(HOST, 400, "Bad Request"));
        }
        let Some(actions) = body
            .get("actions")
            .and_then(Value::as_array)
            .filter(|a| !a.is_empty())
        else {
            return Err(error_response(HOST, 400, "Bad Request"));
        };
        let mut parsed_actions = Vec::new();
        for action in actions {
            let kind = action.get("action").and_then(Value::as_str);
            let path = action
                .get("file_path")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty());
            let content = action.get("content").and_then(Value::as_str);
            let (Some(kind @ ("create" | "update")), Some(path), Some(content)) =
                (kind, path, content)
            else {
                return Err(error_response(HOST, 400, "Bad Request"));
            };
            parsed_actions.push((kind.to_string(), path.to_string(), content.to_string()));
        }
        let default_branch = project.default_branch.clone();
        let (base_sha, mut files) = if let Some(existing) = project.branches.get(branch) {
            (existing.sha.clone(), existing.files.clone())
        } else {
            let start = body
                .get("start_branch")
                .and_then(Value::as_str)
                .unwrap_or(&default_branch);
            match project.branches.get(start) {
                Some(existing) => (existing.sha.clone(), existing.files.clone()),
                None => return Err(error_response(HOST, 400, "Bad Request")),
            }
        };
        for (kind, path, content) in &parsed_actions {
            let exists = files.contains_key(path);
            match kind.as_str() {
                "create" if !exists => {
                    files.insert(path.clone(), content.clone());
                }
                "update" if exists => {
                    files.insert(path.clone(), content.clone());
                }
                _ => return Err(error_response(HOST, 400, "Bad Request")),
            }
        }
        let seq = st.gitlab.next_commit_seq;
        st.gitlab.next_commit_seq += 1;
        let seed = format!(
            "{base_sha}|{branch}|{message}|{seq}|{}",
            canonical_hash(&body)
        );
        let new_sha: String = crate::util::sha_hex(&seed).chars().take(40).collect();
        if branch == default_branch {
            if let Some(previous) = project.branches.get(&default_branch) {
                project.main_history.push(previous.files.clone());
                if project.main_history.len() > 16 {
                    project.main_history.remove(0);
                }
            }
        }
        project.branches.insert(
            branch.to_string(),
            BranchState {
                sha: new_sha.clone(),
                files,
            },
        );
        Ok(Response::json(
            201,
            json!({
                "id": new_sha, "branch": branch, "actions": actions
            }),
        ))
    })
}

pub fn create_mr(req: &Request, state: &Arc<Mutex<MockState>>, project_id: u64) -> Response {
    let body = match parse_json_body(HOST, req) {
        Ok(v) => v,
        Err(r) => return r,
    };
    let key = idem_key(req);
    let hash = input_hash(req, Some(&body));
    with_idempotency(state, HOST, key.as_deref(), hash, |st| {
        let Some(project) = st.gitlab.projects.get(&project_id) else {
            return Err(not_found(HOST));
        };
        let Some(source_branch) = body
            .get("source_branch")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
        else {
            return Err(error_response(HOST, 400, "Bad Request"));
        };
        let target_branch = body
            .get("target_branch")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .unwrap_or(&project.default_branch)
            .to_string();
        let Some(title) = body
            .get("title")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
        else {
            return Err(error_response(HOST, 400, "Bad Request"));
        };
        let description = body
            .get("description")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let repo = project.name.clone();
        let head_sha = project
            .branches
            .get(source_branch)
            .or_else(|| project.branches.get(&project.default_branch))
            .map(|b| b.sha.clone())
            .unwrap_or_default();
        let id = st.gitlab.next_mr_id;
        let iid = project.next_iid;
        st.gitlab.next_mr_id += 1;
        let web_url = format!("http://mock-gitlab:8080/demo/{repo}/-/merge_requests/{iid}");
        let mr = MergeRequest {
            id,
            iid,
            source_branch: source_branch.to_string(),
            target_branch,
            title: title.to_string(),
            description,
            state: "opened".into(),
            sha: head_sha,
            web_url,
            merged_at: None,
        };
        let response_value = mr_json(&mr);
        let project = st.gitlab.projects.get_mut(&project_id).unwrap();
        project.next_iid += 1;
        project.mrs.push(mr);
        Ok(Response::json(201, response_value))
    })
}

pub fn merge_mr(
    req: &Request,
    state: &Arc<Mutex<MockState>>,
    project_id: u64,
    iid: u64,
) -> Response {
    let body = if req.body.is_empty() {
        json!({})
    } else {
        match parse_json_body(HOST, req) {
            Ok(v) => v,
            Err(r) => return r,
        }
    };
    let key = idem_key(req);
    let hash = input_hash(req, Some(&body));
    with_idempotency(state, HOST, key.as_deref(), hash, |st| {
        let Some(project) = st.gitlab.projects.get_mut(&project_id) else {
            return Err(not_found(HOST));
        };
        let Some(index) = project.mrs.iter().position(|m| m.iid == iid) else {
            return Err(not_found(HOST));
        };
        if project.mrs[index].state == "merged" {
            let merged_at = project.mrs[index].merged_at.clone().unwrap_or_default();
            return Ok(Response::json(
                200,
                json!({"state": "merged", "merged_at": merged_at}),
            ));
        }
        let source = project.mrs[index].source_branch.clone();
        let target = project.mrs[index].target_branch.clone();
        if let Some(source_state) = project.branches.get(&source).cloned() {
            if let Some(previous) = project.branches.get(&target) {
                project.main_history.push(previous.files.clone());
                if project.main_history.len() > 16 {
                    project.main_history.remove(0);
                }
            }
            project.branches.insert(
                target,
                BranchState {
                    sha: source_state.sha,
                    files: source_state.files,
                },
            );
        }
        let clock = st.gitlab.merged_clock;
        st.gitlab.merged_clock += 1;
        let merged_at = format!("2026-01-01T00:00:{:02}Z", clock % 60);
        let project = st.gitlab.projects.get_mut(&project_id).unwrap();
        let mr = &mut project.mrs[index];
        mr.state = "merged".into();
        mr.merged_at = Some(merged_at.clone());
        Ok(Response::json(
            200,
            json!({"state": "merged", "merged_at": merged_at}),
        ))
    })
}
