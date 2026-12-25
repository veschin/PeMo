use pemo_core::{canonical_hash, sha256_hex};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::env;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::process;
use std::thread;
use std::time::Duration;

struct Client {
    host: String,
    port: u16,
}

impl Client {
    fn from_url(url: &str) -> Self {
        let rest = url.strip_prefix("http://").unwrap_or(url);
        let (hostport, _) = rest.split_once('/').unwrap_or((rest, ""));
        let (host, port) = hostport
            .split_once(':')
            .map(|(h, p)| (h.to_string(), p.parse::<u16>().unwrap_or(9000)))
            .unwrap_or((hostport.to_string(), 9000));
        Self { host, port }
    }

    fn request(
        &self,
        method: &str,
        path: &str,
        token: &str,
        body: Option<Value>,
    ) -> Result<(u16, Value), String> {
        let mut stream = TcpStream::connect((self.host.as_str(), self.port))
            .map_err(|e| format!("connect failed: {e}"))?;
        let payload = body.map(|b| b.to_string()).unwrap_or_default();
        let mut req = format!(
            "{method} {path} HTTP/1.1\r\nHost: {}:{}\r\nAuthorization: Bearer {token}\r\nConnection: close\r\nAccept: application/json\r\n",
            self.host, self.port
        );
        if !payload.is_empty() {
            req.push_str("Content-Type: application/json\r\n");
            req.push_str(&format!("Content-Length: {}\r\n", payload.len()));
        }
        req.push_str("\r\n");
        req.push_str(&payload);
        stream
            .write_all(req.as_bytes())
            .map_err(|e| e.to_string())?;
        let mut raw = String::new();
        stream.read_to_string(&mut raw).map_err(|e| e.to_string())?;
        let (head, resp_body) = raw.split_once("\r\n\r\n").unwrap_or((&raw, ""));
        let status = head
            .lines()
            .next()
            .and_then(|line| line.split_whitespace().nth(1))
            .and_then(|s| s.parse::<u16>().ok())
            .unwrap_or(0);
        let value = if resp_body.trim().is_empty() {
            json!({})
        } else {
            serde_json::from_str(resp_body).unwrap_or_else(|_| json!({"raw": resp_body}))
        };
        Ok((status, value))
    }
}

fn env_u64(name: &str, default: u64) -> u64 {
    env::var(name)
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(default)
}

fn step_names(total: u64) -> Vec<(u64, String)> {
    (1..=total)
        .map(|seq| (seq, format!("step-{seq}")))
        .collect()
}

fn main() {
    let job_id = env::var("PEMO_JOB_ID").unwrap_or_else(|_| {
        eprintln!("PEMO_JOB_ID is required");
        process::exit(2);
    });
    let token = env::var("PEMO_JOB_TOKEN").unwrap_or_default();
    let base = env::var("PEMO_ORCHESTRATOR_URL").unwrap_or_else(|_| "http://127.0.0.1:9000".into());
    let client = Client::from_url(&base);
    let job_path = format!("/v1/jobs/{job_id}");

    let (status, context) = match client.request("GET", &job_path, &token, None) {
        Ok(v) => v,
        Err(err) => {
            eprintln!("stub: context request failed: {err}");
            process::exit(1);
        }
    };
    if status != 200 {
        eprintln!("stub: context returned {status}: {context}");
        process::exit(1);
    }
    let job = context.get("job").cloned().unwrap_or_else(|| json!({}));
    let status_text = job.get("status").and_then(Value::as_str).unwrap_or("");
    if matches!(status_text, "succeeded" | "failed" | "cancelled") {
        return;
    }
    let input_version = job
        .get("input_version")
        .and_then(Value::as_str)
        .unwrap_or("");
    let attempt = job.get("attempt").and_then(Value::as_u64).unwrap_or(0);

    let heartbeat_path = format!("/v1/jobs/{job_id}/heartbeat");
    match client.request("POST", &heartbeat_path, &token, Some(json!({}))) {
        Ok((200, _)) => {}
        Ok((code, body)) => {
            eprintln!("stub: heartbeat returned {code}: {body}");
            process::exit(1);
        }
        Err(err) => {
            eprintln!("stub: heartbeat failed: {err}");
            process::exit(1);
        }
    }

    let sleep_ms = env_u64("PEMO_STUB_SLEEP_MS", 0);
    if sleep_ms > 0 {
        thread::sleep(Duration::from_millis(sleep_ms));
    }

    let existing: HashMap<String, String> = context
        .get("steps")
        .and_then(Value::as_array)
        .map(|steps| {
            steps
                .iter()
                .filter_map(|s| {
                    Some((
                        s.get("name")?.as_str()?.to_string(),
                        s.get("input_hash")?.as_str()?.to_string(),
                    ))
                })
                .collect()
        })
        .unwrap_or_default();

    if let Ok(mode) = env::var("PEMO_STUB_FAIL") {
        let retryable = mode != "nonretryable";
        let fail_path = format!("/v1/jobs/{job_id}/fail");
        let body = json!({
            "code": "stub_failure",
            "message": format!("stub failure mode {mode}"),
            "retryable": retryable,
            "retry_after_ms": 0
        });
        let _ = client.request("POST", &fail_path, &token, Some(body));
        return;
    }

    let total = env_u64("PEMO_STUB_TOTAL_STEPS", 2);
    let crash_before = env::var("PEMO_STUB_CRASH_BEFORE_SAVE").ok().as_deref() == Some("1");
    let crash_after = env::var("PEMO_STUB_CRASH_AFTER_SAVE").ok().as_deref() == Some("1");
    let crash_before_attempt = env_u64("PEMO_STUB_CRASH_BEFORE_SAVE_ATTEMPT", 0);
    let crash_after_attempt = env_u64("PEMO_STUB_CRASH_AFTER_SAVE_ATTEMPT", 0);
    let usage_tokens = env_u64("PEMO_STUB_USAGE_TOKENS", 10);
    let usage_cost: f64 = env::var("PEMO_STUB_USAGE_COST")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(0.0);

    for (seq, name) in step_names(total) {
        let input_hash = canonical_hash(&json!({
            "step": name, "seq": seq, "input_version": input_version
        }));
        if let Some(existing_hash) = existing.get(&name) {
            if existing_hash != &input_hash {
                let fail_path = format!("/v1/jobs/{job_id}/fail");
                let body = json!({
                    "code": "input_hash_mismatch",
                    "message": format!("saved step {name} input hash differs"),
                    "retryable": false, "retry_after_ms": 0
                });
                let _ = client.request("POST", &fail_path, &token, Some(body));
                process::exit(1);
            }
            eprintln!("stub: step {name} already saved; skipping");
            continue;
        }
        if crash_before || (crash_before_attempt > 0 && attempt == crash_before_attempt) {
            eprintln!("stub: crashing before save");
            process::exit(1);
        }
        let (hstatus, hbody) =
            match client.request("POST", &heartbeat_path, &token, Some(json!({}))) {
                Ok(v) => v,
                Err(err) => {
                    eprintln!("stub: heartbeat failed: {err}");
                    process::exit(1);
                }
            };
        if hstatus != 200 {
            eprintln!("stub: heartbeat returned {hstatus}: {hbody}");
            process::exit(1);
        }
        let output = json!({
            "step": name,
            "job_id": job_id,
            "output_hash": sha256_hex(format!("{job_id}:{name}").as_bytes())
        });
        let body = json!({
            "name": name, "seq": seq, "input_hash": input_hash,
            "output": output,
            "usage": {"turns": 1, "tokens": usage_tokens, "cost_usd": usage_cost}
        });
        let step_path = format!("/v1/jobs/{job_id}/steps");
        let (sstatus, sbody) = match client.request("POST", &step_path, &token, Some(body)) {
            Ok(v) => v,
            Err(err) => {
                eprintln!("stub: step save failed: {err}");
                process::exit(1);
            }
        };
        if sstatus != 200 && sstatus != 201 {
            eprintln!("stub: step save returned {sstatus}: {sbody}");
            process::exit(1);
        }
        if crash_after || (crash_after_attempt > 0 && attempt == crash_after_attempt) {
            eprintln!("stub: crashing after save");
            process::exit(1);
        }
    }

    let complete_path = format!("/v1/jobs/{job_id}/complete");
    match client.request(
        "POST",
        &complete_path,
        &token,
        Some(json!({"result": {"stub": true}})),
    ) {
        Ok((200, _)) => {}
        Ok((code, body)) => {
            eprintln!("stub: complete returned {code}: {body}");
            process::exit(1);
        }
        Err(err) => {
            eprintln!("stub: complete failed: {err}");
            process::exit(1);
        }
    }
}
