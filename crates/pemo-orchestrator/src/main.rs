use chrono::Utc;
use pemo_orchestrator::executor::{Executor, KubernetesExecutor, LocalExecutor};
use pemo_orchestrator::http::serve_forever;
use pemo_orchestrator::service::{Orchestrator, OrchestratorConfig};
use std::env;
use std::path::PathBuf;
use std::sync::Arc;
use std::thread;
use std::time::Duration;

fn stub_bin_path() -> PathBuf {
    if let Ok(path) = env::var("PEMO_STUB_RUNNER_BIN") {
        return PathBuf::from(path);
    }
    if let Ok(exe) = env::current_exe() {
        if let Some(dir) = exe.parent() {
            for candidate in [
                "pemo-runner-stub",
                "../pemo-runner-stub",
                "../../target/debug/pemo-runner-stub",
                "../../target/release/pemo-runner-stub",
            ] {
                let path = dir.join(candidate);
                if path.is_file() {
                    return path;
                }
            }
        }
    }
    PathBuf::from("target/debug/pemo-runner-stub")
}

fn base_env() -> Vec<(String, String)> {
    let mut out = vec![
        (
            "PEMO_ORCHESTRATOR_URL".to_string(),
            env::var("PEMO_ORCHESTRATOR_URL").unwrap_or_else(|_| "http://orchestrator:9000".into()),
        ),
        (
            "PEMO_CONNECTOR_GITLAB_URL".to_string(),
            env::var("PEMO_CONNECTOR_GITLAB_URL")
                .unwrap_or_else(|_| "http://connector-gitlab:8080".into()),
        ),
        (
            "PEMO_CONNECTOR_LLM_URL".to_string(),
            env::var("PEMO_CONNECTOR_LLM_URL")
                .unwrap_or_else(|_| "http://connector-llm:8080".into()),
        ),
        (
            "PEMO_OTEL_EXPORTER_OTLP_ENDPOINT".to_string(),
            env::var("PEMO_OTEL_EXPORTER_OTLP_ENDPOINT")
                .unwrap_or_else(|_| "http://otel-collector:4317".into()),
        ),
    ];
    for (key, value) in env::vars() {
        if key.starts_with("PEMO_STUB_")
            || key.starts_with("PEMO_CONNECTOR_")
            || matches!(
                key.as_str(),
                "PEMO_RECIPE"
                    | "PEMO_LLM_MODEL"
                    | "PEMO_TELEMETRY_FILE"
                    | "PEMO_PI_BINARY"
                    | "PEMO_HEARTBEAT_MS"
            )
        {
            out.push((key, value));
        }
    }
    out
}

fn pg_config(url: &str) -> postgres::Config {
    let mut config = postgres::Config::new();
    if let Some(rest) = url
        .strip_prefix("postgres://")
        .or_else(|| url.strip_prefix("postgresql://"))
    {
        let clean = rest.split('?').next().unwrap_or(rest);
        let (auth, host_db) = clean.split_once('@').unwrap_or(("", clean));
        let (user, password) = auth.split_once(':').unwrap_or((auth, ""));
        let (host_port, db) = host_db.split_once('/').unwrap_or((host_db, ""));
        let (host, port) = host_port.rsplit_once(':').unwrap_or((host_port, "5432"));
        if !user.is_empty() {
            config.user(user);
        }
        if !password.is_empty() {
            config.password(password);
        }
        if !host.is_empty() {
            config.host(host);
        }
        if let Ok(port) = port.parse::<u16>() {
            config.port(port);
        }
        if !db.is_empty() {
            config.dbname(db);
        }
    }
    config.connect_timeout(Duration::from_secs(5));
    config
}

fn connect_db(url: &str, timeout_secs: u64) -> postgres::Client {
    let deadline = std::time::Instant::now() + Duration::from_secs(timeout_secs);
    let config = pg_config(url);
    loop {
        match config.connect(postgres::NoTls) {
            Ok(client) => return client,
            Err(error) => {
                if std::time::Instant::now() >= deadline {
                    eprintln!("orchestrator: cannot connect to database: {error}");
                    std::process::exit(1);
                }
                thread::sleep(Duration::from_millis(500));
            }
        }
    }
}

fn main() {
    let mut config = OrchestratorConfig::default();
    if let Ok(secret) = env::var("PEMO_INTERNAL_SECRET") {
        config.secret = secret;
    }
    if let Ok(token) = env::var("PEMO_TRIGGER_TOKEN") {
        config.trigger_token = token;
    }
    if let Ok(value) = env::var("PEMO_LEASE_SECONDS") {
        if let Ok(seconds) = value.parse::<i64>() {
            config.lease_seconds = seconds;
        }
    }
    if let Ok(value) = env::var("PEMO_MAX_ATTEMPTS") {
        if let Ok(attempts) = value.parse::<i32>() {
            config.max_attempts = attempts;
        }
    }
    if let Ok(value) = env::var("PEMO_RUNTIME_CLASS") {
        config.runtime_class = value;
    }

    if let Err(error) = config.apply_env_lookup(|key| env::var(key).ok()) {
        eprintln!("orchestrator: invalid configuration: {error}");
        std::process::exit(1);
    }

    let database_url = env::var("DATABASE_URL")
        .unwrap_or_else(|_| "postgres://pemo:pemo@postgres:5432/pemo".to_string());
    let connect_timeout = env::var("PEMO_DB_CONNECT_TIMEOUT_SECS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(30);
    let mut client = connect_db(&database_url, connect_timeout);
    let schema = include_str!("../../../docs/contracts/storage.sql");
    let schema_result = (|| -> Result<(), postgres::Error> {
        let mut tx = client.transaction()?;
        tx.query_one(
            "SELECT pg_advisory_xact_lock(hashtext($1))",
            &[&"pemo-schema-init"],
        )?;
        tx.batch_execute(schema)?;
        tx.commit()
    })();
    if let Err(error) = schema_result {
        eprintln!("orchestrator: apply schema failed: {error}");
        std::process::exit(1);
    }

    let executor_name = env::var("PEMO_EXECUTOR").unwrap_or_else(|_| "local".into());
    let executor: Arc<dyn Executor> = match executor_name.as_str() {
        "kubernetes" => Arc::new(KubernetesExecutor::new(
            env::var("PEMO_K8S_NAMESPACE").unwrap_or_else(|_| "pemo".into()),
            env::var("PEMO_KUBECTL").unwrap_or_else(|_| "kubectl".into()),
            config.runtime_class.clone(),
            base_env(),
        )),
        _ => Arc::new(LocalExecutor::new(stub_bin_path(), base_env())),
    };
    let executor_label = executor.name();
    let orchestrator = Arc::new(Orchestrator::new(client, config, executor));

    let reconcile_ms = env::var("PEMO_RECONCILE_INTERVAL_MS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(1000);
    {
        let orchestrator = orchestrator.clone();
        thread::Builder::new()
            .stack_size(512 * 1024)
            .spawn(move || loop {
                thread::sleep(Duration::from_millis(reconcile_ms));
                if let Err(error) = orchestrator.reconcile_due_now(Utc::now()) {
                    eprintln!("orchestrator: reconcile error: {error:?}");
                }
            })
            .expect("spawn reconciler");
    }

    let addr = env::var("PEMO_ORCHESTRATOR_ADDR").unwrap_or_else(|_| "0.0.0.0:9000".into());
    eprintln!("pemo-orchestrator listening on {addr} (executor {executor_label})");
    if let Err(error) = serve_forever(&addr, orchestrator) {
        eprintln!("pemo-orchestrator failed: {error}");
        std::process::exit(1);
    }
}
