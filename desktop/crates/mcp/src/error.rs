//! Typed errors for the MCP client.
//!
//! The error codes mirror the diagnostics of the reference harness
//! (`dsh-mcp-client`): callers may branch on [`McpError::code`] instead of
//! matching on the human-readable message.

use thiserror::Error;

/// Every failure raised by this crate.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum McpError {
    /// The server configuration is malformed or incomplete.
    #[error("MCP configuration is invalid: {0}")]
    Config(String),
    /// The transport failed to send or receive a message.
    #[error("MCP transport failed: {0}")]
    Transport(String),
    /// A process pipe or file could not be read or written.
    #[error("MCP I/O failed: {0}")]
    Io(String),
    /// A peer sent something that is not valid MCP.
    #[error("MCP protocol violation: {0}")]
    Protocol(String),
    /// A request exceeded its deadline; its outcome is unknown.
    #[error("MCP request `{method}` timed out after {millis}ms")]
    Timeout {
        /// JSON-RPC method that timed out.
        method: String,
        /// Deadline in milliseconds.
        millis: u64,
    },
    /// The server answered with a JSON-RPC error object.
    #[error("MCP JSON-RPC error {code}: {message}")]
    Rpc {
        /// JSON-RPC error code.
        code: i64,
        /// JSON-RPC error message.
        message: String,
        /// Optional JSON-RPC error data.
        data: Option<serde_json::Value>,
    },
    /// The connection was closed while the request was in flight.
    #[error("MCP connection closed: {0}")]
    Closed(String),
    /// The server is not connected, or refused the request.
    #[error("MCP server unavailable: {0}")]
    Unavailable(String),
    /// The server does not advertise the requested capability.
    #[error("MCP feature is not supported by the server: {0}")]
    Unsupported(String),
    /// The registry refused an operation.
    #[error("MCP registry error: {0}")]
    Registry(String),
    /// A payload could not be serialized or deserialized.
    #[error("MCP payload could not be (de)serialized: {0}")]
    Serialization(String),
    /// The sampling callback failed to answer `sampling/createMessage`.
    #[error("MCP sampling handler failed: {0}")]
    Sampling(String),
    /// The local permission check refused the call.
    #[error("MCP permission denied: {0}")]
    PermissionDenied(String),
}

impl McpError {
    /// Stable diagnostic code of the failure.
    ///
    /// The codes match the reference harness so that the host can classify
    /// failures without parsing messages.
    pub fn code(&self) -> &'static str {
        match self {
            McpError::Config(_) => "MCP_CONFIG_INVALID",
            McpError::Transport(_) => "MCP_TRANSPORT_FAILED",
            McpError::Io(_) => "MCP_TRANSPORT_FAILED",
            McpError::Protocol(_) => "MCP_INVALID_RESULT",
            McpError::Timeout { .. } => "MCP_TIMEOUT",
            McpError::Rpc { .. } => "MCP_REQUEST_FAILED",
            McpError::Closed(_) => "MCP_CONNECTION_CLOSED",
            McpError::Unavailable(_) => "MCP_SERVER_UNAVAILABLE",
            McpError::Unsupported(_) => "MCP_UNSUPPORTED_FEATURE",
            McpError::Registry(_) => "MCP_REGISTRY_ERROR",
            McpError::Serialization(_) => "MCP_INVALID_RESULT",
            McpError::Sampling(_) => "MCP_REQUEST_FAILED",
            McpError::PermissionDenied(_) => "MCP_PERMISSION_DENIED",
        }
    }

    /// JSON-RPC error code carried by a protocol failure, when there is one.
    pub fn rpc_code(&self) -> Option<i64> {
        match self {
            McpError::Rpc { code, .. } => Some(*code),
            _ => None,
        }
    }

    /// Build a protocol failure from a JSON-RPC error payload.
    pub fn from_rpc(
        code: i64,
        message: impl Into<String>,
        data: Option<serde_json::Value>,
    ) -> Self {
        McpError::Rpc {
            code,
            message: message.into(),
            data,
        }
    }
}

/// Result alias used throughout the crate.
pub type McpResult<T> = Result<T, McpError>;
