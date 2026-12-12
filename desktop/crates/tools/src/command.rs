use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use async_trait::async_trait;
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::process::Command;

use crate::context::ToolContext;
use crate::error::{Result, ToolError};
use crate::path::{relative_to_root, resolve_existing};
use crate::tool::{Tool, ToolOutput};

#[derive(Debug, Deserialize)]
struct RunCommandArgs {
    command: String,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    timeout_ms: Option<u64>,
    #[serde(default)]
    workdir: Option<String>,
}

pub struct RunCommandTool;

impl RunCommandTool {
    pub fn new() -> Self {
        Self
    }
}

impl Default for RunCommandTool {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl Tool for RunCommandTool {
    fn name(&self) -> &str {
        "run_command"
    }

    fn description(&self) -> &str {
        "Execute a bash command (`bash -c`) and return its stdout, stderr, exit code, and timeout status."
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "additionalProperties": false,
            "required": ["command"],
            "properties": {
                "command": { "type": "string", "minLength": 1, "description": "The bash command to execute." },
                "description": { "type": "string", "description": "Short active-voice description of the command." },
                "timeout_ms": { "type": "integer", "minimum": 1, "description": "Timeout in milliseconds; bounded by the context limit." },
                "workdir": { "type": "string", "description": "Working directory, relative to the root or absolute inside it." }
            }
        })
    }

    async fn call(&self, args: Value, ctx: &ToolContext) -> Result<ToolOutput> {
        let args: RunCommandArgs = serde_json::from_value(args)
            .map_err(|error| ToolError::InvalidArguments(error.to_string()))?;
        if args.command.trim().is_empty() {
            return Err(ToolError::InvalidArguments(
                "invalid command: expected a non-empty string".into(),
            ));
        }
        let timeout_ms = args
            .timeout_ms
            .unwrap_or(ctx.limits().default_command_timeout_ms)
            .min(ctx.limits().max_command_timeout_ms);
        if timeout_ms == 0 {
            return Err(ToolError::InvalidArguments(
                "invalid timeout_ms: expected a positive number".into(),
            ));
        }
        let workdir = match args.workdir.as_deref() {
            Some(path) => {
                let resolved =
                    resolve_existing(Path::new(path), ctx.root(), ctx.allows_outside_root())
                        .await?;
                if !tokio::fs::metadata(&resolved)
                    .await
                    .map_err(|source| crate::error::io_error(&resolved, source))?
                    .is_dir()
                {
                    return Err(ToolError::InvalidArguments(format!(
                        "not a directory: {}",
                        resolved.display()
                    )));
                }
                resolved
            }
            None => ctx.root().to_path_buf(),
        };
        ctx.approve_with_args(
            self.name(),
            "command",
            Some(&workdir),
            &format!("Run command: {}", args.command),
            false,
            Some(json!({
                "command": args.command,
                "description": args.description,
                "workdir": relative_to_root(&workdir, ctx.root()),
                "timeout_ms": timeout_ms,
            })),
        )
        .await?;

        let mut child = Command::new("bash")
            .arg("-c")
            .arg(&args.command)
            .current_dir(&workdir)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .map_err(|error| ToolError::CommandStart(error.to_string()))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| ToolError::CommandStart("stdout pipe was not created".into()))?;
        let stderr = child
            .stderr
            .take()
            .ok_or_else(|| ToolError::CommandStart("stderr pipe was not created".into()))?;
        let stdout_task = tokio::spawn(read_tail(stdout, ctx.limits().max_output_bytes));
        let stderr_task = tokio::spawn(read_tail(stderr, ctx.limits().max_output_bytes));

        let status =
            match tokio::time::timeout(Duration::from_millis(timeout_ms), child.wait()).await {
                Ok(result) => result.map_err(|error| ToolError::CommandStart(error.to_string()))?,
                Err(_) => {
                    let _ = child.start_kill();
                    let _ = child.wait().await;
                    let _ = stdout_task.await;
                    let _ = stderr_task.await;
                    return Err(ToolError::CommandTimeout { timeout_ms });
                }
            };
        let stdout_result = stdout_task
            .await
            .map_err(|error| ToolError::CommandStart(error.to_string()))?;
        let stderr_result = stderr_task
            .await
            .map_err(|error| ToolError::CommandStart(error.to_string()))?;
        let (stdout_bytes, stdout_truncated) =
            stdout_result.map_err(|error| ToolError::CommandStart(error.to_string()))?;
        let (stderr_bytes, stderr_truncated) =
            stderr_result.map_err(|error| ToolError::CommandStart(error.to_string()))?;
        let stdout_text = String::from_utf8_lossy(&stdout_bytes).into_owned();
        let stderr_text = String::from_utf8_lossy(&stderr_bytes).into_owned();
        let exit_code = status.code();
        let mut content = stdout_text.clone();
        if !stderr_text.is_empty() {
            if !content.is_empty() && !content.ends_with('\n') {
                content.push('\n');
            }
            content.push_str("[stderr]\n");
            content.push_str(&stderr_text);
        }
        if content.trim().is_empty() {
            content = match exit_code {
                Some(0) => "(Command succeeded with no output.)".to_owned(),
                None => String::new(),
                Some(code) => format!("(Command exited with code {code} and no output.)"),
            };
        } else {
            if stdout_truncated || stderr_truncated {
                content.push_str("\n[output truncated]");
            }
            if let Some(code) = exit_code {
                content.push_str(&format!("\n[exit code: {code}]"));
            }
        }
        let signal = status_signal(&status);
        if let Some(number) = &signal {
            content.push_str(&format!("\n[command terminated by signal: {number}]"));
        }
        let rtk_enabled = ctx.rtk().is_enabled() && signal.is_none();
        let (final_content, rtk_json) = if rtk_enabled {
            let compressed =
                crate::rtk::compress_command_output(&args.command, exit_code, &content);
            let saved_percent = compressed.saved_percent();
            let estimated_tokens_saved = compressed.estimated_tokens_saved();
            ctx.rtk().record(
                compressed.category,
                compressed.original_chars,
                compressed.compressed_chars,
                true,
            );
            (
                compressed.text,
                json!({
                    "enabled": true,
                    "category": compressed.category,
                    "originalChars": compressed.original_chars,
                    "compressedChars": compressed.compressed_chars,
                    "savedPercent": saved_percent,
                    "estimatedTokensSaved": estimated_tokens_saved,
                }),
            )
        } else {
            let chars = content.chars().count();
            let category = crate::rtk::classify_command(&args.command);
            ctx.rtk().record(category, chars, chars, false);
            (
                content,
                json!({
                    "enabled": false,
                    "category": category,
                    "originalChars": chars,
                    "compressedChars": chars,
                    "savedPercent": 0,
                    "estimatedTokensSaved": 0,
                }),
            )
        };
        Ok(ToolOutput::new(
            json!({
                "cwd": relative_to_root(&workdir, ctx.root()),
                "exitCode": exit_code,
                "signal": signal,
                "timedOut": false,
                "timeoutMs": timeout_ms,
                "description": args.description,
                "stdout": { "text": stdout_text, "truncated": stdout_truncated },
                "stderr": { "text": stderr_text, "truncated": stderr_truncated },
                "rtk": rtk_json,
            }),
            final_content,
        ))
    }
}

async fn read_tail<R>(mut reader: R, limit: usize) -> std::io::Result<(Vec<u8>, bool)>
where
    R: AsyncRead + Unpin,
{
    let mut retained = Vec::new();
    let mut buffer = [0u8; 8192];
    let mut truncated = false;
    loop {
        let count = reader.read(&mut buffer).await?;
        if count == 0 {
            break;
        }
        retained.extend_from_slice(&buffer[..count]);
        if retained.len() > limit {
            let excess = retained.len() - limit;
            retained.drain(..excess);
            truncated = true;
        }
    }
    Ok((retained, truncated))
}

fn status_signal(status: &std::process::ExitStatus) -> Option<String> {
    use std::os::unix::process::ExitStatusExt;
    status.signal().map(|signal| signal.to_string())
}
