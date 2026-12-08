//! Model facing tools for the background jobs registry.
//!
//! The synchronous `run_command` tool blocks the agent until the command
//! finishes. The job tools expose the same capability in the background: the
//! agent starts a job, keeps working and later inspects or kills it.

use std::sync::Arc;

use async_trait::async_trait;
use novidia_agent::tool::{Tool, ToolContext, ToolError, ToolOutput};
use novidia_jobs::{JobRegistry, JobSpec, JobStatus};
use serde_json::{Value, json};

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
        "Start a command in the background and return its job id."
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

/// Register the job tools into an agent tool registry.
pub fn register_job_tools(
    registry: &novidia_agent::ToolRegistry,
    jobs: Arc<JobRegistry>,
) -> Result<Vec<String>, novidia_agent::ToolRegistryError> {
    let mut names = Vec::new();
    for tool in [
        Arc::new(JobStartTool::new(Arc::clone(&jobs))) as Arc<dyn Tool>,
        Arc::new(JobInspectTool::new(Arc::clone(&jobs))),
        Arc::new(JobKillTool::new(jobs)),
    ] {
        names.push(tool.name().to_string());
        registry.register(tool)?;
    }
    Ok(names)
}
