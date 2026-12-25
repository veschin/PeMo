use chrono::{DateTime, Datelike, Local, Timelike, Utc};
use pemo_connector_sdk::http;
use pemo_core::{mint_jwt, Claims};
use pemo_runner::recipe::parse_recipe;
use serde_json::{json, Value};
use std::env;
use std::thread;
use std::time::Duration;

struct RecipeMeta {
    yaml: String,
    recipe: String,
    target: Value,
    budget: Value,
    image: String,
    skip_reason: Option<String>,
}

struct RepoSpec {
    project: String,
    service: String,
    language: String,
}

fn language_yaml(language: &str) -> Option<&'static str> {
    match language {
        "python" => Some(include_str!("../../../recipes/llm-docs-python.yaml")),
        "java" => Some(include_str!("../../../recipes/llm-docs-java.yaml")),
        "js-ts" => Some(include_str!("../../../recipes/llm-docs-js-ts.yaml")),
        "rust" => Some(include_str!("../../../recipes/llm-docs-rust.yaml")),
        "go" => Some(include_str!("../../../recipes/llm-docs-go.yaml")),
        "ruby" => Some(include_str!("../../../recipes/llm-docs-ruby.yaml")),
        _ => None,
    }
}

fn language_image(language: &str) -> Option<&'static str> {
    match language {
        "python" => Some("pemo/runner-llm-docs-python:dev"),
        "java" => Some("pemo/runner-llm-docs-java:dev"),
        "js-ts" => Some("pemo/runner-llm-docs-js-ts:dev"),
        "rust" => Some("pemo/runner-llm-docs-rust:dev"),
        "go" => Some("pemo/runner-llm-docs-go:dev"),
        "ruby" => Some("pemo/runner-llm-docs-ruby:dev"),
        _ => None,
    }
}

fn language_from_recipe(name: &str) -> Option<&str> {
    match name {
        "llm-docs-python" => Some("python"),
        "llm-docs-java" => Some("java"),
        "llm-docs-js-ts" => Some("js-ts"),
        "llm-docs-rust" => Some("rust"),
        "llm-docs-go" => Some("go"),
        "llm-docs-ruby" => Some("ruby"),
        _ => None,
    }
}

fn language_defaults(language: &str) -> (&'static str, &'static str) {
    match language {
        "python" => ("101", "orders-service"),
        "java" => ("102", "payments-api"),
        "js-ts" => ("103", "web-console"),
        "rust" => ("104", "ledger-core"),
        "go" => ("105", "inventory-api"),
        "ruby" => ("106", "billing-gem"),
        _ => ("101", "orders-service"),
    }
}

fn build_language_meta(
    language: &str,
    project_override: Option<String>,
    service_override: Option<String>,
) -> Result<RecipeMeta, String> {
    let Some(yaml) = language_yaml(language) else {
        return Err(format!("unknown language: {language}"));
    };
    let Some(image) = language_image(language) else {
        return Err(format!("unknown language image: {language}"));
    };
    let (default_project, default_service) = language_defaults(language);
    let project = project_override
        .or_else(|| {
            env::var("PEMO_TARGET_PROJECT")
                .ok()
                .filter(|v| !v.is_empty())
        })
        .unwrap_or_else(|| default_project.to_string());
    let service = service_override
        .or_else(|| {
            env::var("PEMO_TARGET_SERVICE")
                .ok()
                .filter(|v| !v.is_empty())
        })
        .unwrap_or_else(|| default_service.to_string());
    Ok(RecipeMeta {
        yaml: yaml.to_string(),
        recipe: format!("llm-docs-{language}"),
        target: json!({
            "type": "repository",
            "key": project,
            "service": service,
            "language": language
        }),
        budget: json!({"max_turns":4,"max_tokens":40000,"max_cost_usd":1.0,"deadline_sec":600}),
        image: image.to_string(),
        skip_reason: None,
    })
}

fn recipe_meta(name: &str) -> Result<RecipeMeta, String> {
    if let Some(language) = language_from_recipe(name) {
        return build_language_meta(language, None, None);
    }
    match name {
        "llm-docs" => Ok(RecipeMeta {
            yaml: include_str!("../../../recipes/llm-docs.yaml").to_string(),
            recipe: "llm-docs".into(),
            target: json!({"type":"repository","key":"101","service":"orders-service"}),
            budget: json!({"max_turns":4,"max_tokens":40000,"max_cost_usd":1.0,"deadline_sec":600}),
            image: "pemo/runner-llm-docs:dev".into(),
            skip_reason: None,
        }),
        "unit-tests" => {
            let service =
                env::var("PEMO_TARGET_SERVICE").unwrap_or_else(|_| "orders-service".into());
            let mappings = env::var("PEMO_SERVICE_MAPPINGS")
                .unwrap_or_else(|_| "orders-service=101,payments-api=102".into());
            let mapped = mappings
                .split(',')
                .filter_map(|entry| entry.split_once('='))
                .find(|(name, _)| name.trim() == service)
                .map(|(_, key)| key.trim().to_string())
                .filter(|key| !key.is_empty());
            let skip_reason = if mapped.is_none() {
                Some("service_mapping_missing".to_string())
            } else {
                None
            };
            Ok(RecipeMeta {
                yaml: include_str!("../../../recipes/unit-tests.yaml").to_string(),
                recipe: "unit-tests".into(),
                target: json!({
                    "type": "repository",
                    "key": mapped.unwrap_or_default(),
                    "service": service,
                }),
                budget: json!({"max_turns":4,"max_tokens":40000,"max_cost_usd":1.0,"deadline_sec":600}),
                image: "pemo/runner-unit-tests:dev".into(),
                skip_reason,
            })
        }
        other => Err(format!("no trigger metadata for recipe {other}")),
    }
}

fn cron_field_matches(field: &str, value: u32) -> bool {
    if field == "*" {
        return true;
    }
    for part in field.split(',') {
        if let Some((a, b)) = part.split_once('-') {
            if let (Ok(a), Ok(b)) = (a.parse::<u32>(), b.parse::<u32>()) {
                if value >= a && value <= b {
                    return true;
                }
            }
        } else if let Ok(n) = part.parse::<u32>() {
            if n == value {
                return true;
            }
        } else if let Some(step) = part.strip_prefix("*/") {
            if let Ok(step) = step.parse::<u32>() {
                if step > 0 && value.is_multiple_of(step) {
                    return true;
                }
            }
        }
    }
    false
}

fn cron_matches(expr: &str, now: DateTime<Local>) -> bool {
    let parts: Vec<&str> = expr.split_whitespace().collect();
    if parts.len() != 5 {
        return false;
    }
    let weekday = now.weekday().num_days_from_sunday();
    cron_field_matches(parts[0], now.minute())
        && cron_field_matches(parts[1], now.hour())
        && cron_field_matches(parts[2], now.day())
        && cron_field_matches(parts[3], now.month())
        && cron_field_matches(parts[4], weekday)
}

fn secret() -> String {
    env::var("PEMO_INTERNAL_SECRET").unwrap_or_else(|_| "pemo-dev-secret".into())
}

fn trigger_token() -> String {
    env::var("PEMO_TRIGGER_TOKEN").unwrap_or_else(|_| "pemo-trigger-token".into())
}

fn orchestrator_url() -> String {
    env::var("PEMO_ORCHESTRATOR_URL")
        .unwrap_or_else(|_| "http://orchestrator:9000".into())
        .trim_end_matches('/')
        .to_string()
}

fn gitlab_url() -> String {
    env::var("PEMO_CONNECTOR_GITLAB_URL")
        .unwrap_or_else(|_| "http://connector-gitlab:8080".into())
        .trim_end_matches('/')
        .to_string()
}

fn post_json(
    url: &str,
    token: Option<&str>,
    body: &Value,
    timeout_ms: u64,
) -> Result<(u16, Value), String> {
    let mut headers: Vec<(String, String)> = Vec::new();
    if let Some(token) = token {
        headers.push(("Authorization".into(), format!("Bearer {token}")));
    }
    let bytes = serde_json::to_vec(body).map_err(|e| e.to_string())?;
    let response = http::request(
        "POST",
        url,
        &headers,
        Some(&bytes),
        Duration::from_millis(timeout_ms),
    )
    .map_err(|e| format!("request to {url} failed: {e:?}"))?;
    let value: Value = serde_json::from_slice(&response.body).unwrap_or_else(|_| json!({}));
    Ok((response.status, value))
}

fn fetch_input_version(meta: &RecipeMeta) -> Result<String, (Option<u16>, String)> {
    let recipe = parse_recipe(&meta.yaml).map_err(|e| (None, format!("recipe invalid: {e}")))?;
    let now = Utc::now().timestamp().max(0) as u64;
    let claims = Claims {
        iss: "pemo-orchestrator".into(),
        sub: "pemo-trigger".into(),
        job_id: "00000000-0000-4000-8000-000000000001".into(),
        recipe: meta.recipe.clone(),
        target: meta.target.clone(),
        exp: now + 600,
    };
    let token =
        mint_jwt(&secret(), &claims).map_err(|_| (None, "cannot mint trigger JWT".to_string()))?;
    let project_id = meta
        .target
        .get("key")
        .and_then(Value::as_str)
        .and_then(|k| k.parse::<i64>().ok());
    let Some(project_id) = project_id else {
        return Err((None, "project key must be numeric".to_string()));
    };
    let body = json!({
        "target": meta.target,
        "input": {
            "project_id": project_id,
            "ref": "main",
            "paths": recipe.input_version.paths.join(","),
            "exclude": recipe.input_version.output_paths.join(","),
        }
    });
    let (status, value) = post_json(
        &format!("{}/v1/operations/get_source_version", gitlab_url()),
        Some(&token),
        &body,
        10_000,
    )
    .map_err(|message| (None, message))?;
    if status != 200 {
        return Err((
            Some(status),
            format!("get_source_version failed: {status} {value}"),
        ));
    }
    let version = value
        .pointer("/data/source_version")
        .and_then(Value::as_str)
        .filter(|v| !v.is_empty())
        .ok_or_else(|| (None, "get_source_version has no source_version".to_string()))?;
    Ok(version.to_string())
}

fn run_meta(meta: &RecipeMeta, include_repo: bool) -> Result<Value, String> {
    if let Some(reason) = &meta.skip_reason {
        let mut summary = json!({
            "recipe": meta.recipe,
            "skipped": true,
            "reason": reason,
            "service": meta.target.get("service").cloned().unwrap_or(Value::Null),
            "input_version": Value::Null,
            "job_id": Value::Null,
            "deduped": false,
            "status": "skipped",
        });
        if include_repo {
            summary["project"] = meta.target.get("key").cloned().unwrap_or(Value::Null);
            summary["language"] = meta.target.get("language").cloned().unwrap_or(Value::Null);
        }
        return Ok(summary);
    }
    let input_version = match fetch_input_version(meta) {
        Ok(value) => value,
        Err((Some(status), _message))
            if meta.recipe == "unit-tests" && matches!(status, 403 | 404 | 422) =>
        {
            return Ok(json!({
                "recipe": meta.recipe,
                "skipped": true,
                "reason": "service_mapping_stale",
                "service": meta.target.get("service").cloned().unwrap_or(Value::Null),
                "status": status,
                "input_version": Value::Null,
                "job_id": Value::Null,
                "deduped": false,
            }));
        }
        Err((_, message)) => return Err(message),
    };
    let observed_at = Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    let body = json!({
        "recipe": meta.recipe,
        "target": meta.target,
        "input_version": input_version,
        "observed_at": observed_at,
        "source": "schedule",
        "image": meta.image,
        "budget": meta.budget,
    });
    let (status, value) = post_json(
        &format!("{}/v1/jobs", orchestrator_url()),
        Some(&trigger_token()),
        &body,
        10_000,
    )?;
    if status != 200 && status != 201 {
        return Err(format!("orchestrator rejected trigger: {status} {value}"));
    }
    let mut summary = json!({
        "recipe": meta.recipe,
        "input_version": input_version,
        "job_id": value.get("job_id").cloned().unwrap_or(Value::Null),
        "deduped": value.get("deduped").cloned().unwrap_or(Value::Bool(false)),
        "status": value.get("status").cloned().unwrap_or(Value::Null),
    });
    if include_repo {
        summary["project"] = meta.target.get("key").cloned().unwrap_or(Value::Null);
        summary["service"] = meta.target.get("service").cloned().unwrap_or(Value::Null);
        summary["language"] = meta.target.get("language").cloned().unwrap_or(Value::Null);
        summary["target"] = meta.target.clone();
    }
    Ok(summary)
}

fn parse_repo_entries(raw: &str) -> Result<(Vec<RepoSpec>, Vec<Value>), String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("PEMO_REPOS is empty".to_string());
    }
    if trimmed.starts_with('[') {
        let value: Value =
            serde_json::from_str(trimmed).map_err(|e| format!("PEMO_REPOS invalid JSON: {e}"))?;
        let items = value
            .as_array()
            .ok_or_else(|| "PEMO_REPOS must be a JSON array".to_string())?;
        if items.is_empty() {
            return Err("PEMO_REPOS batch is empty".to_string());
        }
        let mut repos = Vec::new();
        let mut errors = Vec::new();
        for (index, item) in items.iter().enumerate() {
            let project = item
                .get("project_id")
                .or_else(|| item.get("project"))
                .or_else(|| item.get("key"))
                .map(|v| match v {
                    Value::String(s) => s.clone(),
                    Value::Number(n) => n.to_string(),
                    _ => String::new(),
                })
                .unwrap_or_default();
            let service = item
                .get("service")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let language = item
                .get("language")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            if project.is_empty() || service.is_empty() || language.is_empty() {
                errors.push(json!({
                    "index": index,
                    "project": project,
                    "service": service,
                    "language": language,
                    "error": "missing_repo_field"
                }));
                continue;
            }
            repos.push(RepoSpec {
                project,
                service,
                language,
            });
        }
        return Ok((repos, errors));
    }
    let mut repos = Vec::new();
    let mut errors = Vec::new();
    for (index, item) in trimmed.split(',').enumerate() {
        let parts: Vec<&str> = item.split(':').map(str::trim).collect();
        if parts.len() != 3 || parts.iter().any(|part| part.is_empty()) {
            errors.push(json!({
                "index": index,
                "entry": item.trim(),
                "error": "invalid_repo_entry"
            }));
            continue;
        }
        repos.push(RepoSpec {
            project: parts[0].to_string(),
            service: parts[1].to_string(),
            language: parts[2].to_string(),
        });
    }
    if repos.is_empty() && errors.is_empty() {
        return Err("PEMO_REPOS batch is empty".to_string());
    }
    Ok((repos, errors))
}

fn run_batch(raw: &str) -> Result<Value, String> {
    let (repos, mut errors) = parse_repo_entries(raw)?;
    let base = env::var("PEMO_RECIPE").unwrap_or_else(|_| "llm-docs".into());
    let mut jobs = Vec::new();
    for (index, repo) in repos.into_iter().enumerate() {
        if language_yaml(&repo.language).is_none() {
            errors.push(json!({
                "index": index,
                "project": repo.project,
                "service": repo.service,
                "language": repo.language,
                "error": "unknown_language"
            }));
            continue;
        }
        let meta = match build_language_meta(
            &repo.language,
            Some(repo.project.clone()),
            Some(repo.service.clone()),
        ) {
            Ok(meta) => meta,
            Err(error) => {
                errors.push(json!({
                    "index": index,
                    "project": repo.project,
                    "service": repo.service,
                    "language": repo.language,
                    "error": error
                }));
                continue;
            }
        };
        match run_meta(&meta, true) {
            Ok(summary) => jobs.push(summary),
            Err(error) => errors.push(json!({
                "index": index,
                "project": repo.project,
                "service": repo.service,
                "language": repo.language,
                "error": error
            })),
        }
    }
    Ok(json!({
        "recipe": base,
        "jobs": jobs,
        "errors": errors,
        "count": jobs.len(),
        "error_count": errors.len()
    }))
}

fn run_once() -> Result<Value, String> {
    if let Ok(raw) = env::var("PEMO_REPOS") {
        return run_batch(&raw);
    }
    let name = env::var("PEMO_RECIPE").unwrap_or_else(|_| "llm-docs".into());
    let meta = recipe_meta(&name)?;
    run_meta(&meta, false)
}

fn main() {
    let schedule = env::var("PEMO_SCHEDULE").unwrap_or_else(|_| "0 2 * * *".into());
    let once = env::args().any(|arg| arg == "--once")
        || env::var("PEMO_TRIGGER_ONCE")
            .map(|v| v == "1" || v == "true")
            .unwrap_or(false);
    if once {
        match run_once() {
            Ok(summary) => println!("{}", summary),
            Err(err) => {
                eprintln!("pemo-trigger failed: {err}");
                std::process::exit(1);
            }
        }
        return;
    }
    let tick_ms = env::var("PEMO_SCHEDULE_TICK_MS")
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
        .unwrap_or(20_000);
    let mut last_fired = String::new();
    let mut failures = 0u32;
    loop {
        let now = Local::now();
        let minute_key = now.format("%Y-%m-%dT%H:%M").to_string();
        if cron_matches(&schedule, now) && minute_key != last_fired {
            last_fired = minute_key;
            match run_once() {
                Ok(summary) => {
                    failures = 0;
                    eprintln!("pemo-trigger scheduled run: {summary}");
                }
                Err(err) => {
                    failures += 1;
                    eprintln!("pemo-trigger scheduled run failed (attempt {failures}): {err}");
                }
            }
        }
        thread::sleep(Duration::from_millis(tick_ms));
    }
}
