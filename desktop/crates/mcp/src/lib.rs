//! Model Context Protocol client for the Novidia desktop app.
//!
//! The crate implements the client half of the [Model Context Protocol]:
//! the JSON-RPC 2.0 message format, the `initialize` handshake, the tool,
//! resource and prompt operations, roots and sampling callbacks, the stdio,
//! Streamable HTTP and legacy HTTP+SSE transports, a supervised lifecycle
//! with bounded reconnection, and a registry that aggregates the tools of
//! several servers.
//!
//! ```no_run
//! use std::sync::Arc;
//! use novidia_mcp::{McpClient, ServerConfig, StdioConfig};
//!
//! # async fn example() -> novidia_mcp::McpResult<()> {
//! let config = ServerConfig::Stdio(StdioConfig {
//!     command: "my-mcp-server".to_string(),
//!     ..StdioConfig::default()
//! });
//! let transport = config.build_transport()?;
//! let client = McpClient::new(Arc::clone(&transport));
//! client.connect().await?;
//! for tool in client.list_tools().await? {
//!     println!("{}", tool.name);
//! }
//! client.close().await?;
//! # Ok(())
//! # }
//! ```

#![forbid(unsafe_code)]
#![warn(missing_docs)]

pub mod client;
pub mod config;
pub mod error;
pub mod hash;
pub mod jsonrpc;
pub mod registry;
pub mod schema;
pub mod supervisor;
pub mod transport;
pub mod types;
pub mod yaml;

pub use client::{BoxFuture, McpClient, PermissionChecker, SamplingHandler, ToolsChangedHandler};
pub use config::{McpConfigFile, ServerConfig, ServerEntry};
pub use error::{McpError, McpResult};
pub use jsonrpc::{
    ErrorPayload, IncomingMessage, JSONRPC_VERSION, Notification, Request, RequestId,
    RequestIdGenerator, Response,
};
pub use registry::McpRegistry;
pub use schema::{JsonSchema, McpToolSchema};
pub use supervisor::{
    ConnectionState, FailureReason, McpConnection, RECONNECT_DEFAULTS, ReconnectPolicy,
};
pub use transport::{
    HttpConfig, HttpTransport, HttpTransportMode, McpTransport, StdioConfig, StdioFraming,
    StdioTransport,
};
pub use types::{
    CallToolResult, ClientCapabilities, CompleteResult, Completion, CompletionArgument,
    CompletionReference, ContentBlock, GetPromptResult, Implementation, InitializeResult,
    ListRootsResult, MessageRole, PROTOCOL_VERSION, Prompt, PromptArgument, PromptMessage,
    ReadResourceResult, Resource, ResourceContents, ResourceTemplate, Root, RootsCapability,
    SUPPORTED_PROTOCOL_VERSIONS, SamplingRequest, SamplingResponse, ServerCapabilities, Tool,
};
