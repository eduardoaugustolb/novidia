use std::process::Stdio;
use std::time::Duration;

use thiserror::Error;
use tokio::process::Command;

#[derive(Debug, Error)]
pub enum SshError {
    #[error("invalid SSH host: {0}")]
    InvalidHost(String),
    #[error("failed to start ssh: {0}")]
    Spawn(#[source] std::io::Error),
    #[error("failed to communicate with ssh: {0}")]
    Io(#[source] std::io::Error),
    #[error("SSH command timed out")]
    Timeout,
}

#[derive(Clone, Debug)]
pub struct SshResult {
    pub exit_code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
    pub timed_out: bool,
}

#[derive(Clone)]
pub struct SshRunner {
    binary: String,
    default_timeout: Duration,
}

impl Default for SshRunner {
    fn default() -> Self {
        Self {
            binary: "ssh".into(),
            default_timeout: Duration::from_secs(60),
        }
    }
}

impl SshRunner {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_binary(binary: impl Into<String>) -> Self {
        Self {
            binary: binary.into(),
            default_timeout: Duration::from_secs(60),
        }
    }

    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.default_timeout = timeout;
        self
    }

    pub async fn run<I, S>(
        &self,
        host: &str,
        remote_args: I,
        timeout: Option<Duration>,
    ) -> Result<SshResult, SshError>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        self.run_script(host, remote_script(remote_args), timeout)
            .await
    }

    pub async fn run_shell(
        &self,
        host: &str,
        script: &str,
        timeout: Option<Duration>,
    ) -> Result<SshResult, SshError> {
        self.run_script(host, script.to_owned(), timeout).await
    }

    async fn run_script(
        &self,
        host: &str,
        script: String,
        timeout: Option<Duration>,
    ) -> Result<SshResult, SshError> {
        validate_host(host)?;
        let timeout = timeout.unwrap_or(self.default_timeout);
        let mut command = Command::new(&self.binary);
        command.arg("--").arg(host).arg(script);
        command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = command.spawn().map_err(SshError::Spawn)?;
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
        let status = match tokio::time::timeout(timeout, child.wait()).await {
            Ok(result) => result.map_err(SshError::Io)?,
            Err(_) => {
                let _ = child.start_kill();
                let _ = child.wait().await;
                return Ok(SshResult {
                    exit_code: None,
                    stdout: String::from_utf8_lossy(&collect_output(stdout_task).await?)
                        .into_owned(),
                    stderr: String::from_utf8_lossy(&collect_output(stderr_task).await?)
                        .into_owned(),
                    timed_out: true,
                });
            }
        };
        Ok(SshResult {
            exit_code: status.code(),
            stdout: String::from_utf8_lossy(&collect_output(stdout_task).await?).into_owned(),
            stderr: String::from_utf8_lossy(&collect_output(stderr_task).await?).into_owned(),
            timed_out: false,
        })
    }

    pub async fn read_file(
        &self,
        host: &str,
        path: &str,
        timeout: Option<Duration>,
    ) -> Result<String, SshError> {
        let result = self.run(host, ["cat", "--", path], timeout).await?;
        if result.exit_code != Some(0) {
            return Err(SshError::Io(std::io::Error::other(format!(
                "remote cat failed with exit code {:?}",
                result.exit_code
            ))));
        }
        Ok(result.stdout)
    }
}

fn remote_script<I, S>(arguments: I) -> String
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let mut parts = Vec::new();
    for argument in arguments {
        let value = argument.as_ref();
        parts.push(format!("'{}'", value.replace('\'', "'\\''")));
    }
    if parts.is_empty() {
        "true".into()
    } else {
        parts.join(" ")
    }
}

fn validate_host(host: &str) -> Result<(), SshError> {
    if host.is_empty()
        || host.starts_with('-')
        || !host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "._-@:".contains(c))
    {
        return Err(SshError::InvalidHost(host.to_owned()));
    }
    Ok(())
}

async fn collect_output(
    task: tokio::task::JoinHandle<Result<Vec<u8>, std::io::Error>>,
) -> Result<Vec<u8>, SshError> {
    match task.await {
        Ok(Ok(bytes)) => Ok(bytes),
        Ok(Err(error)) => Err(SshError::Io(error)),
        Err(error) => Err(SshError::Io(std::io::Error::other(error.to_string()))),
    }
}

use tokio::io::AsyncReadExt;
