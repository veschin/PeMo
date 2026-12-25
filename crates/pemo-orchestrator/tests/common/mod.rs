#![allow(dead_code)]

use chrono::{Duration, Utc};
use pemo_core::{mint_jwt, Claims};
use pemo_orchestrator::executor::{Executor, ExecutorError, JobPodSpec};
use pemo_orchestrator::http::HttpServer;
use pemo_orchestrator::service::{Orchestrator, OrchestratorConfig};
use postgres::Client;
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::sync::{Arc, Mutex, MutexGuard};
use uuid::Uuid;

pub const TRIGGER_TOKEN: &str = "pemo-trigger-token";

static TEST_LOCK: Mutex<()> = Mutex::new(());

pub fn serial() -> MutexGuard<'static, ()> {
    TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner())
}
pub const SECRET: &str = "pemo-dev-secret";

#[derive(Default)]
pub struct FakeState {
    pub submissions: Vec<JobPodSpec>,
    pub descheduled: Vec<(Uuid, Option<String>)>,
    pub fail_next: Option<ExecutorError>,
    pub fail_always: Option<ExecutorError>,
}

pub struct FakeExecutor {
    pub state: Mutex<FakeState>,
}

impl FakeExecutor {
    pub fn new() -> Self {
        Self {
            state: Mutex::new(FakeState::default()),
        }
    }

    pub fn fail_next(&self, error: ExecutorError) {
        self.state.lock().unwrap().fail_next = Some(error);
    }

    pub fn submission_count(&self) -> usize {
        self.state.lock().unwrap().submissions.len()
    }

    pub fn submissions(&self) -> Vec<JobPodSpec> {
        self.state.lock().unwrap().submissions.clone()
    }

    pub fn descheduled(&self) -> Vec<(Uuid, Option<String>)> {
        self.state.lock().unwrap().descheduled.clone()
    }
}

impl Executor for FakeExecutor {
    fn name(&self) -> &'static str {
        "local"
    }

    fn submit(&self, spec: &JobPodSpec) -> Result<String, ExecutorError> {
        let mut guard = self.state.lock().unwrap();
        guard.submissions.push(spec.clone());
        if let Some(error) = guard.fail_next.take() {
            return Err(error);
        }
        if let Some(error) = guard.fail_always.clone() {
            return Err(error);
        }
        Ok(format!("fake-{}", spec.job_id.simple()))
    }

    fn deschedule(&self, job_id: Uuid, pod_ref: Option<&str>) -> Result<(), ExecutorError> {
        self.state
            .lock()
            .unwrap()
            .descheduled
            .push((job_id, pod_ref.map(|s| s.to_string())));
        Ok(())
    }
}

pub fn test_db_url() -> String {
    std::env::var("PEMO_TEST_DATABASE_URL")
        .unwrap_or_else(|_| "postgres://pemo:pemo@127.0.0.1:55432/pemo_test".to_string())
}

pub fn db_client() -> Client {
    Client::connect(&test_db_url(), postgres::NoTls).expect("connect test database")
}

pub fn reset_db() {
    let mut client = db_client();
    client
        .batch_execute("DROP SCHEMA IF EXISTS core CASCADE; DROP SCHEMA IF EXISTS facts CASCADE;")
        .expect("drop schemas");
}

pub struct TestEnv {
    pub addr: SocketAddr,
    pub orch: Arc<Orchestrator>,
    pub executor: Arc<FakeExecutor>,
    _server: Option<HttpServer>,
}

impl TestEnv {
    pub fn start() -> Self {
        Self::start_with(OrchestratorConfig::default())
    }

    pub fn attach(addr: SocketAddr, orch: Arc<Orchestrator>) -> Self {
        Self {
            addr,
            orch,
            executor: Arc::new(FakeExecutor::new()),
            _server: None,
        }
    }

    pub fn start_with(mut config: OrchestratorConfig) -> Self {
        reset_db();
        let mut client = db_client();
        pemo_orchestrator::store::apply_schema(&mut client).expect("apply schema");
        if config.secret != SECRET {
            config.secret = SECRET.to_string();
        }
        let executor = Arc::new(FakeExecutor::new());
        let orch = Arc::new(Orchestrator::new(client, config, executor.clone()));
        let server = HttpServer::start("127.0.0.1:0", orch.clone()).expect("start server");
        Self {
            addr: server.addr,
            orch,
            executor,
            _server: Some(server),
        }
    }
}

pub fn http_request(
    addr: SocketAddr,
    method: &str,
    path: &str,
    token: Option<&str>,
    body: Option<&str>,
) -> (u16, Value) {
    let mut stream = TcpStream::connect(addr).expect("connect orchestrator");
    let body_str = body.unwrap_or("");
    let mut req = format!("{method} {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n");
    if let Some(token) = token {
        req.push_str(&format!("Authorization: Bearer {token}\r\n"));
    }
    if body.is_some() {
        req.push_str("Content-Type: application/json\r\n");
        req.push_str(&format!("Content-Length: {}\r\n", body_str.len()));
    }
    req.push_str("\r\n");
    req.push_str(body_str);
    stream.write_all(req.as_bytes()).expect("write request");
    let mut raw = String::new();
    stream.read_to_string(&mut raw).expect("read response");
    let (head, resp_body) = raw.split_once("\r\n\r\n").unwrap_or((&raw, ""));
    let status = head
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    let value = if resp_body.trim().is_empty() {
        json!({})
    } else {
        serde_json::from_str(resp_body).unwrap_or_else(|_| json!({"raw": resp_body}))
    };
    (status, value)
}

pub fn http_json(
    addr: SocketAddr,
    method: &str,
    path: &str,
    token: Option<&str>,
    body: Option<Value>,
) -> (u16, Value) {
    let body_str = body.map(|v| v.to_string());
    http_request(addr, method, path, token, body_str.as_deref())
}

pub fn trigger_body(recipe: &str, target: Value, input_version: &str, observed_at: &str) -> Value {
    json!({
        "recipe": recipe,
        "target": target,
        "input_version": input_version,
        "observed_at": observed_at,
        "source": "manual"
    })
}

pub fn llm_docs_target() -> Value {
    json!({"type": "repository", "key": "101", "service": "orders-service"})
}

pub fn create_job(env: &TestEnv, body: Value) -> (u16, Value) {
    http_json(
        env.addr,
        "POST",
        "/v1/jobs",
        Some(TRIGGER_TOKEN),
        Some(body),
    )
}

pub fn create_llm_docs(env: &TestEnv, version: &str, observed_at: &str) -> (u16, Value) {
    create_job(
        env,
        trigger_body("llm-docs", llm_docs_target(), version, observed_at),
    )
}

pub fn fetch_job(_env: &TestEnv, job_id: Uuid) -> pemo_orchestrator::model::Job {
    let mut client = db_client();
    let row = client
        .query_one(
            &format!(
                "SELECT {} FROM core.jobs WHERE id = $1",
                pemo_orchestrator::store::JOB_COLUMNS
            ),
            &[&job_id],
        )
        .expect("fetch job");
    pemo_orchestrator::store::job_from_row(&row)
}

pub fn job_count() -> i64 {
    let mut client = db_client();
    client
        .query_one("SELECT count(*) FROM core.jobs", &[])
        .unwrap()
        .get(0)
}

pub fn step_count(job_id: Uuid) -> i64 {
    let mut client = db_client();
    client
        .query_one(
            "SELECT count(*) FROM core.job_steps WHERE job_id=$1",
            &[&job_id],
        )
        .unwrap()
        .get(0)
}

pub fn mint_runner_token(job: &pemo_orchestrator::model::Job, sub: &str) -> String {
    let claims = Claims {
        iss: "pemo-orchestrator".into(),
        sub: sub.to_string(),
        job_id: job.id.to_string(),
        recipe: job.recipe.clone(),
        target: job.target.clone(),
        exp: (Utc::now() + Duration::hours(1)).timestamp() as u64,
    };
    mint_jwt(SECRET, &claims).expect("mint token")
}

pub fn token_from_response(response: &Value) -> String {
    response["job_token"]
        .as_str()
        .expect("job_token")
        .to_string()
}

pub fn save_step_body(name: &str, seq: i32, input_hash: &str, tokens: u64, cost: f64) -> Value {
    json!({
        "name": name,
        "seq": seq,
        "input_hash": input_hash,
        "output": {"name": name, "value": seq},
        "usage": {"turns": 1, "tokens": tokens, "cost_usd": cost}
    })
}
