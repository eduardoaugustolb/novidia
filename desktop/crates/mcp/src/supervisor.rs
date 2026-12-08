//! Connection lifecycle: start, stop, and reconnect with bounded backoff.
//!
//! The supervisor mirrors the reference harness: one outage shares one
//! attempt budget, the delay doubles from `initial_delay_ms` up to
//! `max_delay_ms`, and a connection that stayed up past the stability window
//! (`max_delay_ms`) closes the outage so the next failure starts a fresh
//! budget.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use tokio::sync::{Mutex, Notify, RwLock};

use crate::client::{DEFAULT_REQUEST_TIMEOUT, McpClient};
use crate::config::ServerConfig;
use crate::error::{McpError, McpResult};
use crate::types::{CallToolResult, Tool};

/// Automatic reconnect policy of one server.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReconnectPolicy {
    /// Reconnect automatically after a lost connection.
    pub enabled: bool,
    /// First reconnect delay, in milliseconds.
    pub initial_delay_ms: u64,
    /// Backoff ceiling, in milliseconds; also the uptime that closes an outage.
    pub max_delay_ms: u64,
    /// Consecutive failed attempts per outage before giving up.
    pub max_attempts: u32,
}

impl Default for ReconnectPolicy {
    fn default() -> Self {
        RECONNECT_DEFAULTS
    }
}

/// The default reconnect policy.
pub const RECONNECT_DEFAULTS: ReconnectPolicy = ReconnectPolicy {
    enabled: true,
    initial_delay_ms: 500,
    max_delay_ms: 30_000,
    max_attempts: 10,
};

impl ReconnectPolicy {
    /// A policy that never reconnects.
    pub fn disabled() -> Self {
        ReconnectPolicy {
            enabled: false,
            ..RECONNECT_DEFAULTS
        }
    }

    /// Validate the policy, as the reference harness does at load time.
    pub fn validate(&self) -> McpResult<()> {
        if self.initial_delay_ms == 0 {
            return Err(McpError::Config(
                "reconnect.initial_delay_ms must be a positive number".to_string(),
            ));
        }
        if self.max_delay_ms == 0 {
            return Err(McpError::Config(
                "reconnect.max_delay_ms must be a positive number".to_string(),
            ));
        }
        if self.initial_delay_ms > self.max_delay_ms {
            return Err(McpError::Config(
                "reconnect.initial_delay_ms must not be greater than reconnect.max_delay_ms"
                    .to_string(),
            ));
        }
        if self.max_attempts == 0 {
            return Err(McpError::Config(
                "reconnect.max_attempts must be a positive number".to_string(),
            ));
        }
        Ok(())
    }

    /// The delay before attempt number `attempt` (one based).
    pub fn delay_for(&self, attempt: u32) -> Duration {
        let shift = attempt.saturating_sub(1).min(32);
        let delay = self.initial_delay_ms.saturating_mul(1_u64 << shift);
        Duration::from_millis(delay.min(self.max_delay_ms))
    }
}

/// Why a connection ended for good.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FailureReason {
    /// The attempt budget of the outage was exhausted.
    GaveUp,
    /// Reconnection is disabled.
    ReconnectDisabled,
    /// The first connection attempt failed.
    StartupFailed,
}

/// Observable state of one supervised connection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConnectionState {
    /// The supervisor is not running.
    Closed,
    /// A connection attempt is in flight.
    Connecting,
    /// The server is connected.
    Connected {
        /// Number of tools the server advertises.
        tool_count: usize,
    },
    /// The supervisor waits for the next attempt.
    Reconnecting {
        /// Consecutive failed attempts.
        attempt: u32,
        /// Attempt budget of the outage.
        max_attempts: u32,
        /// Delay before the next attempt.
        delay_ms: u64,
    },
    /// The supervisor stopped for good.
    Failed {
        /// Why it stopped.
        reason: FailureReason,
        /// The last diagnostic message.
        last_error: Option<String>,
    },
}

struct Supervisor {
    server_name: String,
    config: ServerConfig,
    policy: ReconnectPolicy,
    request_timeout: Mutex<Duration>,
    startup_timeout: Mutex<Duration>,
    current: RwLock<Option<Arc<McpClient>>>,
    state: RwLock<ConnectionState>,
    stopped: AtomicBool,
    stop_notify: Notify,
    running: AtomicBool,
}

/// One supervised MCP connection.
///
/// The connection owns the lifecycle of one server: it connects, keeps the
/// generation alive, reconnects when the server goes away, and stops on
/// request.
pub struct McpConnection {
    inner: Arc<Supervisor>,
}

impl McpConnection {
    /// Create a supervised connection for one server.
    pub fn new(
        server_name: impl Into<String>,
        config: ServerConfig,
        policy: ReconnectPolicy,
    ) -> Self {
        McpConnection {
            inner: Arc::new(Supervisor {
                server_name: server_name.into(),
                config,
                policy,
                request_timeout: Mutex::new(DEFAULT_REQUEST_TIMEOUT),
                startup_timeout: Mutex::new(Duration::from_secs(30)),
                current: RwLock::new(None),
                state: RwLock::new(ConnectionState::Closed),
                stopped: AtomicBool::new(false),
                stop_notify: Notify::new(),
                running: AtomicBool::new(false),
            }),
        }
    }

    /// Change the deadline of every request of this connection.
    pub async fn set_request_timeout(&self, timeout: Duration) {
        *self.inner.request_timeout.lock().await = timeout;
    }

    /// Change the budget of the first connection attempt.
    pub async fn set_startup_timeout(&self, timeout: Duration) {
        *self.inner.startup_timeout.lock().await = timeout;
    }

    /// The name of the server this connection belongs to.
    pub fn server_name(&self) -> &str {
        &self.inner.server_name
    }

    /// The current state of the connection.
    pub async fn state(&self) -> ConnectionState {
        self.inner.state.read().await.clone()
    }

    /// The client of the current generation, when connected.
    pub async fn client(&self) -> Option<Arc<McpClient>> {
        self.inner.current.read().await.clone()
    }

    /// Start the supervisor and wait for the first attempt to settle.
    pub async fn start(&self) -> McpResult<()> {
        self.inner.policy.validate()?;
        if self.inner.running.swap(true, Ordering::SeqCst) {
            return Ok(());
        }
        let supervisor = Arc::clone(&self.inner);
        tokio::spawn(async move { supervisor.run().await });
        let timeout = *self.inner.startup_timeout.lock().await;
        let deadline = Instant::now() + timeout;
        loop {
            let state = self.state().await;
            match state {
                ConnectionState::Connected { .. } => return Ok(()),
                ConnectionState::Failed { last_error, .. } => {
                    return Err(McpError::Unavailable(format!(
                        "mcp-client({}): the server could not be reached: {}",
                        self.inner.server_name,
                        last_error.unwrap_or_else(|| "unknown error".to_string())
                    )));
                }
                _ => {}
            }
            if Instant::now() >= deadline {
                return Err(McpError::Timeout {
                    method: "initialize".to_string(),
                    millis: timeout.as_millis() as u64,
                });
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    /// Stop the supervisor and close the current generation.
    pub async fn stop(&self) {
        self.inner.stopped.store(true, Ordering::SeqCst);
        self.inner.stop_notify.notify_waiters();
        if let Some(client) = self.inner.current.write().await.take() {
            let _ = client.close().await;
        }
        *self.inner.state.write().await = ConnectionState::Closed;
        self.inner.running.store(false, Ordering::SeqCst);
    }

    /// List the tools of the connected server.
    pub async fn list_tools(&self) -> McpResult<Vec<Tool>> {
        let client = self.client().await.ok_or_else(|| {
            McpError::Unavailable(format!(
                "mcp-client({}): the server is disconnected",
                self.inner.server_name
            ))
        })?;
        client.list_tools().await
    }

    /// Call one tool of the connected server.
    pub async fn call_tool(
        &self,
        name: &str,
        arguments: serde_json::Value,
    ) -> McpResult<CallToolResult> {
        let client = self.client().await.ok_or_else(|| {
            McpError::Unavailable(format!(
                "mcp-client({}): the server is disconnected",
                self.inner.server_name
            ))
        })?;
        client.call_tool(name, arguments).await
    }
}

impl Supervisor {
    async fn run(self: Arc<Self>) {
        let mut failed_attempts: u32 = 0;
        let mut connected_since: Option<Instant> = None;
        loop {
            if self.stopped.load(Ordering::SeqCst) {
                break;
            }
            *self.state.write().await = ConnectionState::Connecting;
            match self.connect_once().await {
                Ok(client) => {
                    let tool_count = count_tools(&client).await;
                    *self.current.write().await = Some(Arc::clone(&client));
                    *self.state.write().await = ConnectionState::Connected { tool_count };
                    connected_since = Some(Instant::now());
                    tracing::info!(
                        target: "novidia_mcp::supervisor",
                        server = %self.server_name,
                        tool_count,
                        "mcp-client({}): connected",
                        self.server_name
                    );
                    let mut closed = client.closed();
                    let mut stopped_early = false;
                    loop {
                        let already_closed = { *closed.borrow_and_update() };
                        if already_closed {
                            break;
                        }
                        tokio::select! {
                            result = closed.changed() => {
                                if result.is_err() {
                                    break;
                                }
                            }
                            _ = self.stop_notify.notified() => {
                                let _ = client.close().await;
                                stopped_early = true;
                                break;
                            }
                        }
                    }
                    if stopped_early {
                        break;
                    }
                    *self.current.write().await = None;
                    if self.stopped.load(Ordering::SeqCst) {
                        break;
                    }
                    tracing::warn!(
                        target: "novidia_mcp::supervisor",
                        server = %self.server_name,
                        "mcp-client({}): connection lost",
                        self.server_name
                    );
                }
                Err(error) => {
                    tracing::warn!(
                        target: "novidia_mcp::supervisor",
                        server = %self.server_name,
                        error = %error,
                        "mcp-client({}): connection attempt failed: {}",
                        self.server_name,
                        error
                    );
                }
            }

            if let Some(since) = connected_since {
                if since.elapsed() >= Duration::from_millis(self.policy.max_delay_ms) {
                    failed_attempts = 0;
                }
                connected_since = None;
            }

            if !self.policy.enabled {
                *self.state.write().await = ConnectionState::Failed {
                    reason: FailureReason::ReconnectDisabled,
                    last_error: Some(
                        "the connection was lost and reconnect is disabled".to_string(),
                    ),
                };
                tracing::error!(
                    target: "novidia_mcp::supervisor",
                    server = %self.server_name,
                    "mcp-client({}): connection lost and reconnect is disabled",
                    self.server_name
                );
                break;
            }

            failed_attempts += 1;
            if failed_attempts > self.policy.max_attempts {
                *self.state.write().await = ConnectionState::Failed {
                    reason: FailureReason::GaveUp,
                    last_error: Some(format!(
                        "giving up after {} consecutive failed reconnect attempts",
                        self.policy.max_attempts
                    )),
                };
                tracing::error!(
                    target: "novidia_mcp::supervisor",
                    server = %self.server_name,
                    "mcp-client({}): giving up after {} consecutive failed reconnect attempts",
                    self.server_name,
                    self.policy.max_attempts
                );
                break;
            }

            let delay = self.policy.delay_for(failed_attempts);
            *self.state.write().await = ConnectionState::Reconnecting {
                attempt: failed_attempts,
                max_attempts: self.policy.max_attempts,
                delay_ms: delay.as_millis() as u64,
            };
            tracing::warn!(
                target: "novidia_mcp::supervisor",
                server = %self.server_name,
                delay_ms = delay.as_millis() as u64,
                attempt = failed_attempts,
                max_attempts = self.policy.max_attempts,
                "mcp-client({}): reconnecting in {}ms (attempt {}/{})",
                self.server_name,
                delay.as_millis(),
                failed_attempts,
                self.policy.max_attempts
            );
            tokio::select! {
                _ = tokio::time::sleep(delay) => {}
                _ = self.stop_notify.notified() => break,
            }
        }
        let mut state = self.state.write().await;
        if !matches!(*state, ConnectionState::Failed { .. }) {
            *state = ConnectionState::Closed;
        }
    }

    async fn connect_once(&self) -> McpResult<Arc<McpClient>> {
        let transport = self.config.build_transport()?;
        let client = Arc::new(McpClient::new(transport));
        client
            .set_request_timeout(*self.request_timeout.lock().await)
            .await;
        client.connect().await?;
        Ok(client)
    }
}

async fn count_tools(client: &McpClient) -> usize {
    let capabilities = client.server_capabilities().await;
    if !capabilities.supports_tools() {
        return 0;
    }
    client
        .list_tools()
        .await
        .map(|tools| tools.len())
        .unwrap_or(0)
}
