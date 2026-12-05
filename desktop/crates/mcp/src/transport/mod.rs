//! Transports that carry JSON-RPC messages between the client and a server.

pub mod http;
pub mod sse;
pub mod stdio;

use async_trait::async_trait;
use serde_json::Value;

use crate::error::McpResult;

pub use http::{HttpConfig, HttpTransport, HttpTransportMode};
pub use sse::{SseEvent, parse_sse_events};
pub use stdio::{StdioConfig, StdioFraming, StdioTransport};

/// A bidirectional channel that carries JSON-RPC messages.
///
/// The client only depends on this trait, so an embedding application may
/// plug in its own transport (a socket, a test double, a pipe to another
/// process) without touching the protocol code.
#[async_trait]
pub trait McpTransport: Send + Sync {
    /// Prepare the transport before the first message is sent.
    ///
    /// The default implementation does nothing; transports that need a
    /// handshake of their own (the legacy HTTP+SSE transport opens an event
    /// stream here) override it.
    async fn connect(&self) -> McpResult<()> {
        Ok(())
    }

    /// Send one JSON-RPC message.
    async fn send(&self, message: &Value) -> McpResult<()>;

    /// Receive the next JSON-RPC message.
    ///
    /// `Ok(None)` means the peer closed the channel and no more messages will
    /// arrive.
    async fn recv(&self) -> McpResult<Option<Value>>;

    /// Close the transport and release its resources.
    async fn close(&self) -> McpResult<()>;

    /// Short description used in log lines.
    fn description(&self) -> String;
}
