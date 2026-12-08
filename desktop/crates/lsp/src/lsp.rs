use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use lsp_types::{
    ClientCapabilities, DidChangeTextDocumentParams, DidCloseTextDocumentParams,
    DidOpenTextDocumentParams, GotoDefinitionResponse, Hover, InitializeParams, Location,
    MarkupContent, Position, PublishDiagnosticsParams, TextDocumentContentChangeEvent,
    TextDocumentItem, Url, WorkspaceFolder,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use thiserror::Error;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, Command};
use tokio::sync::{Mutex, broadcast, mpsc, oneshot};
use tokio::task::JoinHandle;
use tokio::time::Instant;

const MAX_MESSAGE_BYTES: usize = 16 * 1024 * 1024;

#[derive(Debug, Error)]
pub enum LspError {
    #[error("failed to start language server: {0}")]
    Spawn(#[source] std::io::Error),
    #[error("language server I/O failed: {0}")]
    Io(#[source] std::io::Error),
    #[error("language server returned an invalid JSON-RPC message: {0}")]
    Protocol(String),
    #[error("language server request failed: {method} ({code}): {message}")]
    Server {
        method: String,
        code: i64,
        message: String,
    },
    #[error("language server request timed out")]
    Timeout,
    #[error("language server exited: {0}")]
    Exited(String),
    #[error("invalid language server configuration: {0}")]
    Configuration(String),
    #[error("no language server is registered for {0}")]
    ServerNotFound(String),
    #[error(transparent)]
    Yaml(#[from] serde_yaml::Error),
}

type Pending = Arc<Mutex<HashMap<i64, oneshot::Sender<Result<Value, LspError>>>>>;

#[derive(Clone)]
struct Inner {
    stdin: Arc<Mutex<ChildStdin>>,
    next_id: Arc<Mutex<i64>>,
    pending: Pending,
    diagnostics: broadcast::Sender<PublishDiagnosticsParams>,
    capabilities: Arc<Mutex<Option<lsp_types::ServerCapabilities>>>,
    child: Arc<Mutex<Option<Child>>>,
    stderr_task: Arc<JoinHandle<()>>,
    reader_task: Arc<JoinHandle<()>>,
}

#[derive(Clone)]
pub struct LspClient {
    inner: Inner,
}

#[derive(Clone, Debug)]
pub struct LspClientOptions {
    pub request_timeout: Duration,
    pub initialization_options: Option<Value>,
}

impl Default for LspClientOptions {
    fn default() -> Self {
        Self {
            request_timeout: Duration::from_secs(30),
            initialization_options: None,
        }
    }
}

impl LspClient {
    pub async fn start(
        command: impl AsRef<str>,
        args: &[String],
        root: &Path,
        options: LspClientOptions,
    ) -> Result<Self, LspError> {
        let mut child = Command::new(command.as_ref())
            .args(args)
            .current_dir(root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .map_err(LspError::Spawn)?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| LspError::Protocol("server stdin is unavailable".into()))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| LspError::Protocol("server stdout is unavailable".into()))?;
        let stderr = child
            .stderr
            .take()
            .ok_or_else(|| LspError::Protocol("server stderr is unavailable".into()))?;
        let (diagnostics, _) = broadcast::channel(256);
        let inner = Inner {
            stdin: Arc::new(Mutex::new(stdin)),
            next_id: Arc::new(Mutex::new(1)),
            pending: Arc::new(Mutex::new(HashMap::new())),
            diagnostics,
            capabilities: Arc::new(Mutex::new(None)),
            child: Arc::new(Mutex::new(Some(child))),
            stderr_task: Arc::new(tokio::spawn(capture_stderr(stderr))),
            reader_task: Arc::new(tokio::spawn(async {})),
        };
        let reader_inner = inner.clone();
        let reader_task = tokio::spawn(read_loop(reader_inner, stdout));
        let inner = Inner {
            reader_task: Arc::new(reader_task),
            ..inner
        };
        let client = Self { inner };
        if let Err(error) = client.initialize(root, options).await {
            if let Some(mut child) = client.inner.child.lock().await.take() {
                let _ = child.start_kill();
                let _ = child.wait().await;
            }
            client.inner.reader_task.abort();
            client.inner.stderr_task.abort();
            return Err(error);
        }
        Ok(client)
    }

    #[allow(deprecated)]
    async fn initialize(&self, root: &Path, options: LspClientOptions) -> Result<(), LspError> {
        let root_uri = Url::from_file_path(root).map_err(|_| {
            LspError::Configuration("workspace root is not a valid file path".into())
        })?;
        let params = InitializeParams {
            process_id: Some(std::process::id()),
            root_uri: Some(root_uri.clone()),
            capabilities: ClientCapabilities::default(),
            workspace_folders: Some(vec![WorkspaceFolder {
                uri: root_uri,
                name: root
                    .file_name()
                    .and_then(|v| v.to_str())
                    .unwrap_or("workspace")
                    .to_owned(),
            }]),
            client_info: Some(lsp_types::ClientInfo {
                name: "novidia-harness".into(),
                version: Some(env!("CARGO_PKG_VERSION").into()),
            }),
            locale: Some("pt-BR".into()),
            initialization_options: options.initialization_options,
            ..InitializeParams::default()
        };
        let result = self
            .request_with_timeout(
                "initialize",
                serde_json::to_value(params).unwrap_or(Value::Null),
                options.request_timeout,
            )
            .await?;
        let capabilities: lsp_types::ServerCapabilities =
            serde_json::from_value(result.get("capabilities").cloned().unwrap_or(Value::Null))
                .map_err(|error| {
                    LspError::Protocol(format!("invalid initialize capabilities: {error}"))
                })?;
        *self.inner.capabilities.lock().await = Some(capabilities);
        self.notify("initialized", json!({})).await
    }

    pub fn subscribe_diagnostics(&self) -> broadcast::Receiver<PublishDiagnosticsParams> {
        self.inner.diagnostics.subscribe()
    }

    pub async fn capabilities(&self) -> Option<lsp_types::ServerCapabilities> {
        self.inner.capabilities.lock().await.clone()
    }

    pub async fn did_open(
        &self,
        path: &Path,
        language_id: &str,
        text: String,
    ) -> Result<(), LspError> {
        let uri = file_uri(path)?;
        self.notify(
            "textDocument/didOpen",
            serde_json::to_value(DidOpenTextDocumentParams {
                text_document: TextDocumentItem {
                    uri,
                    language_id: language_id.to_owned(),
                    version: 1,
                    text,
                },
            })
            .unwrap_or(Value::Null),
        )
        .await
    }

    pub async fn did_change(
        &self,
        path: &Path,
        text: String,
        version: i32,
    ) -> Result<(), LspError> {
        let uri = file_uri(path)?;
        self.notify(
            "textDocument/didChange",
            serde_json::to_value(DidChangeTextDocumentParams {
                text_document: lsp_types::VersionedTextDocumentIdentifier { uri, version },
                content_changes: vec![TextDocumentContentChangeEvent {
                    range: None,
                    range_length: None,
                    text,
                }],
            })
            .unwrap_or(Value::Null),
        )
        .await
    }

    pub async fn did_close(&self, path: &Path) -> Result<(), LspError> {
        let uri = file_uri(path)?;
        self.notify(
            "textDocument/didClose",
            serde_json::to_value(DidCloseTextDocumentParams {
                text_document: lsp_types::TextDocumentIdentifier { uri },
            })
            .unwrap_or(Value::Null),
        )
        .await
    }

    pub async fn hover(&self, path: &Path, position: Position) -> Result<Option<Hover>, LspError> {
        let uri = file_uri(path)?;
        let result = self
            .request(
                "textDocument/hover",
                json!({"textDocument": {"uri": uri}, "position": position}),
            )
            .await?;
        serde_json::from_value(result)
            .map_err(|error| LspError::Protocol(format!("invalid hover response: {error}")))
    }

    pub async fn definition(
        &self,
        path: &Path,
        position: Position,
    ) -> Result<GotoDefinitionResponse, LspError> {
        let uri = file_uri(path)?;
        let result = self
            .request(
                "textDocument/definition",
                json!({"textDocument": {"uri": uri}, "position": position}),
            )
            .await?;
        serde_json::from_value(result)
            .map_err(|error| LspError::Protocol(format!("invalid definition response: {error}")))
    }

    pub async fn completion(
        &self,
        path: &Path,
        position: Position,
    ) -> Result<lsp_types::CompletionResponse, LspError> {
        let uri = file_uri(path)?;
        let result = self
            .request(
                "textDocument/completion",
                json!({"textDocument": {"uri": uri}, "position": position}),
            )
            .await?;
        serde_json::from_value(result)
            .map_err(|error| LspError::Protocol(format!("invalid completion response: {error}")))
    }

    pub async fn request_diagnostics(&self, path: &Path) -> Result<Value, LspError> {
        let uri = file_uri(path)?;
        self.request(
            "textDocument/diagnostic",
            json!({"textDocument": {"uri": uri}}),
        )
        .await
    }

    pub async fn notify(&self, method: &str, params: Value) -> Result<(), LspError> {
        let message = json!({"jsonrpc": "2.0", "method": method, "params": params});
        let mut stdin = self.inner.stdin.lock().await;
        write_message(&mut stdin, &message).await
    }

    pub async fn request(&self, method: &str, params: Value) -> Result<Value, LspError> {
        self.request_with_timeout(method, params, Duration::from_secs(30))
            .await
    }

    async fn request_with_timeout(
        &self,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> Result<Value, LspError> {
        let id = {
            let mut next = self.inner.next_id.lock().await;
            let id = *next;
            *next += 1;
            id
        };
        let (sender, receiver) = oneshot::channel();
        self.inner.pending.lock().await.insert(id, sender);
        let message = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        let write_result = {
            let mut stdin = self.inner.stdin.lock().await;
            write_message(&mut stdin, &message).await
        };
        if let Err(error) = write_result {
            self.inner.pending.lock().await.remove(&id);
            return Err(error);
        }
        match tokio::time::timeout(timeout, receiver).await {
            Ok(Ok(result)) => result,
            Ok(Err(_)) => Err(LspError::Exited("response channel closed".into())),
            Err(_) => {
                self.inner.pending.lock().await.remove(&id);
                Err(LspError::Timeout)
            }
        }
    }

    pub async fn watch_files(
        &self,
        paths: Vec<PathBuf>,
        language_id: String,
        interval: Duration,
        on_change: Arc<dyn Fn(PathBuf, String) + Send + Sync>,
    ) -> Result<WatchHandle, LspError> {
        let watch = FileWatcher::new(self.clone(), paths, language_id, interval, on_change);
        Ok(watch.start())
    }

    pub async fn shutdown(&self) -> Result<(), LspError> {
        let _ = self.request("shutdown", Value::Null).await;
        let _ = self.notify("exit", Value::Null).await;
        if let Some(mut child) = self.inner.child.lock().await.take() {
            let _ = tokio::time::timeout(Duration::from_secs(2), child.wait()).await;
            let _ = child.start_kill();
        }
        self.inner.stderr_task.abort();
        self.inner.reader_task.abort();
        Ok(())
    }
}

pub struct WatchHandle {
    task: JoinHandle<()>,
    stop: mpsc::Sender<()>,
}

impl WatchHandle {
    pub async fn stop(self) {
        drop(self.stop.send(()));
        self.task.abort();
        let _ = self.task.await;
    }
}

struct FileWatcher {
    client: LspClient,
    paths: Vec<PathBuf>,
    language_id: String,
    interval: Duration,
    on_change: Arc<dyn Fn(PathBuf, String) + Send + Sync>,
    state: HashMap<PathBuf, (u64, u64, i32)>,
}

impl FileWatcher {
    fn new(
        client: LspClient,
        paths: Vec<PathBuf>,
        language_id: String,
        interval: Duration,
        on_change: Arc<dyn Fn(PathBuf, String) + Send + Sync>,
    ) -> Self {
        Self {
            client,
            paths,
            language_id,
            interval,
            on_change,
            state: HashMap::new(),
        }
    }

    fn start(mut self) -> WatchHandle {
        let (stop, mut rx) = mpsc::channel(1);
        let task = tokio::spawn(async move {
            let mut ticker = tokio::time::interval(self.interval);
            loop {
                tokio::select! {
                    _ = ticker.tick() => {
                        for path in &self.paths {
                            let Ok(metadata) = tokio::fs::metadata(path).await else { continue };
                            let stamp = (metadata.len(), metadata.modified().ok().and_then(|v| v.duration_since(std::time::UNIX_EPOCH).ok()).map(|v| v.as_nanos() as u64).unwrap_or(0));
                            let previous = self.state.get(path).copied();
                            if previous.is_some_and(|old| old.0 == stamp.0 && old.1 == stamp.1) { continue; }
                            let version = previous.map(|old| old.2.saturating_add(1)).unwrap_or(1);
                            self.state.insert(path.clone(), (stamp.0, stamp.1, version));
                            if let Ok(text) = tokio::fs::read_to_string(path).await {
                                let sent = if previous.is_none() {
                                    self.client.did_open(path, &self.language_id, text.clone()).await.is_ok()
                                } else {
                                    self.client.did_change(path, text.clone(), version).await.is_ok()
                                };
                                if sent {
                                    (self.on_change)(path.clone(), text);
                                }
                            }
                        }
                    }
                    _ = rx.recv() => break,
                }
            }
        });
        WatchHandle { task, stop }
    }
}

async fn read_loop(inner: Inner, stdout: tokio::process::ChildStdout) {
    let mut reader = BufReader::new(stdout);
    loop {
        let message = match read_message(&mut reader).await {
            Ok(message) => message,
            Err(error) => {
                tracing::warn!(target: "novidia-lsp", "language server reader stopped: {error}");
                break;
            }
        };
        if let Some(id) = message.get("id").and_then(Value::as_i64) {
            let sender = inner.pending.lock().await.remove(&id);
            let Some(sender) = sender else { continue };
            let result = if let Some(error) = message.get("error") {
                Err(LspError::Server {
                    method: String::new(),
                    code: error.get("code").and_then(Value::as_i64).unwrap_or(0),
                    message: error
                        .get("message")
                        .and_then(Value::as_str)
                        .unwrap_or("unknown error")
                        .to_owned(),
                })
            } else {
                Ok(message.get("result").cloned().unwrap_or(Value::Null))
            };
            let _ = sender.send(result);
            continue;
        }
        if message.get("method").and_then(Value::as_str) == Some("textDocument/publishDiagnostics")
        {
            if let Some(params) = message.get("params") {
                match serde_json::from_value::<PublishDiagnosticsParams>(params.clone()) {
                    Ok(params) => {
                        let _ = inner.diagnostics.send(params);
                    }
                    Err(error) => {
                        tracing::warn!(target: "novidia-lsp", "invalid publishDiagnostics payload: {error}")
                    }
                }
            }
        }
    }
    let mut pending = inner.pending.lock().await;
    for (_, sender) in pending.drain() {
        let _ = sender.send(Err(LspError::Exited(
            "language server reader stopped".into(),
        )));
    }
}

async fn capture_stderr(stderr: tokio::process::ChildStderr) {
    let mut lines = tokio::io::BufReader::new(stderr).lines();
    while let Ok(Some(line)) = lines.next_line().await {
        tracing::warn!(target: "novidia-lsp", "language server stderr: {line}");
    }
}

async fn write_message(writer: &mut ChildStdin, message: &Value) -> Result<(), LspError> {
    let body =
        serde_json::to_vec(message).map_err(|error| LspError::Protocol(error.to_string()))?;
    if body.len() > MAX_MESSAGE_BYTES {
        return Err(LspError::Protocol(
            "JSON-RPC message exceeds size limit".into(),
        ));
    }
    let frame = format!("Content-Length: {}\r\n\r\n", body.len());
    writer
        .write_all(frame.as_bytes())
        .await
        .map_err(LspError::Io)?;
    writer.write_all(&body).await.map_err(LspError::Io)?;
    writer.flush().await.map_err(LspError::Io)
}

async fn read_message<R: AsyncRead + Unpin>(reader: &mut BufReader<R>) -> Result<Value, LspError> {
    let mut length = None;
    loop {
        let mut line = String::new();
        let count = reader.read_line(&mut line).await.map_err(LspError::Io)?;
        if count == 0 {
            return Err(LspError::Exited("server closed stdout".into()));
        }
        let line = line.trim_end_matches(['\r', '\n']);
        if line.is_empty() {
            break;
        }
        if let Some(value) = line.strip_prefix("Content-Length:") {
            length = value.trim().parse::<usize>().ok();
        }
    }
    let length =
        length.ok_or_else(|| LspError::Protocol("missing Content-Length header".into()))?;
    if length > MAX_MESSAGE_BYTES {
        return Err(LspError::Protocol(
            "JSON-RPC message exceeds size limit".into(),
        ));
    }
    let mut body = vec![0_u8; length];
    reader.read_exact(&mut body).await.map_err(LspError::Io)?;
    serde_json::from_slice(&body).map_err(|error| LspError::Protocol(error.to_string()))
}

fn file_uri(path: &Path) -> Result<Url, LspError> {
    Url::from_file_path(path)
        .map_err(|_| LspError::Configuration("document path is not a valid file URI".into()))
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct LspServerConfig {
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub languages: Vec<String>,
    #[serde(default)]
    pub extensions: Vec<String>,
    #[serde(default = "default_watch_interval")]
    pub watch_interval_ms: u64,
}

fn default_watch_interval() -> u64 {
    500
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
pub struct LspManagerConfig {
    #[serde(default)]
    pub servers: HashMap<String, LspServerConfig>,
}

#[derive(Clone)]
pub struct LspManager {
    config: LspManagerConfig,
    clients: Arc<Mutex<HashMap<String, LspClient>>>,
    diagnostics: broadcast::Sender<PublishDiagnosticsParams>,
}

impl LspManager {
    pub fn new(config: LspManagerConfig) -> Self {
        let (diagnostics, _) = broadcast::channel(512);
        Self {
            config,
            clients: Arc::new(Mutex::new(HashMap::new())),
            diagnostics,
        }
    }

    pub fn from_yaml(yaml: &str) -> Result<Self, LspError> {
        Ok(Self::new(serde_yaml::from_str(yaml)?))
    }

    pub fn subscribe_diagnostics(&self) -> broadcast::Receiver<PublishDiagnosticsParams> {
        self.diagnostics.subscribe()
    }

    pub fn detect_installed_servers(&self) -> HashMap<String, PathBuf> {
        let candidates = [
            "rust-analyzer",
            "pyright",
            "typescript-language-server",
            "gopls",
        ];
        candidates
            .into_iter()
            .filter_map(|name| find_in_path(name).map(|path| (name.to_owned(), path)))
            .collect()
    }

    pub async fn start_language(&self, language: &str, root: &Path) -> Result<LspClient, LspError> {
        let config = self
            .config
            .servers
            .iter()
            .find(|(name, server)| {
                name.as_str() == language
                    || server
                        .languages
                        .iter()
                        .any(|candidate| candidate.eq_ignore_ascii_case(language))
            })
            .map(|(_, server)| server)
            .ok_or_else(|| LspError::ServerNotFound(language.to_owned()))?;
        let client = LspClient::start(
            &config.command,
            &config.args,
            root,
            LspClientOptions::default(),
        )
        .await?;
        let mut receiver = client.subscribe_diagnostics();
        let sender = self.diagnostics.clone();
        tokio::spawn(async move {
            while let Ok(diagnostics) = receiver.recv().await {
                let _ = sender.send(diagnostics);
            }
        });
        self.clients
            .lock()
            .await
            .insert(language.to_owned(), client.clone());
        Ok(client)
    }

    pub async fn stop_language(&self, language: &str) -> Result<(), LspError> {
        if let Some(client) = self.clients.lock().await.remove(language) {
            client.shutdown().await?;
        }
        Ok(())
    }

    pub async fn stop_all(&self) {
        let clients: Vec<LspClient> = self.clients.lock().await.values().cloned().collect();
        for client in clients {
            let _ = client.shutdown().await;
        }
        self.clients.lock().await.clear();
    }

    pub fn server_for_extension(&self, extension: &str) -> Option<&LspServerConfig> {
        let extension = extension.trim_start_matches('.').to_ascii_lowercase();
        self.config.servers.values().find(|server| {
            server.extensions.iter().any(|candidate| {
                candidate
                    .trim_start_matches('.')
                    .eq_ignore_ascii_case(&extension)
            })
        })
    }
}

fn find_in_path(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path).find_map(|directory| {
        let candidate = directory.join(name);
        candidate.is_file().then_some(candidate)
    })
}

#[allow(dead_code)]
fn _assert_types(_: Location, _: MarkupContent, _: Instant, _: HashSet<String>) {}
