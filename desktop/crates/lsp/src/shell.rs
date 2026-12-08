use std::collections::HashMap;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use thiserror::Error;
use tokio::process::Command;

#[derive(Debug, Error)]
pub enum ShellError {
    #[error("shell command was denied by the approval gate")]
    Denied,
    #[error("failed to start shell command: {0}")]
    Spawn(#[source] std::io::Error),
    #[error("failed to communicate with shell command: {0}")]
    Io(#[source] std::io::Error),
    #[error("shell command timed out")]
    Timeout,
}

#[derive(Clone, Debug)]
pub struct ShellRequest {
    pub command: String,
    pub working_directory: Option<PathBuf>,
    pub environment: HashMap<String, String>,
    pub timeout: Duration,
}

#[derive(Clone, Debug)]
pub struct ShellResult {
    pub exit_code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
    pub timed_out: bool,
}

#[async_trait]
pub trait ApprovalGate: Send + Sync {
    async fn approve(&self, request: &ShellRequest) -> Result<bool, ShellError>;
}

pub struct AllowAll;

#[async_trait]
impl ApprovalGate for AllowAll {
    async fn approve(&self, _request: &ShellRequest) -> Result<bool, ShellError> {
        Ok(true)
    }
}

#[derive(Clone)]
pub struct ShellRunner {
    gate: Arc<dyn ApprovalGate>,
    shell: PathBuf,
}

impl ShellRunner {
    pub fn new(gate: Arc<dyn ApprovalGate>) -> Self {
        Self {
            gate,
            shell: PathBuf::from("/bin/sh"),
        }
    }

    pub fn with_shell(gate: Arc<dyn ApprovalGate>, shell: PathBuf) -> Self {
        Self { gate, shell }
    }

    pub async fn execute(&self, request: ShellRequest) -> Result<ShellResult, ShellError> {
        if !self.gate.approve(&request).await? {
            return Err(ShellError::Denied);
        }
        if request.timeout.is_zero() {
            return Err(ShellError::Timeout);
        }
        let mut command = Command::new(&self.shell);
        command
            .arg("-c")
            .arg(&request.command)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if let Some(directory) = &request.working_directory {
            command.current_dir(directory);
        }
        for (key, value) in &request.environment {
            command.env(key, value);
        }
        let mut child = command.spawn().map_err(ShellError::Spawn)?;
        let stdout = child.stdout.take();
        let stderr = child.stderr.take();
        let stdout_task = tokio::spawn(async move {
            let mut pipe = stdout.ok_or_else(|| std::io::Error::other("stdout unavailable"))?;
            let mut bytes = Vec::new();
            pipe.read_to_end(&mut bytes).await?;
            Ok::<Vec<u8>, std::io::Error>(bytes)
        });
        let stderr_task = tokio::spawn(async move {
            let mut pipe = stderr.ok_or_else(|| std::io::Error::other("stderr unavailable"))?;
            let mut bytes = Vec::new();
            pipe.read_to_end(&mut bytes).await?;
            Ok::<Vec<u8>, std::io::Error>(bytes)
        });
        let status = match tokio::time::timeout(request.timeout, child.wait()).await {
            Ok(result) => result.map_err(ShellError::Io)?,
            Err(_) => {
                let _ = child.start_kill();
                let _ = child.wait().await;
                return Ok(ShellResult {
                    exit_code: None,
                    stdout: String::from_utf8_lossy(&collect_output(stdout_task).await?)
                        .into_owned(),
                    stderr: String::from_utf8_lossy(&collect_output(stderr_task).await?)
                        .into_owned(),
                    timed_out: true,
                });
            }
        };
        let stdout = collect_output(stdout_task).await?;
        let stderr = collect_output(stderr_task).await?;
        Ok(ShellResult {
            exit_code: status.code(),
            stdout: String::from_utf8_lossy(&stdout).into_owned(),
            stderr: String::from_utf8_lossy(&stderr).into_owned(),
            timed_out: false,
        })
    }
}

async fn collect_output(
    task: tokio::task::JoinHandle<Result<Vec<u8>, std::io::Error>>,
) -> Result<Vec<u8>, ShellError> {
    match task.await {
        Ok(Ok(bytes)) => Ok(bytes),
        Ok(Err(error)) => Err(ShellError::Io(error)),
        Err(error) => Err(ShellError::Io(std::io::Error::other(error.to_string()))),
    }
}

use tokio::io::AsyncReadExt;
