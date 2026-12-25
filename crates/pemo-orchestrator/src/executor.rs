use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;
use std::thread;
use std::time::{Duration, Instant};
use uuid::Uuid;

#[derive(Clone, Debug)]
pub struct JobPodSpec {
    pub job_id: Uuid,
    pub attempt: i32,
    pub recipe: String,
    pub token: String,
    pub image: String,
    pub limits: Value,
    pub runtime_class: String,
    pub namespace: String,
    pub ttl_seconds: i32,
    pub deadline_sec: u64,
    pub env: Vec<(String, String)>,
}

#[derive(Clone, Debug)]
pub struct ExecutorError {
    pub code: String,
    pub message: String,
    pub retryable: bool,
    pub retry_after_ms: u64,
}

impl ExecutorError {
    pub fn forbidden(message: &str) -> Self {
        Self {
            code: "forbidden_pod_spec".into(),
            message: message.into(),
            retryable: false,
            retry_after_ms: 0,
        }
    }

    pub fn retryable(code: &str, message: &str) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
            retryable: true,
            retry_after_ms: 1000,
        }
    }
}

pub trait Executor: Send + Sync {
    fn name(&self) -> &'static str;
    fn submit(&self, spec: &JobPodSpec) -> Result<String, ExecutorError>;
    fn deschedule(&self, job_id: Uuid, pod_ref: Option<&str>) -> Result<(), ExecutorError>;
}

fn limit_string<'a>(limits: &'a Value, key: &str) -> Option<&'a str> {
    limits
        .get(key)
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty())
}

pub fn validate_spec(spec: &JobPodSpec) -> Result<(), ExecutorError> {
    if spec.image.trim().is_empty() {
        return Err(ExecutorError::forbidden("image is required"));
    }
    if spec.recipe.trim().is_empty() {
        return Err(ExecutorError::forbidden("recipe is required"));
    }
    if spec.runtime_class != "pemo-sandbox" {
        return Err(ExecutorError::forbidden(
            "runtimeClassName must be the virtualized pemo-sandbox class",
        ));
    }
    if limit_string(&spec.limits, "cpu").is_none() || limit_string(&spec.limits, "memory").is_none()
    {
        return Err(ExecutorError::forbidden(
            "cpu and memory limits are required",
        ));
    }
    if spec.ttl_seconds <= 0 || spec.deadline_sec == 0 {
        return Err(ExecutorError::forbidden(
            "ttl and deadline must be positive",
        ));
    }
    Ok(())
}

pub fn k8s_job_name(job_id: Uuid) -> String {
    format!("pemo-job-{}", job_id.simple())
}

pub fn build_k8s_job_manifest(spec: &JobPodSpec) -> Result<Value, ExecutorError> {
    validate_spec(spec)?;
    let cpu = limit_string(&spec.limits, "cpu").unwrap_or("1");
    let memory = limit_string(&spec.limits, "memory").unwrap_or("2Gi");
    let mut env = Vec::new();
    for (key, value) in &spec.env {
        if key == "PEMO_RECIPE" {
            continue;
        }
        env.push(json!({"name": key, "value": value}));
    }
    env.push(json!({"name": "PEMO_RECIPE", "value": spec.recipe}));
    env.push(json!({"name": "PEMO_JOB_ID", "value": spec.job_id.to_string()}));
    env.push(json!({"name": "PEMO_JOB_TOKEN", "value": spec.token}));
    let name = k8s_job_name(spec.job_id);
    let labels = json!({"app": "pemo-runner", "pemo/job-id": spec.job_id.to_string()});
    let manifest = json!({
        "apiVersion": "batch/v1",
        "kind": "Job",
        "metadata": {"name": name, "namespace": spec.namespace, "labels": labels},
        "spec": {
            "backoffLimit": 0,
            "ttlSecondsAfterFinished": spec.ttl_seconds,
            "activeDeadlineSeconds": spec.deadline_sec,
            "template": {
                "metadata": {"labels": labels},
                "spec": {
                    "restartPolicy": "Never",
                    "automountServiceAccountToken": false,
                    "terminationGracePeriodSeconds": 1,
                    "runtimeClassName": spec.runtime_class,
                    "securityContext": {
                        "runAsNonRoot": true,
                        "runAsUser": 65534,
                        "runAsGroup": 65534,
                        "fsGroup": 65534,
                        "seccompProfile": {"type": "RuntimeDefault"}
                    },
                    "containers": [{
                        "name": "runner",
                        "image": spec.image,
                        "imagePullPolicy": "IfNotPresent",
                        "env": env,
                        "resources": {
                            "requests": {"cpu": cpu, "memory": memory},
                            "limits": {"cpu": cpu, "memory": memory}
                        },
                        "securityContext": {
                            "readOnlyRootFilesystem": true,
                            "allowPrivilegeEscalation": false,
                            "runAsNonRoot": true,
                            "runAsUser": 65534,
                            "capabilities": {"drop": ["ALL"]}
                        },
                        "volumeMounts": [{"name": "workspace", "mountPath": "/workspace"}]
                    }],
                    "volumes": [{"name": "workspace", "emptyDir": {}}]
                }
            }
        }
    });
    validate_k8s_job_manifest(&manifest)?;
    Ok(manifest)
}

pub fn validate_k8s_job_manifest(manifest: &Value) -> Result<(), ExecutorError> {
    let pod_spec = manifest
        .pointer("/spec/template/spec")
        .and_then(Value::as_object)
        .ok_or_else(|| ExecutorError::forbidden("missing pod spec"))?;
    if pod_spec
        .get("automountServiceAccountToken")
        .and_then(Value::as_bool)
        != Some(false)
    {
        return Err(ExecutorError::forbidden(
            "automountServiceAccountToken must be false",
        ));
    }
    if let Some(sa) = pod_spec.get("serviceAccountName").and_then(Value::as_str) {
        if !sa.is_empty() && sa != "default" {
            return Err(ExecutorError::forbidden(
                "custom serviceAccountName is forbidden",
            ));
        }
    }
    for flag in ["hostNetwork", "hostPID", "hostIPC"] {
        if pod_spec.get(flag).and_then(Value::as_bool) == Some(true) {
            return Err(ExecutorError::forbidden(&format!("{flag} is forbidden")));
        }
    }
    let runtime_class = pod_spec
        .get("runtimeClassName")
        .and_then(Value::as_str)
        .unwrap_or("");
    if runtime_class != "pemo-sandbox" {
        return Err(ExecutorError::forbidden(
            "runtimeClassName must be the virtualized pemo-sandbox class",
        ));
    }
    for volume in pod_spec
        .get("volumes")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        if volume.get("emptyDir").is_none() {
            return Err(ExecutorError::forbidden(
                "only emptyDir volumes are allowed",
            ));
        }
    }
    let containers = pod_spec
        .get("containers")
        .and_then(Value::as_array)
        .ok_or_else(|| ExecutorError::forbidden("containers are required"))?;
    if containers.len() != 1 {
        return Err(ExecutorError::forbidden(
            "exactly one container is required",
        ));
    }
    let container = &containers[0];
    if container.get("name").and_then(Value::as_str) != Some("runner") {
        return Err(ExecutorError::forbidden("container must be named runner"));
    }
    if container
        .get("image")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .is_empty()
    {
        return Err(ExecutorError::forbidden("container image is required"));
    }
    let limits = container.pointer("/resources/limits");
    let requests = container.pointer("/resources/requests");
    for (name, part) in [("limits", limits), ("requests", requests)] {
        let Some(part) = part else {
            return Err(ExecutorError::forbidden(&format!(
                "resources.{name} is required"
            )));
        };
        if part
            .get("cpu")
            .and_then(Value::as_str)
            .unwrap_or("")
            .is_empty()
            || part
                .get("memory")
                .and_then(Value::as_str)
                .unwrap_or("")
                .is_empty()
        {
            return Err(ExecutorError::forbidden(&format!(
                "resources.{name} cpu/memory required"
            )));
        }
    }
    let sc = container
        .get("securityContext")
        .cloned()
        .unwrap_or(json!({}));
    if sc.get("readOnlyRootFilesystem").and_then(Value::as_bool) != Some(true) {
        return Err(ExecutorError::forbidden(
            "readOnlyRootFilesystem must be true",
        ));
    }
    if sc.get("allowPrivilegeEscalation").and_then(Value::as_bool) != Some(false) {
        return Err(ExecutorError::forbidden(
            "allowPrivilegeEscalation must be false",
        ));
    }
    if sc.get("runAsNonRoot").and_then(Value::as_bool) != Some(true) {
        return Err(ExecutorError::forbidden("runAsNonRoot must be true"));
    }
    let dropped = sc
        .pointer("/capabilities/drop")
        .and_then(Value::as_array)
        .map(|items| items.iter().any(|v| v.as_str() == Some("ALL")))
        .unwrap_or(false);
    if !dropped {
        return Err(ExecutorError::forbidden(
            "capabilities.drop must include ALL",
        ));
    }
    for env in container
        .get("env")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        if env.pointer("/valueFrom/secretKeyRef").is_some() {
            return Err(ExecutorError::forbidden("secretKeyRef is forbidden"));
        }
    }
    if container.get("envFrom").is_some() {
        return Err(ExecutorError::forbidden("envFrom is forbidden"));
    }
    if container
        .get("volumeMounts")
        .and_then(Value::as_array)
        .map(|m| {
            m.iter().any(|v| {
                v.get("name").and_then(Value::as_str) == Some("sa-token")
                    || v.get("mountPath").and_then(Value::as_str)
                        == Some("/var/run/secrets/kubernetes.io/serviceaccount")
            })
        })
        .unwrap_or(false)
    {
        return Err(ExecutorError::forbidden(
            "service account token mount is forbidden",
        ));
    }
    Ok(())
}

pub struct LocalExecutor {
    stub_bin: PathBuf,
    base_env: Vec<(String, String)>,
    children: Mutex<HashMap<String, Child>>,
    work_root: PathBuf,
}

impl LocalExecutor {
    pub fn new(stub_bin: PathBuf, base_env: Vec<(String, String)>) -> Self {
        Self {
            stub_bin,
            base_env,
            children: Mutex::new(HashMap::new()),
            work_root: std::env::temp_dir().join("pemo-local-jobs"),
        }
    }
}

impl Executor for LocalExecutor {
    fn name(&self) -> &'static str {
        "local"
    }

    fn submit(&self, spec: &JobPodSpec) -> Result<String, ExecutorError> {
        validate_spec(spec)?;
        if !self.stub_bin.is_file() {
            return Err(ExecutorError::retryable(
                "runner_binary_missing",
                &format!("stub runner not found at {}", self.stub_bin.display()),
            ));
        }
        let pod_ref = format!("local-{}-a{}", spec.job_id.simple(), spec.attempt);
        let workdir = self.work_root.join(&pod_ref);
        std::fs::create_dir_all(&workdir)
            .map_err(|e| ExecutorError::retryable("runner_spawn_failed", &e.to_string()))?;
        let mut cmd = Command::new(&self.stub_bin);
        cmd.env_clear();
        for (key, value) in &self.base_env {
            cmd.env(key, value);
        }
        cmd.env("PEMO_RECIPE", &spec.recipe);
        cmd.env("PEMO_JOB_ID", spec.job_id.to_string());
        cmd.env("PEMO_JOB_TOKEN", &spec.token);
        cmd.env("PEMO_LOCAL_WORKDIR", &workdir);
        cmd.env("PEMO_WORKSPACE", &workdir);
        cmd.current_dir(&workdir);
        cmd.stdout(Stdio::null()).stderr(Stdio::null());
        let child = cmd.spawn().map_err(|e| {
            let _ = std::fs::remove_dir_all(&workdir);
            ExecutorError::retryable("runner_spawn_failed", &format!("spawn stub runner: {e}"))
        })?;
        self.children
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(pod_ref.clone(), child);
        Ok(pod_ref)
    }

    fn deschedule(&self, _job_id: Uuid, pod_ref: Option<&str>) -> Result<(), ExecutorError> {
        let Some(pod_ref) = pod_ref else {
            return Ok(());
        };
        if let Some(mut child) = self
            .children
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(pod_ref)
        {
            let _ = child.kill();
            let _ = child.wait();
        }
        let workdir: &Path = &self.work_root.join(pod_ref);
        if workdir.exists() {
            let _ = std::fs::remove_dir_all(workdir);
        }
        Ok(())
    }
}

pub struct KubernetesExecutor {
    namespace: String,
    kubectl: String,
    runtime_class: String,
    base_env: Vec<(String, String)>,
    timeout: Duration,
}

impl KubernetesExecutor {
    pub fn new(
        namespace: String,
        kubectl: String,
        runtime_class: String,
        base_env: Vec<(String, String)>,
    ) -> Self {
        Self {
            namespace,
            kubectl,
            runtime_class,
            base_env,
            timeout: Duration::from_secs(10),
        }
    }

    fn run_kubectl(
        &self,
        args: &[&str],
        stdin: Option<&str>,
    ) -> Result<(bool, String), ExecutorError> {
        let mut cmd = Command::new(&self.kubectl);
        cmd.args(args);
        cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
        if stdin.is_some() {
            cmd.stdin(Stdio::piped());
        } else {
            cmd.stdin(Stdio::null());
        }
        let mut child = cmd.spawn().map_err(|e| {
            ExecutorError::retryable("kubernetes_unavailable", &format!("spawn kubectl: {e}"))
        })?;
        if let Some(input) = stdin {
            if let Some(mut pipe) = child.stdin.take() {
                let _ = pipe.write_all(input.as_bytes());
            }
        }
        let deadline = Instant::now() + self.timeout;
        loop {
            match child.try_wait() {
                Ok(Some(status)) => {
                    let output = child.wait_with_output().map_err(|e| {
                        ExecutorError::retryable("kubernetes_unavailable", &e.to_string())
                    })?;
                    let stderr = String::from_utf8_lossy(&output.stderr).to_string();
                    return Ok((status.success(), stderr));
                }
                Ok(None) => {
                    if Instant::now() >= deadline {
                        let _ = child.kill();
                        let _ = child.wait();
                        return Err(ExecutorError::retryable(
                            "upstream_timeout",
                            "kubernetes API timeout",
                        ));
                    }
                    thread::sleep(Duration::from_millis(20));
                }
                Err(e) => {
                    return Err(ExecutorError::retryable(
                        "kubernetes_unavailable",
                        &e.to_string(),
                    ));
                }
            }
        }
    }
}

impl Executor for KubernetesExecutor {
    fn name(&self) -> &'static str {
        "kubernetes"
    }

    fn submit(&self, spec: &JobPodSpec) -> Result<String, ExecutorError> {
        let mut spec = spec.clone();
        spec.namespace = self.namespace.clone();
        spec.runtime_class = self.runtime_class.clone();
        let mut env = self.base_env.clone();
        env.extend(spec.env.clone());
        spec.env = env;
        let manifest = build_k8s_job_manifest(&spec)?;
        let name = k8s_job_name(spec.job_id);
        let payload = serde_json::to_string(&manifest).unwrap_or_default();
        let args = ["create", "-f", "-", "--namespace", &self.namespace];
        let (ok, stderr) = self.run_kubectl(&args, Some(&payload))?;
        if ok || stderr.contains("AlreadyExists") || stderr.contains("already exists") {
            return Ok(name);
        }
        Err(ExecutorError::retryable(
            "upstream_unavailable",
            &format!("kubernetes create failed: {}", stderr.trim()),
        ))
    }

    fn deschedule(&self, job_id: Uuid, _pod_ref: Option<&str>) -> Result<(), ExecutorError> {
        let name = k8s_job_name(job_id);
        let (ok, stderr) = self.run_kubectl(
            &[
                "delete",
                "job",
                &name,
                "--namespace",
                &self.namespace,
                "--ignore-not-found",
                "--cascade=foreground",
                "--wait=true",
                "--timeout=20s",
            ],
            None,
        )?;
        if !ok {
            return Err(ExecutorError::retryable("kubernetes_unavailable", &stderr));
        }
        let selector = format!("pemo/job-id={job_id}");
        let (pods_ok, pods_err) = self.run_kubectl(
            &[
                "delete",
                "pods",
                "-l",
                &selector,
                "--namespace",
                &self.namespace,
                "--ignore-not-found",
                "--wait=true",
                "--timeout=20s",
            ],
            None,
        )?;
        if !pods_ok {
            return Err(ExecutorError::retryable(
                "kubernetes_unavailable",
                &pods_err,
            ));
        }
        Ok(())
    }
}
