//! Model facing tools for the background jobs registry.
//!
//! The synchronous `run_command` tool blocks the agent until the command
//! finishes. The job tools expose the same capability in the background: the
//! agent starts a job, keeps working and later inspects or kills it.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use novidia_agent::tool::{Tool, ToolContext, ToolError, ToolOutput};
use novidia_jobs::{JobRegistry, JobSpec, JobStatus};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::oneshot;

/// Starts a background job.
pub struct JobStartTool {
    registry: Arc<JobRegistry>,
}

impl JobStartTool {
    /// Bind the tool to a job registry.
    pub fn new(registry: Arc<JobRegistry>) -> Self {
        Self { registry }
    }
}

#[async_trait]
impl Tool for JobStartTool {
    fn name(&self) -> &str {
        "job_start"
    }

    fn description(&self) -> &str {
        "Start a command in the background and return its job id immediately. Use for long-running commands (builds, test suites, servers): keep working on other steps, then collect the result with wait(mode=\"job\", job_id=...) or job_inspect. Prefer this over a blocking shell call for anything that may take more than a few seconds."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "additionalProperties": false,
            "required": ["command"],
            "properties": {
                "command": { "type": "string", "description": "Command to execute." },
                "args": {
                    "type": "array",
                    "items": { "type": "string" },
                    "description": "Arguments of the command."
                },
                "cwd": { "type": "string", "description": "Working directory, inside the workspace." },
                "timeout_ms": { "type": "integer", "minimum": 1, "description": "Kill the job after this many milliseconds." }
            }
        })
    }

    async fn execute(
        &self,
        arguments: Value,
        _context: ToolContext,
    ) -> Result<ToolOutput, ToolError> {
        let command = arguments
            .get("command")
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| ToolError::new("job_start needs a non-empty command"))?
            .to_string();
        let args = arguments
            .get("args")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect::<Vec<String>>()
            })
            .unwrap_or_default();
        let cwd = arguments
            .get("cwd")
            .and_then(Value::as_str)
            .map(std::path::PathBuf::from);
        let timeout = arguments
            .get("timeout_ms")
            .and_then(Value::as_u64)
            .map(std::time::Duration::from_millis);

        let spec = JobSpec {
            command,
            args,
            cwd,
            env: Vec::new(),
            timeout,
        };
        let id = self
            .registry
            .spawn(spec)
            .await
            .map_err(|error| ToolError::new(error.to_string()))?;
        Ok(
            ToolOutput::text(format!("job {}", id.as_str())).with_metadata(
                [("jobId".to_string(), Value::String(id.as_str().to_string()))]
                    .into_iter()
                    .collect(),
            ),
        )
    }
}

/// Reads the state and the output of a background job.
pub struct JobInspectTool {
    registry: Arc<JobRegistry>,
}

impl JobInspectTool {
    /// Bind the tool to a job registry.
    pub fn new(registry: Arc<JobRegistry>) -> Self {
        Self { registry }
    }
}

#[async_trait]
impl Tool for JobInspectTool {
    fn name(&self) -> &str {
        "job_inspect"
    }

    fn description(&self) -> &str {
        "Inspect a background job: status, exit code and output produced so far."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "additionalProperties": false,
            "required": ["job_id"],
            "properties": {
                "job_id": { "type": "string", "description": "Id of the job." },
                "since": { "type": "integer", "minimum": 0, "description": "Only return output produced after this sequence." }
            }
        })
    }

    async fn execute(
        &self,
        arguments: Value,
        _context: ToolContext,
    ) -> Result<ToolOutput, ToolError> {
        let raw = arguments
            .get("job_id")
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| ToolError::new("job_inspect needs a job_id"))?;
        let id: novidia_jobs::JobId = raw
            .parse()
            .map_err(|_| ToolError::new(format!("job id inválido: {raw}")))?;
        let since = arguments.get("since").and_then(Value::as_u64).unwrap_or(0);
        let output = self.registry.output(&id, since).await;
        let status = self
            .registry
            .get(&id)
            .await
            .map(|job| match job.status {
                JobStatus::Running => "running",
                JobStatus::Stopping => "stopping",
                JobStatus::Completed => "completed",
                JobStatus::Killed => "killed",
                JobStatus::Failed => "failed",
            })
            .unwrap_or("unknown");
        let text = output
            .chunks
            .iter()
            .map(|chunk| chunk.text.clone())
            .collect::<String>();
        let rendered = format!("status: {status}\noutput:\n{text}");
        Ok(ToolOutput::text(rendered))
    }
}

/// Stops a background job.
pub struct JobKillTool {
    registry: Arc<JobRegistry>,
}

impl JobKillTool {
    /// Bind the tool to a job registry.
    pub fn new(registry: Arc<JobRegistry>) -> Self {
        Self { registry }
    }
}

#[async_trait]
impl Tool for JobKillTool {
    fn name(&self) -> &str {
        "job_kill"
    }

    fn description(&self) -> &str {
        "Stop a background job."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "additionalProperties": false,
            "required": ["job_id"],
            "properties": {
                "job_id": { "type": "string", "description": "Id of the job." }
            }
        })
    }

    async fn execute(
        &self,
        arguments: Value,
        _context: ToolContext,
    ) -> Result<ToolOutput, ToolError> {
        let raw = arguments
            .get("job_id")
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| ToolError::new("job_kill needs a job_id"))?;
        let id: novidia_jobs::JobId = raw
            .parse()
            .map_err(|_| ToolError::new(format!("job id inválido: {raw}")))?;
        self.registry
            .kill(&id)
            .await
            .map_err(|error| ToolError::new(error.to_string()))?;
        Ok(ToolOutput::text(format!("job {raw} encerrado")))
    }
}

/// Blocks until an event happens instead of forcing the model to poll.
///
/// Modes:
/// - `job`: wait for a background job (from `job_start`) to settle.
/// - `file`: wait until a path exists (optionally containing `contains`).
/// - `webhook_open`: register a one-shot local HTTP webhook and return
///   `{id, url}`; pass the URL to the external service.
/// - `webhook_await`: block until that webhook receives a request.
///
/// Every mode is bounded by `timeout_ms` and by turn cancellation. On
/// timeout the tool returns the current state instead of hanging: the
/// model should inspect and change strategy, not re-wait unchanged.
pub struct WaitTool {
    jobs: Arc<JobRegistry>,
    hooks: Arc<Mutex<HashMap<String, Option<oneshot::Receiver<String>>>>>,
    counter: Arc<AtomicU64>,
}

impl WaitTool {
    /// Bind the tool to a job registry.
    pub fn new(jobs: Arc<JobRegistry>) -> Self {
        Self {
            jobs,
            hooks: Arc::new(Mutex::new(HashMap::new())),
            counter: Arc::new(AtomicU64::new(0)),
        }
    }

    async fn wait_job(
        &self,
        arguments: &Value,
        context: &ToolContext,
    ) -> Result<ToolOutput, ToolError> {
        let raw = arguments
            .get("job_id")
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| ToolError::new("wait(job) needs a job_id"))?;
        let id: novidia_jobs::JobId = raw
            .parse()
            .map_err(|_| ToolError::new(format!("job id inválido: {raw}")))?;
        let timeout_ms = timeout_ms(arguments, 300_000);
        tokio::select! {
            biased;
            _ = context.cancellation.cancelled() => {
                Ok(ToolOutput::text(format!(
                    "wait cancelled while waiting for job {raw}; the job keeps running in the background"
                )))
            }
            result = tokio::time::timeout(Duration::from_millis(timeout_ms), self.jobs.wait(&id)) => {
                match result {
                    Ok(Ok(outcome)) => {
                        let output = self.jobs.output(&id, 0).await;
                        let text: String = output.chunks.iter().map(|chunk| chunk.text.clone()).collect();
                        let tail: String = text.chars().rev().take(4_000).collect::<String>().chars().rev().collect();
                        Ok(ToolOutput::text(format!(
                            "job {raw} settled: status={:?} exit_code={:?} detail={:?}\noutput (tail):\n{tail}",
                            outcome.status, outcome.exit_code, outcome.detail
                        )))
                    }
                    Ok(Err(error)) => Err(ToolError::new(error.to_string())),
                    Err(_) => Ok(ToolOutput::text(format!(
                        "timeout after {timeout_ms}ms: job {raw} is still running. Do other work and wait again later, inspect it with job_inspect, or kill it with job_kill — do not poll in a tight loop."
                    ))),
                }
            }
        }
    }

    async fn wait_file(
        &self,
        arguments: &Value,
        context: &ToolContext,
    ) -> Result<ToolOutput, ToolError> {
        let raw_path = arguments
            .get("path")
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| ToolError::new("wait(file) needs a path"))?;
        let path = std::path::PathBuf::from(raw_path);
        let contains = arguments.get("contains").and_then(Value::as_str);
        let timeout_ms = timeout_ms(arguments, 60_000);
        let deadline = tokio::time::Instant::now() + Duration::from_millis(timeout_ms);
        loop {
            if file_ready(&path, contains).await {
                return Ok(ToolOutput::text(format!("file ready: {raw_path}")));
            }
            if tokio::time::Instant::now() >= deadline {
                return Ok(ToolOutput::text(format!(
                    "timeout after {timeout_ms}ms: {raw_path} is not ready yet. Check the producer of the file, wait again after doing other work, or declare the blocker — do not poll in a tight loop."
                )));
            }
            tokio::select! {
                biased;
                _ = context.cancellation.cancelled() => {
                    return Ok(ToolOutput::text(format!("wait cancelled while waiting for {raw_path}")));
                }
                _ = tokio::time::sleep(Duration::from_millis(200)) => {}
            }
        }
    }

    async fn webhook_open(&self) -> Result<ToolOutput, ToolError> {
        let sequence = self.counter.fetch_add(1, Ordering::SeqCst) + 1;
        let id = format!("hook-{sequence}");
        let token = hook_token(sequence);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .map_err(|error| ToolError::new(error.to_string()))?;
        let port = listener
            .local_addr()
            .map_err(|error| ToolError::new(error.to_string()))?
            .port();
        let (sender, receiver) = oneshot::channel::<String>();
        self.hooks
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(id.clone(), Some(receiver));
        let expected = format!("/hook/{id}/{token}");
        let expected_in_task = expected.clone();
        tokio::spawn(async move {
            let expected = expected_in_task;
            let Ok((mut socket, _)) = listener.accept().await else {
                return;
            };
            let mut buffer = vec![0u8; 65_536];
            let read = socket.read(&mut buffer).await.unwrap_or(0);
            buffer.truncate(read);
            let request = String::from_utf8_lossy(&buffer).into_owned();
            let accepted = request.starts_with(&format!("POST {expected}"))
                || request.starts_with(&format!("GET {expected}"))
                || request.starts_with(&format!("PUT {expected}"));
            let response = if accepted {
                "HTTP/1.1 200 OK\r\nContent-Length: 3\r\nConnection: close\r\n\r\nok\n"
            } else {
                "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            };
            let _ = socket.write_all(response.as_bytes()).await;
            if accepted {
                let body = request
                    .split("\r\n\r\n")
                    .nth(1)
                    .unwrap_or("")
                    .to_string();
                let request_line = request.lines().next().unwrap_or("").to_string();
                let _ = sender.send(format!("{request_line}\n{body}"));
            }
        });
        let url = format!("http://127.0.0.1:{port}{expected}");
        Ok(ToolOutput::text(format!(
            "webhook registered\nid: {id}\nurl: {url}\nGive this URL to the external service, then call wait with mode=webhook_await and this id."
        )))
    }

    async fn webhook_await(
        &self,
        arguments: &Value,
        context: &ToolContext,
    ) -> Result<ToolOutput, ToolError> {
        let id = arguments
            .get("id")
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| ToolError::new("wait(webhook_await) needs an id"))?
            .to_string();
        let receiver = {
            let mut hooks = self
                .hooks
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            match hooks.get_mut(&id) {
                Some(slot) => slot.take().ok_or_else(|| {
                    ToolError::new(format!("webhook {id} was already awaited"))
                })?,
                None => {
                    return Err(ToolError::new(format!("unknown webhook id: {id}")));
                }
            }
        };
        let timeout = timeout_ms(arguments, 300_000);
        tokio::select! {
            biased;
            _ = context.cancellation.cancelled() => {
                Ok(ToolOutput::text(format!("wait cancelled while awaiting webhook {id}")))
            }
            result = tokio::time::timeout(Duration::from_millis(timeout), receiver) => {
                match result {
                    Ok(Ok(payload)) => Ok(ToolOutput::text(format!("webhook {id} received:\n{payload}"))),
                    Ok(Err(_)) => Ok(ToolOutput::text(format!("webhook {id} closed without a request"))),
                    Err(_) => Ok(ToolOutput::text(format!(
                        "timeout after {timeout}ms: webhook {id} received nothing yet. Confirm the external service called the URL, then await again after other work — do not block forever."
                    ))),
                }
            }
        }
    }
}

#[async_trait]
impl Tool for WaitTool {
    fn name(&self) -> &str {
        "wait"
    }

    fn description(&self) -> &str {
        "Wait for an event instead of polling. mode=\"job\": block until a background job finishes (job_id from job_start) or timeout_ms elapses. mode=\"file\": block until path exists (and optionally contains text). mode=\"webhook_open\": register a one-shot local webhook and return its id and URL; give the URL to the external service, then call mode=\"webhook_await\" with that id. Always pass timeout_ms. On timeout, inspect the current state and change strategy — do not re-wait on the same unchanged condition in a loop. For long-running commands: job_start, do other work, then wait(mode=\"job\")."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "additionalProperties": false,
            "required": ["mode"],
            "properties": {
                "mode": { "type": "string", "enum": ["job", "file", "webhook_open", "webhook_await"] },
                "job_id": { "type": "string", "description": "Background job id (mode=job)." },
                "path": { "type": "string", "description": "File or directory to wait for (mode=file)." },
                "contains": { "type": "string", "description": "Optional text the file must contain (mode=file)." },
                "id": { "type": "string", "description": "Webhook id returned by webhook_open (mode=webhook_await)." },
                "timeout_ms": { "type": "integer", "minimum": 1, "description": "Maximum time to wait in milliseconds." }
            }
        })
    }

    async fn execute(
        &self,
        arguments: Value,
        context: ToolContext,
    ) -> Result<ToolOutput, ToolError> {
        match arguments.get("mode").and_then(Value::as_str) {
            Some("job") => self.wait_job(&arguments, &context).await,
            Some("file") => self.wait_file(&arguments, &context).await,
            Some("webhook_open") => self.webhook_open().await,
            Some("webhook_await") => self.webhook_await(&arguments, &context).await,
            other => Err(ToolError::new(format!(
                "wait needs mode job|file|webhook_open|webhook_await, got {other:?}"
            ))),
        }
    }
}

fn timeout_ms(arguments: &Value, default: u64) -> u64 {
    arguments
        .get("timeout_ms")
        .and_then(Value::as_u64)
        .filter(|value| *value > 0)
        .unwrap_or(default)
}

async fn file_ready(path: &std::path::Path, contains: Option<&str>) -> bool {
    let Ok(metadata) = tokio::fs::metadata(path).await else {
        return false;
    };
    if contains.is_none() {
        return true;
    }
    if !metadata.is_file() {
        return false;
    }
    let Ok(bytes) = tokio::fs::read(path).await else {
        return false;
    };
    let limit = bytes.len().min(1_000_000);
    String::from_utf8_lossy(&bytes[..limit]).contains(contains.unwrap_or_default())
}

fn hook_token(sequence: u64) -> String {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0)
        .hash(&mut hasher);
    (std::process::id() as u128).hash(&mut hasher);
    sequence.hash(&mut hasher);
    format!("{:016x}", hasher.finish())
}

/// Register the job tools into an agent tool registry.
pub fn register_job_tools(
    registry: &novidia_agent::ToolRegistry,
    jobs: Arc<JobRegistry>,
) -> Result<Vec<String>, novidia_agent::ToolRegistryError> {
    let mut names = Vec::new();
    for tool in [
        Arc::new(JobStartTool::new(Arc::clone(&jobs))) as Arc<dyn Tool>,
        Arc::new(JobInspectTool::new(Arc::clone(&jobs))),
        Arc::new(JobKillTool::new(Arc::clone(&jobs))),
        Arc::new(WaitTool::new(jobs)),
    ] {
        names.push(tool.name().to_string());
        registry.register(tool)?;
    }
    Ok(names)
}
