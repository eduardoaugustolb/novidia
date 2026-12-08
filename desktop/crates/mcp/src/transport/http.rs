//! HTTP transports: Streamable HTTP and the legacy HTTP+SSE transport.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use async_trait::async_trait;
use reqwest::Url;
use reqwest::header::{ACCEPT, CONTENT_TYPE, HeaderMap, HeaderName, HeaderValue};
use serde_json::Value;
use tokio::sync::{Mutex, mpsc, watch};

use crate::error::{McpError, McpResult};
use crate::transport::McpTransport;
use crate::transport::sse::{message_from_sse, parse_sse_events};

/// Which HTTP protocol the server speaks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum HttpTransportMode {
    /// Streamable HTTP: one POST per message, responses come back in the
    /// body of the POST (JSON or a one-shot SSE stream).
    #[default]
    Streamable,
    /// Legacy HTTP+SSE: a long-lived GET stream carries the server messages,
    /// and POST requests carry the client messages.
    Sse,
}

impl HttpTransportMode {
    /// Parse the transport name used in configuration files.
    pub fn parse(value: &str) -> McpResult<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "http" | "streamable-http" | "streamable_http" | "streamablehttp" => {
                Ok(HttpTransportMode::Streamable)
            }
            "sse" | "http-sse" | "http+sse" => Ok(HttpTransportMode::Sse),
            other => Err(McpError::Config(format!(
                "unknown HTTP transport {other:?}; expected `http` or `sse`"
            ))),
        }
    }
}

/// Configuration of an HTTP server.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HttpConfig {
    /// MCP endpoint URL.
    pub url: String,
    /// Extra headers attached to every request.
    pub headers: BTreeMap<String, String>,
    /// Protocol variant.
    pub mode: HttpTransportMode,
}

struct HttpInner {
    client: reqwest::Client,
    config: HttpConfig,
    inbox_tx: mpsc::UnboundedSender<Value>,
    inbox_rx: Mutex<mpsc::UnboundedReceiver<Value>>,
    session_id: Mutex<Option<String>>,
    sse_endpoint: Mutex<Option<String>>,
    closed_tx: watch::Sender<bool>,
    closed: AtomicBool,
}

/// An MCP server reachable over HTTP.
pub struct HttpTransport {
    inner: Arc<HttpInner>,
}

impl HttpTransport {
    /// Create a transport for the given configuration.
    pub fn new(config: HttpConfig) -> McpResult<Self> {
        if config.url.trim().is_empty() {
            return Err(McpError::Config(
                "http transport requires a url".to_string(),
            ));
        }
        Url::parse(&config.url)
            .map_err(|error| McpError::Config(format!("invalid MCP endpoint url: {error}")))?;
        let client = reqwest::Client::builder()
            .build()
            .map_err(|error| McpError::Transport(error.to_string()))?;
        let (inbox_tx, inbox_rx) = mpsc::unbounded_channel();
        let (closed_tx, _) = watch::channel(false);
        Ok(HttpTransport {
            inner: Arc::new(HttpInner {
                client,
                config,
                inbox_tx,
                inbox_rx: Mutex::new(inbox_rx),
                session_id: Mutex::new(None),
                sse_endpoint: Mutex::new(None),
                closed_tx,
                closed: AtomicBool::new(false),
            }),
        })
    }

    fn is_closed(&self) -> bool {
        self.inner.closed.load(Ordering::Relaxed)
    }

    fn mark_closed(&self) {
        self.inner.closed.store(true, Ordering::Relaxed);
        let _ = self.inner.closed_tx.send(true);
    }

    async fn headers(&self, accept: &str) -> McpResult<HeaderMap> {
        let mut headers = HeaderMap::new();
        headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
        headers.insert(
            ACCEPT,
            HeaderValue::from_str(accept)
                .map_err(|error| McpError::Config(format!("invalid Accept header: {error}")))?,
        );
        for (name, value) in &self.inner.config.headers {
            let name = HeaderName::from_bytes(name.as_bytes()).map_err(|error| {
                McpError::Config(format!("invalid header name {name:?}: {error}"))
            })?;
            let value = HeaderValue::from_str(value).map_err(|error| {
                McpError::Config(format!("invalid header value for {name:?}: {error}"))
            })?;
            headers.insert(name, value);
        }
        if let Some(session_id) = self.inner.session_id.lock().await.clone()
            && let Ok(value) = HeaderValue::from_str(&session_id)
        {
            headers.insert("mcp-session-id", value);
        }
        Ok(headers)
    }

    async fn post(&self, url: &str, message: &Value) -> McpResult<reqwest::Response> {
        let body = serde_json::to_string(message)
            .map_err(|error| McpError::Serialization(error.to_string()))?;
        let headers = self.headers("application/json, text/event-stream").await?;
        let response = self
            .inner
            .client
            .post(url)
            .headers(headers)
            .body(body)
            .send()
            .await
            .map_err(|error| McpError::Transport(format!("HTTP request failed: {error}")))?;
        let status = response.status();
        if status == reqwest::StatusCode::NOT_FOUND {
            return Err(McpError::Unavailable(
                "MCP server session expired; the server no longer knows this session".to_string(),
            ));
        }
        if !status.is_success() {
            let body = response.text().await.unwrap_or_default();
            return Err(McpError::Transport(format!(
                "MCP server answered HTTP {status}: {}",
                body.trim()
            )));
        }
        if let Some(session_id) = response
            .headers()
            .get("mcp-session-id")
            .and_then(|value| value.to_str().ok())
        {
            let mut guard = self.inner.session_id.lock().await;
            *guard = Some(session_id.to_string());
        }
        Ok(response)
    }

    async fn open_event_stream(&self) -> McpResult<()> {
        let headers = self.headers("text/event-stream").await?;
        let response = self
            .inner
            .client
            .get(&self.inner.config.url)
            .headers(headers)
            .send()
            .await
            .map_err(|error| {
                McpError::Transport(format!("could not open the SSE stream: {error}"))
            })?;
        let status = response.status();
        if !status.is_success() {
            return Err(McpError::Transport(format!(
                "MCP server refused the SSE stream with HTTP {status}"
            )));
        }
        let mut stream = response;
        let mut buffer = String::new();
        let mut endpoint_seen = false;
        loop {
            let Some(chunk) = stream
                .chunk()
                .await
                .map_err(|error| McpError::Transport(format!("SSE stream failed: {error}")))?
            else {
                break;
            };
            buffer.push_str(&String::from_utf8_lossy(&chunk));
            let events = parse_sse_events(&buffer);
            if events.is_empty() {
                continue;
            }
            buffer.clear();
            for event in events {
                if event.event.as_deref() == Some("endpoint") {
                    let endpoint = resolve_endpoint(&self.inner.config.url, &event.data)?;
                    *self.inner.sse_endpoint.lock().await = Some(endpoint);
                    endpoint_seen = true;
                    continue;
                }
                let trimmed = event.data.trim();
                if trimmed.is_empty() {
                    continue;
                }
                match serde_json::from_str::<Value>(trimmed) {
                    Ok(message) => {
                        let _ = self.inner.inbox_tx.send(message);
                    }
                    Err(error) => {
                        tracing::debug!(
                            target: "novidia_mcp::http",
                            "ignoring SSE event that is not JSON-RPC: {error}"
                        );
                    }
                }
            }
            if endpoint_seen {
                break;
            }
        }
        if !endpoint_seen {
            return Err(McpError::Protocol(
                "the SSE stream did not announce a message endpoint".to_string(),
            ));
        }
        let inner = Arc::clone(&self.inner);
        tokio::spawn(async move {
            let mut buffer = String::new();
            while let Some(chunk) = stream.chunk().await.transpose() {
                let Ok(chunk) = chunk else { break };
                buffer.push_str(&String::from_utf8_lossy(&chunk));
                let events = parse_sse_events(&buffer);
                if events.is_empty() {
                    continue;
                }
                buffer.clear();
                for event in events {
                    let trimmed = event.data.trim();
                    if trimmed.is_empty() {
                        continue;
                    }
                    if let Ok(message) = serde_json::from_str::<Value>(trimmed) {
                        let _ = inner.inbox_tx.send(message);
                    }
                }
            }
            inner.closed.store(true, Ordering::Relaxed);
            let _ = inner.closed_tx.send(true);
        });
        Ok(())
    }
}

#[async_trait]
impl McpTransport for HttpTransport {
    async fn connect(&self) -> McpResult<()> {
        if self.inner.config.mode == HttpTransportMode::Sse {
            self.open_event_stream().await?;
        }
        Ok(())
    }

    async fn send(&self, message: &Value) -> McpResult<()> {
        if self.is_closed() {
            return Err(McpError::Closed(
                "the MCP HTTP connection is closed".to_string(),
            ));
        }
        match self.inner.config.mode {
            HttpTransportMode::Streamable => {
                let response = self.post(&self.inner.config.url, message).await?;
                let content_type = response
                    .headers()
                    .get(CONTENT_TYPE)
                    .and_then(|value| value.to_str().ok())
                    .unwrap_or_default()
                    .to_ascii_lowercase();
                let body = response.text().await.map_err(|error| {
                    McpError::Transport(format!("could not read the MCP response: {error}"))
                })?;
                if body.trim().is_empty() {
                    return Ok(());
                }
                let parsed = if content_type.contains("text/event-stream") {
                    message_from_sse(&body)?
                } else {
                    serde_json::from_str::<Value>(body.trim()).map_err(|error| {
                        McpError::Protocol(format!(
                            "MCP server answered with a body that is not valid JSON: {error}"
                        ))
                    })?
                };
                let _ = self.inner.inbox_tx.send(parsed);
                Ok(())
            }
            HttpTransportMode::Sse => {
                let endpoint = self
                    .inner
                    .sse_endpoint
                    .lock()
                    .await
                    .clone()
                    .ok_or_else(|| {
                        McpError::Transport("the SSE message endpoint is not known yet".to_string())
                    })?;
                let response = self.post(&endpoint, message).await?;
                let _ = response.text().await;
                Ok(())
            }
        }
    }

    async fn recv(&self) -> McpResult<Option<Value>> {
        let mut closed = self.inner.closed_tx.subscribe();
        let mut inbox = self.inner.inbox_rx.lock().await;
        tokio::select! {
            message = inbox.recv() => Ok(message),
            _ = closed.wait_for(|value| *value) => Ok(None),
        }
    }

    async fn close(&self) -> McpResult<()> {
        self.mark_closed();
        Ok(())
    }

    fn description(&self) -> String {
        match self.inner.config.mode {
            HttpTransportMode::Streamable => format!("http({})", self.inner.config.url),
            HttpTransportMode::Sse => format!("sse({})", self.inner.config.url),
        }
    }
}

fn resolve_endpoint(base: &str, endpoint: &str) -> McpResult<String> {
    let base_url = Url::parse(base)
        .map_err(|error| McpError::Config(format!("invalid MCP endpoint url: {error}")))?;
    let joined = base_url.join(endpoint.trim()).map_err(|error| {
        McpError::Protocol(format!("invalid SSE endpoint {endpoint:?}: {error}"))
    })?;
    Ok(joined.to_string())
}
