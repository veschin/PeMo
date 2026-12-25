use chrono::{DateTime, Utc};
use pemo_core::{verify_jwt, ApiError, Claims};
use serde_json::{json, Value};
use uuid::Uuid;

use crate::http::{Request, Response};
use crate::service::Orchestrator;

fn require_trigger(req: &Request, orchestrator: &Orchestrator) -> Result<(), ApiError> {
    match req.bearer() {
        Some(token) if token == orchestrator.config.trigger_token => Ok(()),
        Some(_) => Err(ApiError::unauthorized("invalid trigger token")),
        None => Err(ApiError::unauthorized("missing Authorization header")),
    }
}

fn verify_runner(
    req: &Request,
    orchestrator: &Orchestrator,
    now: DateTime<Utc>,
) -> Result<Claims, ApiError> {
    let token = req
        .bearer()
        .ok_or_else(|| ApiError::unauthorized("missing Authorization header"))?;
    verify_jwt(
        &orchestrator.config.secret,
        token,
        now.timestamp().max(0) as u64,
    )
    .map_err(|err| match err {
        pemo_core::JwtError::Expired => {
            ApiError::new(401, "token_expired", "token expired", false, 0)
        }
        _ => ApiError::unauthorized("invalid token"),
    })
}

fn parse_job_path(path: &str) -> Option<(String, Option<String>)> {
    let rest = path.strip_prefix("/v1/jobs/")?;
    if rest.is_empty() {
        return None;
    }
    match rest.split_once('/') {
        Some((id, action)) => Some((id.to_string(), Some(action.to_string()))),
        None => Some((rest.to_string(), None)),
    }
}

fn parse_optional_object(req: &Request) -> Result<Value, ApiError> {
    let value = req.json()?;
    if !value.is_object() {
        return Err(ApiError::invalid("body must be an object"));
    }
    Ok(value)
}

pub fn handle_request(req: &Request, orchestrator: &std::sync::Arc<Orchestrator>) -> Response {
    let now = Utc::now();
    if req.path == "/metrics" || req.path == "/v1/dashboard" {
        if req.method != "GET" {
            return Response::from_error(&ApiError::new(
                405,
                "method_not_allowed",
                "method not allowed",
                false,
                0,
            ));
        }
        if let Err(error) = require_trigger(req, orchestrator) {
            return Response::from_error(&error);
        }
        if req.path == "/metrics" {
            return match orchestrator.metrics_text(now) {
                Ok(text) => Response::text(200, "text/plain; version=0.0.4", text),
                Err(error) => Response::from_error(&error),
            };
        }
        return match orchestrator.dashboard(now) {
            Ok(value) => Response::json(200, value),
            Err(error) => Response::from_error(&error),
        };
    }
    let result: Result<(u16, Value), ApiError> = (|| {
        if req.path == "/healthz" {
            if req.method != "GET" {
                return Err(ApiError::new(
                    405,
                    "method_not_allowed",
                    "method not allowed",
                    false,
                    0,
                ));
            }
            orchestrator.health()?;
            return Ok((200, json!({"ok": true, "db": "ok"})));
        }
        if req.path == "/v1/jobs" {
            if req.method != "POST" {
                return Err(ApiError::new(
                    405,
                    "method_not_allowed",
                    "method not allowed",
                    false,
                    0,
                ));
            }
            require_trigger(req, orchestrator)?;
            let body = parse_optional_object(req)?;
            return orchestrator.create_job(&body, now);
        }
        if req.path == "/v1/admin/reconcile" {
            if req.method != "POST" {
                return Err(ApiError::new(
                    405,
                    "method_not_allowed",
                    "method not allowed",
                    false,
                    0,
                ));
            }
            require_trigger(req, orchestrator)?;
            let body = parse_optional_object(req)?;
            let obj = body.as_object().unwrap_or_else(|| unreachable!());
            for key in obj.keys() {
                if key != "now" {
                    return Err(ApiError::invalid(&format!("unknown field {key}")));
                }
            }
            if let Some(now_value) = obj.get("now") {
                if !now_value.is_string() {
                    return Err(ApiError::invalid("now must be an RFC3339 string"));
                }
            }
            let at = match body.get("now").and_then(Value::as_str) {
                Some(text) => DateTime::parse_from_rfc3339(text)
                    .map_err(|_| ApiError::invalid("now must be RFC3339"))?
                    .with_timezone(&Utc),
                None => now,
            };
            let stats = orchestrator.reconcile_due_now(at)?;
            return Ok((200, stats.to_json()));
        }
        let Some((id_text, action)) = parse_job_path(&req.path) else {
            return Err(ApiError::not_found("route not found"));
        };
        let id = Uuid::parse_str(&id_text).map_err(|_| ApiError::invalid("invalid job id"))?;
        match (req.method.as_str(), action.as_deref()) {
            ("GET", None) => {
                let claims = verify_runner(req, orchestrator, now)?;
                let context = orchestrator.job_context(id, &claims, now)?;
                Ok((200, context))
            }
            ("POST", Some("heartbeat")) => {
                let claims = verify_runner(req, orchestrator, now)?;
                let body = parse_optional_object(req)?;
                if let Some(obj) = body.as_object() {
                    if !obj.is_empty() {
                        return Err(ApiError::invalid("heartbeat body must be empty"));
                    }
                }
                let body = orchestrator.heartbeat(id, &claims, now)?;
                Ok((200, body))
            }
            ("POST", Some("steps")) => {
                let claims = verify_runner(req, orchestrator, now)?;
                let body = parse_optional_object(req)?;
                orchestrator.save_step(id, &claims, &body, now)
            }
            ("POST", Some("complete")) => {
                let claims = verify_runner(req, orchestrator, now)?;
                let body = parse_optional_object(req)?;
                let response = orchestrator.complete(id, &claims, &body, now)?;
                Ok((200, response))
            }
            ("POST", Some("fail")) => {
                let claims = verify_runner(req, orchestrator, now)?;
                let body = parse_optional_object(req)?;
                let response = orchestrator.fail(id, &claims, &body, now)?;
                Ok((200, response))
            }
            ("POST", Some("cancel")) => {
                require_trigger(req, orchestrator)?;
                let body = parse_optional_object(req)?;
                let response = orchestrator.cancel(id, &body, now)?;
                Ok((200, response))
            }
            ("POST", Some("artifacts")) => {
                let claims = verify_runner(req, orchestrator, now)?;
                let body = parse_optional_object(req)?;
                orchestrator.save_artifact(id, &claims, &body, now)
            }
            ("GET", Some(action)) if action.starts_with("artifacts/") => {
                let claims = verify_runner(req, orchestrator, now)?;
                let artifact_text = action.trim_start_matches("artifacts/");
                let artifact_id = Uuid::parse_str(artifact_text)
                    .map_err(|_| ApiError::invalid("invalid artifact id"))?;
                let artifact = orchestrator.read_artifact(id, artifact_id, &claims, now)?;
                Ok((200, artifact))
            }
            ("GET", Some("trace")) => {
                if let Some(token) = req.bearer() {
                    if token == orchestrator.config.trigger_token {
                        // control-plane read
                    } else {
                        let claims = verify_runner(req, orchestrator, now)?;
                        if claims.job_id != id.to_string() {
                            return Err(ApiError::forbidden("token belongs to another job"));
                        }
                    }
                } else {
                    return Err(ApiError::unauthorized("missing Authorization header"));
                }
                let trace = orchestrator.trace(id)?;
                Ok((200, trace))
            }
            (_, Some(action)) if action == "artifacts" || action.starts_with("artifacts/") => Err(
                ApiError::new(405, "method_not_allowed", "method not allowed", false, 0),
            ),
            (_, None)
            | (_, Some("heartbeat"))
            | (_, Some("steps"))
            | (_, Some("complete"))
            | (_, Some("fail"))
            | (_, Some("cancel"))
            | (_, Some("trace")) => Err(ApiError::new(
                405,
                "method_not_allowed",
                "method not allowed",
                false,
                0,
            )),
            _ => Err(ApiError::not_found("route not found")),
        }
    })();
    match result {
        Ok((status, value)) => Response::json(status, value),
        Err(error) => Response::from_error(&error),
    }
}
