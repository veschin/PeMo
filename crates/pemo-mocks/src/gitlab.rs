use base64::Engine as _;
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use crate::fixtures;
use crate::http::{Request, Response};
use crate::state::MockState;
use crate::util::{decode_segment, method_not_allowed, not_found, require_auth};

pub const HOST: &str = "mock-gitlab";

#[derive(Clone)]
pub struct BranchState {
    pub sha: String,
    pub files: BTreeMap<String, String>,
}

#[derive(Clone)]
pub struct MergeRequest {
    pub id: u64,
    pub iid: u64,
    pub source_branch: String,
    pub target_branch: String,
    pub title: String,
    pub description: String,
    pub state: String,
    pub sha: String,
    pub web_url: String,
    pub merged_at: Option<String>,
}

pub struct Project {
    pub id: u64,
    pub name: String,
    pub path_with_namespace: String,
    pub default_branch: String,
    pub branches: BTreeMap<String, BranchState>,
    pub mrs: Vec<MergeRequest>,
    pub next_iid: u64,
    pub main_history: Vec<BTreeMap<String, String>>,
}

pub struct GitLabState {
    pub projects: BTreeMap<u64, Project>,
    pub next_mr_id: u64,
    pub next_commit_seq: u64,
    pub merged_clock: u64,
}

impl Default for GitLabState {
    fn default() -> Self {
        Self::new()
    }
}

impl GitLabState {
    pub fn new() -> Self {
        let mut llm = BTreeMap::new();
        llm.insert(
            "README.md".to_string(),
            fixtures::LLM_DOCS_README.to_string(),
        );
        llm.insert("src/app.py".to_string(), fixtures::LLM_DOCS_APP.to_string());
        llm.insert(
            "docs/llm/overview.md".to_string(),
            fixtures::LLM_DOCS_OVERVIEW.to_string(),
        );
        llm.insert(
            "scripts/check_docs.py".to_string(),
            fixtures::LLM_DOCS_CHECK.to_string(),
        );
        let mut java = BTreeMap::new();
        java.insert(
            "README.md".to_string(),
            fixtures::JAVA_FIX_README.to_string(),
        );
        java.insert(
            "scripts/check_java.sh".to_string(),
            fixtures::JAVA_FIX_CHECK.to_string(),
        );
        java.insert(
            "src/main/java/com/demo/Payments.java".to_string(),
            fixtures::JAVA_FIX_PAYMENTS.to_string(),
        );

        let mut branches101 = BTreeMap::new();
        branches101.insert(
            "main".to_string(),
            BranchState {
                sha: "1".repeat(40),
                files: llm,
            },
        );
        let mut branches102 = BTreeMap::new();
        branches102.insert(
            "main".to_string(),
            BranchState {
                sha: "2".repeat(40),
                files: java,
            },
        );
        let mut projects = BTreeMap::new();
        projects.insert(
            101,
            Project {
                id: 101,
                name: "orders-service".into(),
                path_with_namespace: "demo/orders-service".into(),
                default_branch: "main".into(),
                branches: branches101,
                mrs: Vec::new(),
                next_iid: 1,
                main_history: Vec::new(),
            },
        );
        projects.insert(
            102,
            Project {
                id: 102,
                name: "payments-api".into(),
                path_with_namespace: "demo/payments-api".into(),
                default_branch: "main".into(),
                branches: branches102,
                mrs: Vec::new(),
                next_iid: 1,
                main_history: Vec::new(),
            },
        );
        let language_projects = [
            (
                103,
                "web-console",
                "3",
                &[
                    ("README.md", fixtures::WEB_CONSOLE_README),
                    ("src/index.ts", fixtures::WEB_CONSOLE_INDEX_TS),
                ],
            ),
            (
                104,
                "ledger-core",
                "4",
                &[
                    ("README.md", fixtures::LEDGER_CORE_README),
                    ("src/lib.rs", fixtures::LEDGER_CORE_LIB_RS),
                ],
            ),
            (
                105,
                "inventory-api",
                "5",
                &[
                    ("README.md", fixtures::INVENTORY_README),
                    ("main.go", fixtures::INVENTORY_MAIN_GO),
                ],
            ),
            (
                106,
                "billing-gem",
                "6",
                &[
                    ("README.md", fixtures::BILLING_README),
                    ("lib/billing.rb", fixtures::BILLING_LIB_RB),
                ],
            ),
        ];
        for (id, name, sha_digit, files) in language_projects {
            let mut files_map = BTreeMap::new();
            for (path, content) in files {
                files_map.insert((*path).to_string(), (*content).to_string());
            }
            let mut branches = BTreeMap::new();
            branches.insert(
                "main".to_string(),
                BranchState {
                    sha: sha_digit.repeat(40),
                    files: files_map,
                },
            );
            projects.insert(
                id,
                Project {
                    id,
                    name: name.into(),
                    path_with_namespace: format!("demo/{name}"),
                    default_branch: "main".into(),
                    branches,
                    mrs: Vec::new(),
                    next_iid: 1,
                    main_history: Vec::new(),
                },
            );
        }
        Self {
            projects,
            next_mr_id: 5001,
            next_commit_seq: 0,
            merged_clock: 0,
        }
    }

    pub fn project(&self, id: u64) -> Option<&Project> {
        self.projects.get(&id)
    }
}

fn project_json(project: &Project) -> Value {
    json!({
        "id": project.id, "name": project.name,
        "path": project.name, "path_with_namespace": project.path_with_namespace,
        "default_branch": project.default_branch,
        "web_url": format!("http://mock-gitlab:8080/{}", project.path_with_namespace),
        "archived": false
    })
}

pub fn mr_json(mr: &MergeRequest) -> Value {
    let mut map = Map::new();
    map.insert("id".into(), json!(mr.id));
    map.insert("iid".into(), json!(mr.iid));
    map.insert("web_url".into(), json!(mr.web_url));
    map.insert("state".into(), json!(mr.state));
    map.insert("source_branch".into(), json!(mr.source_branch));
    map.insert("target_branch".into(), json!(mr.target_branch));
    map.insert("sha".into(), json!(mr.sha));
    if let Some(merged_at) = &mr.merged_at {
        map.insert("merged_at".into(), json!(merged_at));
    }
    Value::Object(map)
}

fn parse_project_path(path: &str) -> Option<(u64, String)> {
    let rest = path.strip_prefix("/api/v4/projects/")?;
    let (id, tail) = match rest.split_once('/') {
        Some((id, tail)) => (id, format!("/{tail}")),
        None => (rest, String::new()),
    };
    Some((id.parse().ok()?, tail))
}

fn wildcard_match(pattern: &str, text: &str) -> bool {
    let p = pattern.as_bytes();
    let t = text.as_bytes();
    let (mut pi, mut ti) = (0usize, 0usize);
    let (mut star, mut mark) = (None, 0usize);
    while ti < t.len() {
        if pi < p.len() && p[pi] == t[ti] {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == b'*' {
            star = Some(pi);
            pi += 1;
            mark = ti;
        } else if let Some(star_pos) = star {
            pi = star_pos + 1;
            mark += 1;
            ti = mark;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == b'*' {
        pi += 1;
    }
    pi == p.len()
}

fn path_matches_any(patterns: &[&str], path: &str) -> bool {
    patterns
        .iter()
        .any(|pattern| !pattern.is_empty() && wildcard_match(pattern, path))
}

fn parse_patterns(value: Option<&String>) -> Vec<&str> {
    value
        .map(|text| {
            text.split(',')
                .map(str::trim)
                .filter(|item| !item.is_empty())
                .collect()
        })
        .unwrap_or_default()
}

fn sha256_hex_bytes(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for byte in digest {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

fn source_version(files: &BTreeMap<String, String>, include: &[&str], exclude: &[&str]) -> String {
    let include = if include.is_empty() {
        vec!["**"]
    } else {
        include.to_vec()
    };
    let mut hasher = Sha256::new();
    for (path, content) in files {
        if !path_matches_any(&include, path) || path_matches_any(exclude, path) {
            continue;
        }
        hasher.update(path.as_bytes());
        hasher.update(b"\0");
        hasher.update(sha256_hex_bytes(content.as_bytes()).as_bytes());
        hasher.update(b"\n");
    }
    let digest = hasher.finalize();
    let mut out = String::with_capacity(64);
    for byte in digest {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

fn snapshot_json(reference: &str, branch: &BranchState) -> Value {
    let files: Vec<Value> = branch
        .files
        .iter()
        .map(|(path, content)| {
            json!({
                "path": path,
                "file_path": path,
                "content": content,
                "last_commit_id": branch.sha,
                "ref": reference
            })
        })
        .collect();
    json!({
        "ref": reference,
        "base_sha": branch.sha,
        "files": files
    })
}

pub fn handle(req: &Request, token: &str, state: &Arc<Mutex<MockState>>) -> Response {
    if req.path == "/api/v4/version" {
        if req.method != "GET" {
            return method_not_allowed(HOST);
        }
        if let Some(r) = require_auth(HOST, req, token) {
            return r;
        }
        return Response::json(200, serde_json::from_str(fixtures::GITLAB_VERSION).unwrap());
    }
    if req.path == "/api/v4/projects" {
        if req.method != "GET" {
            return method_not_allowed(HOST);
        }
        if let Some(r) = require_auth(HOST, req, token) {
            return r;
        }
        let guard = state.lock().unwrap_or_else(|e| e.into_inner());
        let list: Vec<Value> = guard.gitlab.projects.values().map(project_json).collect();
        return Response::json(200, json!(list));
    }
    let Some((project_id, tail)) = parse_project_path(&req.path) else {
        return not_found(HOST);
    };
    if tail.is_empty() {
        if req.method != "GET" {
            return method_not_allowed(HOST);
        }
        if let Some(r) = require_auth(HOST, req, token) {
            return r;
        }
        let guard = state.lock().unwrap_or_else(|e| e.into_inner());
        return match guard.gitlab.project(project_id) {
            Some(p) => Response::json(200, project_json(p)),
            None => not_found(HOST),
        };
    }
    if let Some(branch_path) = tail.strip_prefix("/repository/branches/") {
        if req.method != "GET" {
            return method_not_allowed(HOST);
        }
        if let Some(r) = require_auth(HOST, req, token) {
            return r;
        }
        let branch = decode_segment(branch_path);
        let guard = state.lock().unwrap_or_else(|e| e.into_inner());
        return match guard
            .gitlab
            .project(project_id)
            .and_then(|p| p.branches.get(&branch))
        {
            Some(b) => Response::json(
                200,
                json!({
                    "name": branch,
                    "commit": {"id": b.sha, "short_id": &b.sha[..7.min(b.sha.len())]}
                }),
            ),
            None => not_found(HOST),
        };
    }
    if let Some(file_path) = tail.strip_prefix("/repository/files/") {
        if req.method != "GET" {
            return method_not_allowed(HOST);
        }
        if let Some(r) = require_auth(HOST, req, token) {
            return r;
        }
        let path = decode_segment(file_path);
        let reference = req
            .query
            .get("ref")
            .cloned()
            .unwrap_or_else(|| "main".into());
        let guard = state.lock().unwrap_or_else(|e| e.into_inner());
        let found = guard
            .gitlab
            .project(project_id)
            .and_then(|p| p.branches.get(&reference).map(|b| (b, p)))
            .and_then(|(b, _)| b.files.get(&path).map(|content| (b, content)));
        return match found {
            Some((b, content)) => Response::json(
                200,
                json!({
                    "file_path": path,
                    "content": base64::engine::general_purpose::STANDARD.encode(content.as_bytes()),
                    "encoding": "base64",
                    "last_commit_id": b.sha
                }),
            ),
            None => not_found(HOST),
        };
    }
    if tail == "/repository/delta" {
        if req.method != "GET" {
            return method_not_allowed(HOST);
        }
        if let Some(r) = require_auth(HOST, req, token) {
            return r;
        }
        let reference = req
            .query
            .get("ref")
            .cloned()
            .unwrap_or_else(|| "main".into());
        let include = parse_patterns(req.query.get("paths"));
        let exclude = parse_patterns(req.query.get("exclude"));
        let existing = parse_patterns(req.query.get("existing"));
        let guard = state.lock().unwrap_or_else(|e| e.into_inner());
        let Some(project) = guard.gitlab.project(project_id) else {
            return not_found(HOST);
        };
        let Some(branch) = project.branches.get(&reference) else {
            return not_found(HOST);
        };
        let previous = project.main_history.last();
        let files: Vec<Value> = branch
            .files
            .iter()
            .filter(|(path, content)| {
                let selected =
                    path_matches_any(&include, path) && !path_matches_any(&exclude, path);
                let existing_output = path_matches_any(&existing, path);
                if !selected && !existing_output {
                    return false;
                }
                if existing_output {
                    return true;
                }
                match previous {
                    Some(old) => old
                        .get(*path)
                        .map(|old_content| old_content != *content)
                        .unwrap_or(true),
                    None => true,
                }
            })
            .map(|(path, content)| {
                json!({
                    "path": path,
                    "file_path": path,
                    "content": content,
                    "last_commit_id": branch.sha,
                    "ref": reference
                })
            })
            .collect();
        return Response::json(
            200,
            json!({
                "ref": reference,
                "base_sha": branch.sha,
                "base_version": previous.map(|old| source_version(old, &include, &exclude)),
                "files": files
            }),
        );
    }
    if tail == "/repository/source_version" {
        if req.method != "GET" {
            return method_not_allowed(HOST);
        }
        if let Some(r) = require_auth(HOST, req, token) {
            return r;
        }
        let reference = req
            .query
            .get("ref")
            .cloned()
            .unwrap_or_else(|| "main".into());
        let include = parse_patterns(req.query.get("paths"));
        let exclude = parse_patterns(req.query.get("exclude"));
        let guard = state.lock().unwrap_or_else(|e| e.into_inner());
        let Some(branch) = guard
            .gitlab
            .project(project_id)
            .and_then(|p| p.branches.get(&reference))
        else {
            return not_found(HOST);
        };
        let version = source_version(&branch.files, &include, &exclude);
        return Response::json(
            200,
            json!({
                "ref": reference,
                "base_sha": branch.sha,
                "source_version": version
            }),
        );
    }
    if tail == "/repository/snapshot" {
        if req.method != "GET" {
            return method_not_allowed(HOST);
        }
        if let Some(r) = require_auth(HOST, req, token) {
            return r;
        }
        let reference = req
            .query
            .get("ref")
            .cloned()
            .unwrap_or_else(|| "main".into());
        let guard = state.lock().unwrap_or_else(|e| e.into_inner());
        let Some(branch) = guard
            .gitlab
            .project(project_id)
            .and_then(|p| p.branches.get(&reference))
        else {
            return not_found(HOST);
        };
        return Response::json(200, snapshot_json(&reference, branch));
    }
    if tail == "/repository/commits" {
        if req.method != "POST" {
            return method_not_allowed(HOST);
        }
        if let Some(r) = require_auth(HOST, req, token) {
            return r;
        }
        return crate::gitlab_mut::create_commit(req, state, project_id);
    }
    if tail == "/merge_requests" {
        if req.method == "GET" {
            if let Some(r) = require_auth(HOST, req, token) {
                return r;
            }
            let want_state = req.query.get("state").cloned();
            let guard = state.lock().unwrap_or_else(|e| e.into_inner());
            let Some(p) = guard.gitlab.project(project_id) else {
                return not_found(HOST);
            };
            let list: Vec<Value> = p
                .mrs
                .iter()
                .filter(|m| want_state.as_deref().is_none_or(|s| s == m.state))
                .map(mr_json)
                .collect();
            return Response::json(200, json!(list));
        }
        if req.method == "POST" {
            if let Some(r) = require_auth(HOST, req, token) {
                return r;
            }
            return crate::gitlab_mut::create_mr(req, state, project_id);
        }
        return method_not_allowed(HOST);
    }
    if let Some(mr_path) = tail.strip_prefix("/merge_requests/") {
        let (iid_str, action) = match mr_path.split_once('/') {
            Some((iid, "merge")) => (iid, Some("merge")),
            Some((_, _)) => return not_found(HOST),
            None => (mr_path, None),
        };
        let Ok(iid) = iid_str.parse::<u64>() else {
            return not_found(HOST);
        };
        if action == Some("merge") {
            if req.method != "PUT" {
                return method_not_allowed(HOST);
            }
            if let Some(r) = require_auth(HOST, req, token) {
                return r;
            }
            return crate::gitlab_mut::merge_mr(req, state, project_id, iid);
        }
        if req.method != "GET" {
            return method_not_allowed(HOST);
        }
        if let Some(r) = require_auth(HOST, req, token) {
            return r;
        }
        let guard = state.lock().unwrap_or_else(|e| e.into_inner());
        let found = guard
            .gitlab
            .project(project_id)
            .and_then(|p| p.mrs.iter().find(|m| m.iid == iid));
        return match found {
            Some(m) => Response::json(200, mr_json(m)),
            None => not_found(HOST),
        };
    }
    not_found(HOST)
}
