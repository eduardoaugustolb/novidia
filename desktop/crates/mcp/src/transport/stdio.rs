//! Stdio transport: run a server as a child process and speak JSON-RPC over
//! its standard input and output.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use async_trait::async_trait;
use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStderr, ChildStdin, ChildStdout, Command};
use tokio::sync::{Mutex, Notify};

use crate::error::{McpError, McpResult};
use crate::transport::McpTransport;

/// Framing used on the standard input and output pipes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum StdioFraming {
    /// One JSON-RPC message per line (the MCP default).
    #[default]
    Lines,
    /// LSP-style framing: `Content-Length` header followed by the payload.
    ContentLength,
}

impl StdioFraming {
    /// Parse the framing name used in configuration files.
    pub fn parse(value: &str) -> McpResult<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "lines" | "line" | "jsonl" | "ndjson" => Ok(StdioFraming::Lines),
            "content-length" | "content_length" | "contentlength" | "lsp" => {
                Ok(StdioFraming::ContentLength)
            }
            other => Err(McpError::Config(format!(
                "unknown stdio framing {other:?}; expected `lines` or `content-length`"
            ))),
        }
    }
}

/// Configuration of a stdio server.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StdioConfig {
    /// Executable that starts the server.
    pub command: String,
    /// Arguments passed to the executable, without shell interpolation.
    pub args: Vec<String>,
    /// Extra environment variables merged on top of the ambient environment.
    pub env: BTreeMap<String, String>,
    /// Working directory of the child process.
    pub cwd: Option<PathBuf>,
    /// Framing of the JSON-RPC stream.
    pub framing: StdioFraming,
}

struct StdioInner {
    config: StdioConfig,
    child: Mutex<Option<Child>>,
    stdin: Mutex<Option<ChildStdin>>,
    stdout: Mutex<Option<BufReader<ChildStdout>>>,
    closed: AtomicBool,
    close_notify: Notify,
}

/// A server process spoken to over stdin and stdout.
pub struct StdioTransport {
    inner: Arc<StdioInner>,
}

impl StdioTransport {
    /// Create a transport for the given server configuration.
    pub fn new(config: StdioConfig) -> Self {
        StdioTransport {
            inner: Arc::new(StdioInner {
                config,
                child: Mutex::new(None),
                stdin: Mutex::new(None),
                stdout: Mutex::new(None),
                closed: AtomicBool::new(false),
                close_notify: Notify::new(),
            }),
        }
    }

    /// Whether the transport has been closed.
    pub fn is_closed(&self) -> bool {
        self.inner.closed.load(Ordering::Relaxed)
    }

    async fn spawn(&self) -> McpResult<()> {
        if self.inner.config.command.is_empty() {
            return Err(McpError::Config(
                "stdio transport requires a command".to_string(),
            ));
        }
        let mut command = Command::new(&self.inner.config.command);
        command
            .args(&self.inner.config.args)
            .envs(&self.inner.config.env)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        if let Some(cwd) = &self.inner.config.cwd {
            command.current_dir(cwd);
        }
        let mut child = command.spawn().map_err(|error| {
            McpError::Io(format!(
                "could not start MCP server `{}`: {error}",
                self.inner.config.command
            ))
        })?;
        let stdin = child.stdin.take();
        let stdout = child.stdout.take();
        let stderr = child.stderr.take();
        if let Some(stderr) = stderr {
            spawn_stderr_pump(stderr);
        }
        *self.inner.child.lock().await = Some(child);
        *self.inner.stdin.lock().await = stdin;
        *self.inner.stdout.lock().await = stdout.map(BufReader::new);
        Ok(())
    }

    async fn read_message(&self) -> McpResult<Option<Value>> {
        loop {
            let mut guard = self.inner.stdout.lock().await;
            let Some(reader) = guard.as_mut() else {
                return Ok(None);
            };
            match self.inner.config.framing {
                StdioFraming::Lines => {
                    let mut line = String::new();
                    let read = reader.read_line(&mut line).await.map_err(|error| {
                        McpError::Io(format!("could not read from MCP server: {error}"))
                    })?;
                    if read == 0 {
                        drop(guard);
                        self.mark_closed();
                        return Ok(None);
                    }
                    let trimmed = line.trim();
                    if trimmed.is_empty() {
                        continue;
                    }
                    return serde_json::from_str::<Value>(trimmed)
                        .map(Some)
                        .map_err(|error| {
                            McpError::Protocol(format!(
                                "MCP server wrote a line that is not valid JSON: {error}"
                            ))
                        });
                }
                StdioFraming::ContentLength => {
                    let length = match read_content_length(reader).await? {
                        Some(length) => length,
                        None => {
                            drop(guard);
                            self.mark_closed();
                            return Ok(None);
                        }
                    };
                    let mut payload = vec![0_u8; length];
                    reader.read_exact(&mut payload).await.map_err(|error| {
                        McpError::Io(format!("could not read the MCP server payload: {error}"))
                    })?;
                    let text = String::from_utf8(payload).map_err(|error| {
                        McpError::Protocol(format!(
                            "MCP server payload is not valid UTF-8: {error}"
                        ))
                    })?;
                    return serde_json::from_str::<Value>(text.trim())
                        .map(Some)
                        .map_err(|error| {
                            McpError::Protocol(format!(
                                "MCP server wrote a payload that is not valid JSON: {error}"
                            ))
                        });
                }
            }
        }
    }

    fn mark_closed(&self) {
        self.inner.closed.store(true, Ordering::Relaxed);
        self.inner.close_notify.notify_waiters();
    }
}

#[async_trait]
impl McpTransport for StdioTransport {
    async fn connect(&self) -> McpResult<()> {
        if self.inner.child.lock().await.is_some() {
            return Ok(());
        }
        self.spawn().await
    }

    async fn send(&self, message: &Value) -> McpResult<()> {
        if self.is_closed() {
            return Err(McpError::Closed(
                "the MCP server process is no longer running".to_string(),
            ));
        }
        let payload = serde_json::to_string(message)
            .map_err(|error| McpError::Serialization(error.to_string()))?;
        let mut guard = self.inner.stdin.lock().await;
        let Some(stdin) = guard.as_mut() else {
            return Err(McpError::Closed(
                "the MCP server process is no longer running".to_string(),
            ));
        };
        let framed = match self.inner.config.framing {
            StdioFraming::Lines => format!("{payload}\n"),
            StdioFraming::ContentLength => {
                format!("Content-Length: {}\r\n\r\n{payload}", payload.len())
            }
        };
        stdin
            .write_all(framed.as_bytes())
            .await
            .map_err(|error| McpError::Io(format!("could not write to MCP server: {error}")))?;
        stdin
            .flush()
            .await
            .map_err(|error| McpError::Io(format!("could not flush MCP server: {error}")))?;
        Ok(())
    }

    async fn recv(&self) -> McpResult<Option<Value>> {
        self.read_message().await
    }

    async fn close(&self) -> McpResult<()> {
        self.mark_closed();
        self.inner.stdin.lock().await.take();
        let mut child = self.inner.child.lock().await;
        if let Some(mut child) = child.take() {
            let _ = child.start_kill();
            let _ = child.wait().await;
        }
        self.inner.stdout.lock().await.take();
        Ok(())
    }

    fn description(&self) -> String {
        format!(
            "stdio({} {})",
            self.inner.config.command,
            self.inner.config.args.join(" ")
        )
    }
}

async fn read_content_length(reader: &mut BufReader<ChildStdout>) -> McpResult<Option<usize>> {
    let mut length: Option<usize> = None;
    loop {
        let mut line = Vec::new();
        let read = reader
            .read_until(b'\n', &mut line)
            .await
            .map_err(|error| McpError::Io(format!("could not read from MCP server: {error}")))?;
        if read == 0 {
            return Ok(None);
        }
        let text = String::from_utf8_lossy(&line);
        let trimmed = text.trim();
        if trimmed.is_empty() {
            break;
        }
        if let Some((name, value)) = trimmed.split_once(':')
            && name.trim().eq_ignore_ascii_case("content-length")
        {
            length = value.trim().parse::<usize>().ok();
            if length.is_none() {
                return Err(McpError::Protocol(format!(
                    "MCP server wrote an invalid Content-Length: {trimmed}"
                )));
            }
        }
    }
    match length {
        Some(length) => Ok(Some(length)),
        None => Err(McpError::Protocol(
            "MCP server wrote a message without a Content-Length header".to_string(),
        )),
    }
}

fn spawn_stderr_pump(stderr: ChildStderr) {
    tokio::spawn(async move {
        let mut lines = BufReader::new(stderr).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            tracing::debug!(target: "novidia_mcp::stdio", "server stderr: {line}");
        }
    });
}
