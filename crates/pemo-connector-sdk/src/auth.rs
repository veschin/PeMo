use pemo_connector_build::{Manifest, Operation};
use pemo_core::verify_jwt;
use serde_json::Value;

use crate::error::SdkError;

#[derive(Clone, Debug)]
pub struct AllowedTarget {
    pub ty: &'static str,
    pub key: &'static str,
    pub any_key: bool,
    pub service: Option<&'static str>,
    pub jira_project: Option<&'static str>,
}

#[derive(Clone, Debug)]
pub struct RecipePolicy {
    pub targets: Vec<AllowedTarget>,
    pub permissions: &'static [&'static str],
}

pub fn policy_for(recipe: &str) -> Option<RecipePolicy> {
    let repository = |key: &'static str, service: &'static str| AllowedTarget {
        ty: "repository",
        key,
        any_key: false,
        service: Some(service),
        jira_project: None,
    };
    match recipe {
        "llm-docs" => Some(RecipePolicy {
            targets: vec![repository("101", "orders-service")],
            permissions: &[
                "system:read",
                "project:read",
                "branch:read",
                "repository:read",
                "branch:write",
                "commit:write",
                "merge_request:read",
                "merge_request:write",
                "merge_request:merge",
                "llm:invoke",
            ],
        }),
        "unit-tests" => Some(RecipePolicy {
            targets: vec![repository("101", "orders-service")],
            permissions: &[
                "system:read",
                "project:read",
                "branch:read",
                "repository:read",
                "branch:write",
                "commit:write",
                "merge_request:read",
                "merge_request:write",
                "merge_request:merge",
                "llm:invoke",
            ],
        }),
        "java-fix" => Some(RecipePolicy {
            targets: vec![repository("102", "payments-api")],
            permissions: &[
                "system:read",
                "project:read",
                "branch:read",
                "repository:read",
                "finding:read",
                "jira:read",
                "jira:write",
                "jira:transition",
                "task:read",
                "task:transition",
                "branch:write",
                "commit:write",
                "merge_request:read",
                "merge_request:write",
                "merge_request:merge",
                "llm:invoke",
            ],
        }),
        "jira-backlog" => Some(RecipePolicy {
            targets: vec![AllowedTarget {
                ty: "repository",
                key: "102",
                any_key: false,
                service: Some("payments-api"),
                jira_project: Some("PAY"),
            }],
            permissions: &[
                "system:read",
                "project:read",
                "repository:read",
                "finding:read",
                "task:read",
                "task:transition",
                "repository:read",
                "branch:read",
                "branch:write",
                "commit:write",
                "merge_request:read",
                "merge_request:write",
                "merge_request:merge",
                "llm:invoke",
            ],
        }),
        "confluence-rag" => Some(RecipePolicy {
            targets: vec![AllowedTarget {
                ty: "space",
                key: "DOCS",
                any_key: false,
                service: None,
                jira_project: None,
            }],
            permissions: &[
                "space:read",
                "page:read",
                "page:write",
                "page:delete",
                "embedding:invoke",
                "rag:read",
                "rag:write",
                "rag:delete",
            ],
        }),
        "admin-sync" => Some(RecipePolicy {
            targets: vec![AllowedTarget {
                ty: "global",
                key: "global",
                any_key: false,
                service: None,
                jira_project: None,
            }],
            permissions: &[
                "system:read",
                "project:read",
                "finding:read",
                "space:read",
                "page:read",
                "repository:read",
                "task:read",
                "branch:read",
                "merge_request:read",
                "rag:read",
            ],
        }),
        _ if recipe == "unit-tests-java" || recipe.starts_with("unit-tests-") => {
            Some(RecipePolicy {
                targets: vec![AllowedTarget {
                    ty: "repository",
                    key: "",
                    any_key: true,
                    service: None,
                    jira_project: None,
                }],
                permissions: &[
                    "system:read",
                    "project:read",
                    "branch:read",
                    "repository:read",
                    "branch:write",
                    "commit:write",
                    "merge_request:read",
                    "merge_request:write",
                    "merge_request:merge",
                    "llm:invoke",
                ],
            })
        }
        _ if recipe.starts_with("llm-docs-") => Some(RecipePolicy {
            targets: vec![AllowedTarget {
                ty: "repository",
                key: "",
                any_key: true,
                service: None,
                jira_project: None,
            }],
            permissions: &[
                "system:read",
                "project:read",
                "branch:read",
                "repository:read",
                "branch:write",
                "commit:write",
                "merge_request:read",
                "merge_request:write",
                "merge_request:merge",
                "llm:invoke",
            ],
        }),
        _ => None,
    }
}

/// Verify a runner JWT. Returns the claims' target object.
pub fn verify_runner_token(
    secret: &str,
    token: &str,
    now_unix: u64,
) -> Result<ClaimsInfo, SdkError> {
    let claims = verify_jwt(secret, token, now_unix)
        .map_err(|_| SdkError::unauthorized("missing or invalid runner JWT"))?;
    Ok(ClaimsInfo {
        sub: claims.sub,
        job_id: claims.job_id,
        recipe: claims.recipe,
        target: normalize_claim_target(claims.target),
    })
}

#[derive(Clone, Debug)]
pub struct ClaimsInfo {
    pub sub: String,
    pub job_id: String,
    pub recipe: String,
    pub target: Value,
}

fn normalize_claim_target(target: Value) -> Value {
    let mut target = target;
    if let Some(obj) = target.as_object() {
        let has_prefix = obj.get("key_prefix").and_then(Value::as_str).is_some();
        if !has_prefix {
            if let Some(project) = obj
                .get("jira_project")
                .and_then(Value::as_str)
                .map(str::to_string)
            {
                if let Some(map) = target.as_object_mut() {
                    map.insert("key_prefix".into(), Value::String(project));
                }
            }
        }
    }
    target
}

fn str_at<'a>(target: &'a Value, key: &str) -> Option<&'a str> {
    target.get(key).and_then(Value::as_str)
}

pub fn target_key_of(target: &Value) -> String {
    let ty = str_at(target, "type").unwrap_or("global");
    let key = str_at(target, "key").unwrap_or("global");
    format!("{ty}:{key}")
}

/// Validate the recipe policy and the target scope for one operation.
pub fn check_policy(
    manifest: &Manifest,
    op: &Operation,
    recipe: &str,
    claim_target: &Value,
) -> Result<(), SdkError> {
    let policy =
        policy_for(recipe).ok_or_else(|| SdkError::forbidden("recipe has no connector policy"))?;
    for permission in &op.permissions {
        if !policy.permissions.contains(&permission.as_str()) {
            return Err(SdkError::forbidden(format!(
                "recipe {recipe} is not allowed to use permission {permission}"
            )));
        }
    }
    let allowed = policy.targets.iter().any(|allowed| {
        if str_at(claim_target, "type") != Some(allowed.ty) {
            return false;
        }
        if !allowed.any_key && str_at(claim_target, "key") != Some(allowed.key) {
            return false;
        }
        if let Some(service) = allowed.service {
            if str_at(claim_target, "service") != Some(service) {
                return false;
            }
        }
        if let Some(project) = allowed.jira_project {
            if str_at(claim_target, "jira_project") != Some(project) {
                return false;
            }
        }
        true
    });
    if !allowed {
        return Err(SdkError::target_mismatch(
            "target is outside the recipe policy mapping",
        ));
    }
    let scope = op.target_scope.as_str();
    let claim_type = str_at(claim_target, "type").unwrap_or("");
    let scope_ok = match scope {
        "global" => true,
        "repository" => claim_type == "repository",
        "space" => claim_type == "space",
        "project" => matches!(claim_type, "project" | "repository"),
        "task" => claim_type == "task" || str_at(claim_target, "key_prefix").is_some(),
        "page" => claim_type == "page" || str_at(claim_target, "page_id").is_some(),
        "service" => claim_type == "service" || str_at(claim_target, "service").is_some(),
        _ => false,
    };
    if !scope_ok {
        return Err(SdkError::target_mismatch(format!(
            "operation target scope {scope} is not compatible with the authenticated target"
        )));
    }
    if scope != "global" && op.target_bindings.is_empty() && !op.input.is_empty() {
        // Operations with an input schema in a scoped operation must bind target keys.
        let has_target_binding = op
            .target_bindings
            .values()
            .any(|path| path.starts_with("target."));
        if !has_target_binding {
            return Err(SdkError::target_mismatch(
                "operation lacks a target binding for a scoped target",
            ));
        }
    }
    let _ = manifest;
    Ok(())
}

/// Check manifest `target_bindings` against the claim target and input.
pub fn check_target_bindings(
    op: &Operation,
    input: &Value,
    claim_target: &Value,
) -> Result<(), SdkError> {
    for (field, path) in &op.target_bindings {
        let Some(binding) = path.strip_prefix("target.") else {
            return Err(SdkError::target_mismatch(format!(
                "invalid binding path {path}"
            )));
        };
        let allowed_paths: &[&str] = match op.target_scope.as_str() {
            "repository" => &["key", "service"],
            "space" => &["key", "space"],
            "project" => &["key", "jira_project"],
            "task" => &["key", "key_prefix", "jira_project"],
            "page" => &["key", "page_id", "space"],
            "service" => &["key", "service"],
            "global" => &[],
            _ => &[],
        };
        if !allowed_paths.contains(&binding) {
            return Err(SdkError::target_mismatch(format!(
                "binding target.{binding} is not applicable to scope {}",
                op.target_scope
            )));
        }
        let Some(claim_value) = claim_target.get(binding).and_then(Value::as_str) else {
            return Err(SdkError::target_mismatch(format!(
                "authenticated target is missing {binding}"
            )));
        };
        let Some(input_value) = input.get(field).filter(|v| !v.is_null()) else {
            return Err(SdkError::target_mismatch(format!(
                "input.{field} is missing for target binding"
            )));
        };
        let input_text = match input_value {
            Value::String(s) => s.clone(),
            Value::Number(n) => n.to_string(),
            Value::Bool(b) => b.to_string(),
            _ => {
                return Err(SdkError::target_mismatch(format!(
                    "input.{field} cannot be bound to target.{binding}"
                )))
            }
        };
        let matches = if binding == "key_prefix" {
            input_text.starts_with(&format!("{claim_value}-"))
        } else {
            input_text == claim_value
        };
        if !matches {
            return Err(SdkError::target_mismatch(format!(
                "input.{field} does not match authenticated target.{binding}"
            )));
        }
    }
    Ok(())
}
