//! The MCP client: protocol operations on top of an [`McpTransport`].

use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};
use tokio::sync::{Mutex, RwLock, oneshot, watch};

use crate::error::{McpError, McpResult};
use crate::jsonrpc::{
    ErrorPayload, IncomingMessage, Notification, Request, RequestId, RequestIdGenerator, Response,
};
use crate::transport::McpTransport;
use crate::types::{
    CallToolResult, ClientCapabilities, CompleteResult, CompletionArgument, CompletionReference,
    GetPromptResult, Implementation, InitializeResult, ListPromptsResult,
    ListResourceTemplatesResult, ListResourcesResult, ListRootsResult, ListToolsResult,
    MessageRole, PROTOCOL_VERSION, Prompt, PromptMessage, ReadResourceResult, Resource,
    ResourceTemplate, Root, RootsCapability, SUPPORTED_PROTOCOL_VERSIONS, SamplingRequest,
    SamplingResponse, ServerCapabilities, Tool,
};

/// A boxed future returned by the sampling callback.
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Callback answering the server's `sampling/createMessage` request.
pub type SamplingHandler =
    Arc<dyn Fn(SamplingRequest) -> BoxFuture<'static, McpResult<SamplingResponse>> + Send + Sync>;

/// Callback invoked when the server announces a tool list change.
pub type ToolsChangedHandler = Arc<dyn Fn() + Send + Sync>;

/// Callback that decides whether one tool call may run.
///
/// The callback receives the raw tool name and the arguments; returning
/// `false` refuses the call before it reaches the server. The harness keeps
/// the approval policy in its own tool registry, so this hook is the seam
/// between the MCP bridge and that policy.
pub type PermissionChecker = Arc<dyn Fn(&str, &Value) -> bool + Send + Sync>;

/// Default deadline of one request.
pub const DEFAULT_REQUEST_TIMEOUT: Duration = Duration::from_secs(60);

/// Name reported to the server during `initialize`.
pub const CLIENT_NAME: &str = "novidia-mcp";

/// Version reported to the server during `initialize`.
pub const CLIENT_VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Debug, Default)]
struct HandshakeState {
    connected: bool,
    protocol_version: Option<String>,
    capabilities: ServerCapabilities,
    server_info: Option<Implementation>,
    instructions: Option<String>,
}

struct Inner {
    transport: Arc<dyn McpTransport>,
    ids: RequestIdGenerator,
    request_timeout: Mutex<Duration>,
    pending: Mutex<HashMap<RequestId, oneshot::Sender<McpResult<Value>>>>,
    handshake: RwLock<HandshakeState>,
    roots: RwLock<Vec<Root>>,
    sampling: RwLock<Option<SamplingHandler>>,
    tools_changed: RwLock<Option<ToolsChangedHandler>>,
    permission_checker: RwLock<Option<PermissionChecker>>,
    closed_tx: watch::Sender<bool>,
    closed_rx: watch::Receiver<bool>,
    reader_started: std::sync::atomic::AtomicBool,
}

/// A client of one MCP server.
///
/// The client owns the protocol state (request identifiers, pending answers,
/// the negotiated capabilities) and drives the transport; the transport only
/// moves bytes.
pub struct McpClient {
    inner: Arc<Inner>,
}

impl McpClient {
    /// Create a client over the given transport.
    pub fn new(transport: Arc<dyn McpTransport>) -> Self {
        let (closed_tx, closed_rx) = watch::channel(false);
        McpClient {
            inner: Arc::new(Inner {
                transport,
                ids: RequestIdGenerator::new(),
                request_timeout: Mutex::new(DEFAULT_REQUEST_TIMEOUT),
                pending: Mutex::new(HashMap::new()),
                handshake: RwLock::new(HandshakeState::default()),
                roots: RwLock::new(Vec::new()),
                sampling: RwLock::new(None),
                tools_changed: RwLock::new(None),
                permission_checker: RwLock::new(None),
                closed_tx,
                closed_rx,
                reader_started: std::sync::atomic::AtomicBool::new(false),
            }),
        }
    }

    /// Change the deadline of every request.
    pub async fn set_request_timeout(&self, timeout: Duration) {
        *self.inner.request_timeout.lock().await = timeout;
    }

    /// The current deadline of every request.
    pub async fn request_timeout(&self) -> Duration {
        *self.inner.request_timeout.lock().await
    }

    /// The transport description, used in log lines.
    pub fn transport_description(&self) -> String {
        self.inner.transport.description()
    }

    /// Whether the client was closed.
    pub fn is_closed(&self) -> bool {
        *self.inner.closed_rx.borrow()
    }

    /// Watch the closed flag; the receiver resolves when the client closes.
    pub fn closed(&self) -> watch::Receiver<bool> {
        self.inner.closed_rx.clone()
    }

    /// Capabilities advertised by the server, once the handshake completed.
    pub async fn server_capabilities(&self) -> ServerCapabilities {
        self.inner.handshake.read().await.capabilities.clone()
    }

    /// Identity of the server, once the handshake completed.
    pub async fn server_info(&self) -> Option<Implementation> {
        self.inner.handshake.read().await.server_info.clone()
    }

    /// Protocol version negotiated with the server.
    pub async fn protocol_version(&self) -> Option<String> {
        self.inner.handshake.read().await.protocol_version.clone()
    }

    /// Instructions the server sent during the handshake.
    pub async fn instructions(&self) -> Option<String> {
        self.inner.handshake.read().await.instructions.clone()
    }

    /// Whether the handshake completed.
    pub async fn is_connected(&self) -> bool {
        self.inner.handshake.read().await.connected
    }

    /// Start the transport and the background reader, without the handshake.
    pub async fn start(&self) -> McpResult<()> {
        self.inner.transport.connect().await?;
        if self.reader_started().await {
            return Ok(());
        }
        let inner = Arc::clone(&self.inner);
        tokio::spawn(async move { reader_loop(inner).await });
        self.mark_reader_started().await;
        Ok(())
    }

    /// Run the `initialize` handshake and send `notifications/initialized`.
    pub async fn initialize(&self) -> McpResult<InitializeResult> {
        self.start().await?;
        let params = json!({
            "protocolVersion": PROTOCOL_VERSION,
            "capabilities": client_capabilities(),
            "clientInfo": { "name": CLIENT_NAME, "version": CLIENT_VERSION },
        });
        let result = self.request("initialize", Some(params)).await?;
        let parsed: InitializeResult = serde_json::from_value(result).map_err(|error| {
            McpError::Serialization(format!("invalid initialize result: {error}"))
        })?;
        if !SUPPORTED_PROTOCOL_VERSIONS.contains(&parsed.protocol_version.as_str()) {
            tracing::warn!(
                target: "novidia_mcp::client",
                protocol_version = %parsed.protocol_version,
                "the MCP server negotiated an unknown protocol version"
            );
        }
        {
            let mut state = self.inner.handshake.write().await;
            state.protocol_version = Some(parsed.protocol_version.clone());
            state.capabilities = parsed.capabilities.clone();
            state.server_info = Some(parsed.server_info.clone());
            state.instructions = parsed.instructions.clone();
        }
        self.notify("notifications/initialized", None).await?;
        self.inner.handshake.write().await.connected = true;
        tracing::info!(
            target: "novidia_mcp::client",
            server = %parsed.server_info.name,
            version = %parsed.server_info.version,
            protocol_version = %parsed.protocol_version,
            transport = %self.inner.transport.description(),
            "MCP handshake completed"
        );
        Ok(parsed)
    }

    /// Connect the transport and run the handshake.
    pub async fn connect(&self) -> McpResult<InitializeResult> {
        self.initialize().await
    }

    /// Close the client and its transport.
    pub async fn close(&self) -> McpResult<()> {
        let _ = self.inner.closed_tx.send(true);
        let mut pending = self.inner.pending.lock().await;
        for (_, sender) in pending.drain() {
            let _ = sender.send(Err(McpError::Closed(
                "the MCP client was closed".to_string(),
            )));
        }
        drop(pending);
        self.inner.transport.close().await
    }

    /// Send one JSON-RPC request and wait for its answer.
    pub async fn request(&self, method: &str, params: Option<Value>) -> McpResult<Value> {
        if self.is_closed() {
            return Err(McpError::Closed("the MCP client is closed".to_string()));
        }
        let id = self.inner.ids.next_id();
        let (sender, receiver) = oneshot::channel();
        self.inner.pending.lock().await.insert(id.clone(), sender);
        let request = Request::new(id.clone(), method, params);
        let payload = serde_json::to_value(&request)
            .map_err(|error| McpError::Serialization(error.to_string()))?;
        if let Err(error) = self.inner.transport.send(&payload).await {
            self.inner.pending.lock().await.remove(&id);
            return Err(error);
        }
        let timeout = *self.inner.request_timeout.lock().await;
        match tokio::time::timeout(timeout, receiver).await {
            Ok(Ok(result)) => result,
            Ok(Err(_)) => {
                self.inner.pending.lock().await.remove(&id);
                Err(McpError::Closed(format!(
                    "the MCP connection closed before `{method}` was answered"
                )))
            }
            Err(_) => {
                self.inner.pending.lock().await.remove(&id);
                Err(McpError::Timeout {
                    method: method.to_string(),
                    millis: timeout.as_millis() as u64,
                })
            }
        }
    }

    /// Send one JSON-RPC notification.
    pub async fn notify(&self, method: &str, params: Option<Value>) -> McpResult<()> {
        if self.is_closed() {
            return Err(McpError::Closed("the MCP client is closed".to_string()));
        }
        let notification = Notification::new(method, params);
        let payload = serde_json::to_value(&notification)
            .map_err(|error| McpError::Serialization(error.to_string()))?;
        self.inner.transport.send(&payload).await
    }

    /// List every tool of the server, following pagination cursors.
    pub async fn list_tools(&self) -> McpResult<Vec<Tool>> {
        let mut tools = Vec::new();
        let mut cursor: Option<String> = None;
        loop {
            let params = match &cursor {
                Some(cursor) => json!({ "cursor": cursor }),
                None => json!({}),
            };
            let result = self.request("tools/list", Some(params)).await?;
            let page: ListToolsResult = serde_json::from_value(result)
                .map_err(|error| McpError::Serialization(error.to_string()))?;
            tools.extend(page.tools);
            match page.next_cursor {
                Some(next) if !next.is_empty() => cursor = Some(next),
                _ => break,
            }
        }
        Ok(tools)
    }

    /// List every resource of the server, following pagination cursors.
    pub async fn list_resources(&self) -> McpResult<Vec<Resource>> {
        let mut resources = Vec::new();
        let mut cursor: Option<String> = None;
        loop {
            let params = match &cursor {
                Some(cursor) => json!({ "cursor": cursor }),
                None => json!({}),
            };
            let result = self.request("resources/list", Some(params)).await?;
            let page: ListResourcesResult = serde_json::from_value(result)
                .map_err(|error| McpError::Serialization(error.to_string()))?;
            resources.extend(page.resources);
            match page.next_cursor {
                Some(next) if !next.is_empty() => cursor = Some(next),
                _ => break,
            }
        }
        Ok(resources)
    }

    /// List every resource template of the server.
    pub async fn list_resource_templates(&self) -> McpResult<Vec<ResourceTemplate>> {
        let mut templates = Vec::new();
        let mut cursor: Option<String> = None;
        loop {
            let params = match &cursor {
                Some(cursor) => json!({ "cursor": cursor }),
                None => json!({}),
            };
            let result = self
                .request("resources/templates/list", Some(params))
                .await?;
            let page: ListResourceTemplatesResult = serde_json::from_value(result)
                .map_err(|error| McpError::Serialization(error.to_string()))?;
            templates.extend(page.resource_templates);
            match page.next_cursor {
                Some(next) if !next.is_empty() => cursor = Some(next),
                _ => break,
            }
        }
        Ok(templates)
    }

    /// List every prompt of the server, following pagination cursors.
    pub async fn list_prompts(&self) -> McpResult<Vec<Prompt>> {
        let mut prompts = Vec::new();
        let mut cursor: Option<String> = None;
        loop {
            let params = match &cursor {
                Some(cursor) => json!({ "cursor": cursor }),
                None => json!({}),
            };
            let result = self.request("prompts/list", Some(params)).await?;
            let page: ListPromptsResult = serde_json::from_value(result)
                .map_err(|error| McpError::Serialization(error.to_string()))?;
            prompts.extend(page.prompts);
            match page.next_cursor {
                Some(next) if !next.is_empty() => cursor = Some(next),
                _ => break,
            }
        }
        Ok(prompts)
    }

    /// Read one resource.
    pub async fn read_resource(&self, uri: &str) -> McpResult<ReadResourceResult> {
        let result = self
            .request("resources/read", Some(json!({ "uri": uri })))
            .await?;
        serde_json::from_value(result).map_err(|error| McpError::Serialization(error.to_string()))
    }

    /// Read one prompt, with its arguments.
    pub async fn get_prompt(
        &self,
        name: &str,
        arguments: Option<Value>,
    ) -> McpResult<GetPromptResult> {
        let mut params = json!({ "name": name });
        if let (Some(arguments), Some(object)) = (arguments, params.as_object_mut()) {
            object.insert("arguments".to_string(), arguments);
        }
        let result = self.request("prompts/get", Some(params)).await?;
        serde_json::from_value(result).map_err(|error| McpError::Serialization(error.to_string()))
    }

    /// Install the callback that decides whether a tool call may run.
    pub async fn set_permission_checker(&self, checker: PermissionChecker) {
        *self.inner.permission_checker.write().await = Some(checker);
    }

    /// Call one tool and return its content blocks.
    pub async fn call_tool(&self, name: &str, arguments: Value) -> McpResult<CallToolResult> {
        let checker = self.inner.permission_checker.read().await.clone();
        if let Some(checker) = checker
            && !checker(name, &arguments)
        {
            return Err(McpError::PermissionDenied(format!(
                "the tool `{name}` was refused by the local permission check"
            )));
        }
        let result = self
            .request(
                "tools/call",
                Some(json!({ "name": name, "arguments": arguments })),
            )
            .await?;
        serde_json::from_value(result).map_err(|error| McpError::Serialization(error.to_string()))
    }

    /// Check that the server answers.
    pub async fn ping(&self) -> McpResult<()> {
        self.request("ping", Some(json!({}))).await.map(|_| ())
    }

    /// Ask the server for completion suggestions, when it supports them.
    pub async fn complete(
        &self,
        reference: &CompletionReference,
        argument: &CompletionArgument,
    ) -> McpResult<CompleteResult> {
        let capabilities = self.server_capabilities().await;
        if !capabilities.supports_completions() {
            return Err(McpError::Unsupported(
                "the server does not advertise the `completions` capability".to_string(),
            ));
        }
        let params = json!({ "ref": reference, "argument": argument });
        let result = self.request("completion/complete", Some(params)).await?;
        serde_json::from_value(result).map_err(|error| McpError::Serialization(error.to_string()))
    }

    /// Expose roots to the server and announce the change.
    pub async fn set_roots(&self, roots: Vec<Root>) -> McpResult<()> {
        *self.inner.roots.write().await = roots;
        if self.is_connected().await {
            self.notify("notifications/roots/list_changed", None)
                .await?;
        }
        Ok(())
    }

    /// The roots currently exposed to the server.
    pub async fn roots(&self) -> Vec<Root> {
        self.inner.roots.read().await.clone()
    }

    /// Install the callback that answers `sampling/createMessage`.
    pub async fn set_sampling_handler(&self, handler: SamplingHandler) {
        *self.inner.sampling.write().await = Some(handler);
    }

    /// Install the callback invoked on `notifications/tools/list_changed`.
    pub async fn set_tools_changed_handler(&self, handler: ToolsChangedHandler) {
        *self.inner.tools_changed.write().await = Some(handler);
    }

    async fn reader_started(&self) -> bool {
        self.inner
            .reader_started
            .load(std::sync::atomic::Ordering::Relaxed)
    }

    async fn mark_reader_started(&self) {
        self.inner
            .reader_started
            .store(true, std::sync::atomic::Ordering::Relaxed);
    }
}

fn client_capabilities() -> ClientCapabilities {
    ClientCapabilities {
        roots: Some(RootsCapability {
            list_changed: Some(true),
        }),
        sampling: Some(json!({})),
        experimental: None,
    }
}

fn parse_sampling_request(params: &Value) -> McpResult<SamplingRequest> {
    let messages: Vec<PromptMessage> = match params.get("messages") {
        Some(value) => serde_json::from_value(value.clone())
            .map_err(|error| McpError::Serialization(error.to_string()))?,
        None => Vec::new(),
    };
    Ok(SamplingRequest {
        messages,
        max_tokens: params
            .get("maxTokens")
            .and_then(Value::as_u64)
            .unwrap_or(1024),
        system_prompt: params
            .get("systemPrompt")
            .and_then(Value::as_str)
            .map(str::to_string),
        model: params
            .get("model")
            .and_then(Value::as_str)
            .map(str::to_string),
        metadata: params.get("metadata").cloned(),
    })
}

/// Read messages from the transport until it closes.
async fn reader_loop(inner: Arc<Inner>) {
    loop {
        match inner.transport.recv().await {
            Ok(Some(message)) => {
                if let Err(error) = dispatch(&inner, message).await {
                    tracing::warn!(
                        target: "novidia_mcp::client",
                        error = %error,
                        "the MCP client could not handle an incoming message"
                    );
                }
            }
            Ok(None) => {
                tracing::debug!(target: "novidia_mcp::client", "the MCP transport closed");
                break;
            }
            Err(error) => {
                tracing::warn!(
                    target: "novidia_mcp::client",
                    error = %error,
                    "the MCP transport failed"
                );
                break;
            }
        }
    }
    // The transport is gone: the client is closed and every request that is
    // still waiting for an answer fails.
    let _ = inner.closed_tx.send(true);
    let mut pending = inner.pending.lock().await;
    for (_, sender) in pending.drain() {
        let _ = sender.send(Err(McpError::Closed(
            "the MCP transport closed before the request was answered".to_string(),
        )));
    }
}

/// Route one incoming message to the pending request or to the server.
async fn dispatch(inner: &Arc<Inner>, message: Value) -> McpResult<()> {
    let incoming = IncomingMessage::parse(message)?;
    match incoming {
        IncomingMessage::Response(response) => {
            let Some(id) = response.id.clone() else {
                tracing::debug!(
                    target: "novidia_mcp::client",
                    "ignoring a JSON-RPC response without an id"
                );
                return Ok(());
            };
            let sender = inner.pending.lock().await.remove(&id);
            match sender {
                Some(sender) => {
                    let result = response.into_result();
                    let _ = sender.send(result);
                }
                None => {
                    tracing::debug!(
                        target: "novidia_mcp::client",
                        id = %id,
                        "no request is waiting for this response"
                    );
                }
            }
            Ok(())
        }
        IncomingMessage::Request(request) => {
            tracing::debug!(
                target: "novidia_mcp::client",
                method = %request.method,
                "the MCP server sent a request"
            );
            answer_server_request(inner, request).await
        }
        IncomingMessage::Notification(notification) => {
            tracing::debug!(
                target: "novidia_mcp::client",
                method = %notification.method,
                "the MCP server sent a notification"
            );
            if notification.method == "notifications/tools/list_changed" {
                let handler = inner.tools_changed.read().await.clone();
                if let Some(handler) = handler {
                    handler();
                }
            }
            Ok(())
        }
    }
}

/// Answer a request the server sent to the client.
async fn answer_server_request(inner: &Arc<Inner>, request: Request) -> McpResult<()> {
    let (result, error) = match request.method.as_str() {
        "roots/list" => {
            let roots = inner.roots.read().await.clone();
            let payload = serde_json::to_value(ListRootsResult { roots })
                .unwrap_or_else(|_| json!({ "roots": [] }));
            (Some(payload), None)
        }
        "ping" => (Some(json!({})), None),
        "sampling/createMessage" => match handle_sampling(inner, &request).await {
            Ok(payload) => (Some(payload), None),
            Err(error) => (
                None,
                Some(ErrorPayload {
                    code: -32603,
                    message: error.to_string(),
                    data: None,
                }),
            ),
        },
        other => (
            None,
            Some(ErrorPayload {
                code: -32601,
                message: format!("method not found: {other}"),
                data: None,
            }),
        ),
    };
    let response = match (result, error) {
        (Some(result), _) => Response::success(request.id, result),
        (_, Some(error)) => Response::failure(Some(request.id), error),
        _ => Response::failure(
            Some(request.id),
            ErrorPayload {
                code: -32603,
                message: "the MCP client produced no answer".to_string(),
                data: None,
            },
        ),
    };
    let payload = serde_json::to_value(&response)
        .map_err(|error| McpError::Serialization(error.to_string()))?;
    inner.transport.send(&payload).await
}

async fn handle_sampling(inner: &Arc<Inner>, request: &Request) -> McpResult<Value> {
    let handler = inner.sampling.read().await.clone();
    let Some(handler) = handler else {
        return Err(McpError::Sampling(
            "no sampling handler is installed".to_string(),
        ));
    };
    let params = request.params.clone().unwrap_or_else(|| json!({}));
    let sampling_request = parse_sampling_request(&params)?;
    let answer = handler(sampling_request).await?;
    let role = match answer.role {
        MessageRole::User => "user",
        MessageRole::Assistant => "assistant",
    };
    serde_json::to_value(json!({
        "role": role,
        "content": answer.content.to_value(),
        "model": answer.model,
        "stopReason": answer.stop_reason,
    }))
    .map_err(|error| McpError::Serialization(error.to_string()))
}
