use std::fs;
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use crate::error::RunnerError;

#[derive(Clone, Debug)]
pub struct CommandResult {
    pub exit_code: i32,
    pub stdout: String,
    pub stderr: String,
    pub timed_out: bool,
    pub duration_ms: u64,
}

#[derive(Clone, Debug)]
pub struct Sandbox {
    pub root: PathBuf,
}

impl Sandbox {
    pub fn new(root: PathBuf) -> Self {
        Self { root }
    }

    pub fn ensure_writable(&self) -> Result<(), RunnerError> {
        let metadata = fs::metadata(&self.root).map_err(|e| {
            RunnerError::workspace_unavailable(format!(
                "workspace {} is missing: {e}",
                self.root.display()
            ))
        })?;
        if !metadata.is_dir() {
            return Err(RunnerError::workspace_unavailable(format!(
                "workspace {} is not a directory",
                self.root.display()
            )));
        }
        let probe = self.root.join(".pemo-write-probe");
        fs::write(&probe, b"probe").map_err(|e| {
            RunnerError::workspace_unavailable(format!(
                "workspace {} is not writable: {e}",
                self.root.display()
            ))
        })?;
        let _ = fs::remove_file(&probe);
        Ok(())
    }

    fn relative_path(&self, path: &str) -> Result<PathBuf, RunnerError> {
        if path.is_empty() || path.starts_with('/') || path.contains('\0') {
            return Err(RunnerError::policy_violation(format!(
                "path {path} must be relative to the workspace"
            )));
        }
        let candidate = Path::new(path);
        for component in candidate.components() {
            match component {
                Component::Normal(_) => {}
                _ => {
                    return Err(RunnerError::policy_violation(format!(
                        "path {path} escapes the workspace"
                    )))
                }
            }
        }
        Ok(self.root.join(candidate))
    }

    pub fn write_file(&self, path: &str, content: &str) -> Result<(), RunnerError> {
        self.ensure_writable()?;
        let dest = self.relative_path(path)?;
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent).map_err(|e| {
                RunnerError::workspace_unavailable(format!(
                    "cannot create directory for {path}: {e}"
                ))
            })?;
        }
        fs::write(&dest, content.as_bytes())
            .map_err(|e| RunnerError::workspace_unavailable(format!("cannot write {path}: {e}")))
    }

    pub fn read_file(&self, path: &str) -> Result<String, RunnerError> {
        let target = self.relative_path(path)?;
        let bytes = fs::read(&target).map_err(|e| {
            RunnerError::new(
                "file_not_found",
                format!("cannot read {path}: {e}"),
                false,
                0,
            )
        })?;
        String::from_utf8(bytes).map_err(|e| {
            RunnerError::new(
                "invalid_file_content",
                format!("{path} is not UTF-8: {e}"),
                false,
                0,
            )
        })
    }

    pub fn exists(&self, path: &str) -> bool {
        self.relative_path(path)
            .map(|p| p.is_file())
            .unwrap_or(false)
    }

    pub fn working_dir(&self, working_dir: &str) -> Result<PathBuf, RunnerError> {
        let trimmed = working_dir.trim_end_matches('/');
        if trimmed == "/workspace" || trimmed.is_empty() {
            return Ok(self.root.clone());
        }
        if let Some(rel) = trimmed.strip_prefix("/workspace/") {
            return self.relative_path(rel);
        }
        if working_dir.starts_with('/') {
            return Err(RunnerError::policy_violation(format!(
                "working_dir {working_dir} must be inside /workspace"
            )));
        }
        self.relative_path(working_dir)
    }

    pub fn run_command(
        &self,
        argv: &[String],
        working_dir: &str,
        timeout: Duration,
        env_allowlist: &[String],
        extra_env: &[(String, String)],
    ) -> Result<CommandResult, RunnerError> {
        self.ensure_writable()?;
        let Some(program) = argv.first() else {
            return Err(RunnerError::invalid_recipe("empty command"));
        };
        let dir = self.working_dir(working_dir)?;
        if !dir.is_dir() {
            return Err(RunnerError::workspace_unavailable(format!(
                "working directory {} does not exist",
                dir.display()
            )));
        }
        let mut command = Command::new(program);
        command
            .args(&argv[1..])
            .current_dir(&dir)
            .env_clear()
            .env(
                "PATH",
                "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin",
            )
            .env("HOME", "/nonexistent")
            .env("LANG", "C.UTF-8")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        for name in env_allowlist {
            if let Ok(value) = std::env::var(name) {
                command.env(name, value);
            }
        }
        for (name, value) in extra_env {
            command.env(name, value);
        }
        let started = Instant::now();
        let mut child = command.spawn().map_err(|e| {
            RunnerError::new(
                "tool_error",
                format!("cannot start {}: {e}", program),
                false,
                0,
            )
        })?;
        let mut stdout_pipe = child.stdout.take();
        let mut stderr_pipe = child.stderr.take();
        let stdout_handle = thread::spawn(move || {
            let mut buf = String::new();
            if let Some(pipe) = stdout_pipe.as_mut() {
                let mut bytes = Vec::new();
                let _ = pipe.read_to_end(&mut bytes);
                buf = String::from_utf8_lossy(&bytes).to_string();
            }
            buf
        });
        let stderr_handle = thread::spawn(move || {
            let mut buf = String::new();
            if let Some(pipe) = stderr_pipe.as_mut() {
                let mut bytes = Vec::new();
                let _ = pipe.read_to_end(&mut bytes);
                buf = String::from_utf8_lossy(&bytes).to_string();
            }
            buf
        });
        let mut timed_out = false;
        let exit_code;
        loop {
            match child.try_wait() {
                Ok(Some(status)) => {
                    exit_code = status.code().unwrap_or(-1);
                    break;
                }
                Ok(None) => {
                    if started.elapsed() >= timeout {
                        timed_out = true;
                        let _ = child.kill();
                        let _ = child.wait();
                        exit_code = -1;
                        break;
                    }
                    thread::sleep(Duration::from_millis(10));
                }
                Err(e) => {
                    let _ = child.kill();
                    return Err(RunnerError::new(
                        "tool_error",
                        format!("command wait failed: {e}"),
                        false,
                        0,
                    ));
                }
            }
        }
        let stdout = stdout_handle.join().unwrap_or_default();
        let stderr = stderr_handle.join().unwrap_or_default();
        Ok(CommandResult {
            exit_code,
            stdout,
            stderr,
            timed_out,
            duration_ms: started.elapsed().as_millis() as u64,
        })
    }
}
