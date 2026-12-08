//! JSON-RPC 2.0 message structures.
//!
//! The wire format is the one used by the Model Context Protocol: every
//! message carries `"jsonrpc": "2.0"`, requests carry a numeric or string
//! `id`, responses echo that `id`, and notifications carry no `id` at all.

use std::sync::atomic::{AtomicI64, Ordering};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::error::{McpError, McpResult};

/// The only JSON-RPC version the protocol uses.
pub const JSONRPC_VERSION: &str = "2.0";

/// Identifier of a JSON-RPC request.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(untagged)]
pub enum RequestId {
    /// Numeric identifier.
    Number(i64),
    /// String identifier.
    String(String),
}

impl RequestId {
    /// Render the identifier as a string, for logs and diagnostics.
    pub fn as_text(&self) -> String {
        match self {
            RequestId::Number(value) => value.to_string(),
            RequestId::String(value) => value.clone(),
        }
    }
}

impl std::fmt::Display for RequestId {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.as_text())
    }
}

/// A JSON-RPC request.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Request {
    /// Always `"2.0"`.
    pub jsonrpc: String,
    /// Correlation identifier.
    pub id: RequestId,
    /// Method name.
    pub method: String,
    /// Optional method parameters.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub params: Option<Value>,
}

impl Request {
    /// Build a request with the given identifier, method and parameters.
    pub fn new(id: RequestId, method: impl Into<String>, params: Option<Value>) -> Self {
        Request {
            jsonrpc: JSONRPC_VERSION.to_string(),
            id,
            method: method.into(),
            params,
        }
    }
}

/// A JSON-RPC notification: a request without an identifier.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Notification {
    /// Always `"2.0"`.
    pub jsonrpc: String,
    /// Method name.
    pub method: String,
    /// Optional method parameters.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub params: Option<Value>,
}

impl Notification {
    /// Build a notification for the given method and parameters.
    pub fn new(method: impl Into<String>, params: Option<Value>) -> Self {
        Notification {
            jsonrpc: JSONRPC_VERSION.to_string(),
            method: method.into(),
            params,
        }
    }
}

/// The error member of a JSON-RPC response.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ErrorPayload {
    /// JSON-RPC error code.
    pub code: i64,
    /// Human-readable message.
    pub message: String,
    /// Optional structured payload.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
}

/// A JSON-RPC response: either a result or an error.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Response {
    /// Always `"2.0"`.
    pub jsonrpc: String,
    /// Identifier of the request this response answers; absent for errors
    /// that could not be attributed to a request.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<RequestId>,
    /// Successful result.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    /// Failure.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<ErrorPayload>,
}

impl Response {
    /// Build a successful response.
    pub fn success(id: RequestId, result: Value) -> Self {
        Response {
            jsonrpc: JSONRPC_VERSION.to_string(),
            id: Some(id),
            result: Some(result),
            error: None,
        }
    }

    /// Build a failed response.
    pub fn failure(id: Option<RequestId>, error: ErrorPayload) -> Self {
        Response {
            jsonrpc: JSONRPC_VERSION.to_string(),
            id,
            result: None,
            error: Some(error),
        }
    }

    /// Whether the response carries an error.
    pub fn is_error(&self) -> bool {
        self.error.is_some()
    }

    /// The successful result, or the error as a typed failure.
    pub fn into_result(self) -> McpResult<Value> {
        if let Some(error) = self.error {
            return Err(McpError::from_rpc(error.code, error.message, error.data));
        }
        Ok(self.result.unwrap_or(Value::Null))
    }
}

/// Any message a peer may send.
#[derive(Debug, Clone, PartialEq)]
pub enum IncomingMessage {
    /// A response to one of our requests.
    Response(Response),
    /// A request from the peer, which we may have to answer.
    Request(Request),
    /// A notification from the peer.
    Notification(Notification),
}

impl IncomingMessage {
    /// Parse one raw JSON value into a message.
    pub fn parse(value: Value) -> McpResult<Self> {
        let object = value
            .as_object()
            .ok_or_else(|| McpError::Protocol(format!("message is not a JSON object: {value}")))?;
        let version = object
            .get("jsonrpc")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if version != JSONRPC_VERSION {
            return Err(McpError::Protocol(format!(
                "unsupported JSON-RPC version {version:?}, expected {JSONRPC_VERSION:?}"
            )));
        }
        let method = object.get("method").and_then(Value::as_str);
        let id = object.get("id");
        match (method, id) {
            (Some(method), None) => {
                let params = object.get("params").cloned();
                Ok(IncomingMessage::Notification(Notification {
                    jsonrpc: JSONRPC_VERSION.to_string(),
                    method: method.to_string(),
                    params,
                }))
            }
            (Some(method), Some(id)) => {
                let request_id = parse_id(id)?;
                let params = object.get("params").cloned();
                Ok(IncomingMessage::Request(Request {
                    jsonrpc: JSONRPC_VERSION.to_string(),
                    id: request_id,
                    method: method.to_string(),
                    params,
                }))
            }
            (None, _) => {
                let response: Response = serde_json::from_value(value)
                    .map_err(|error| McpError::Serialization(error.to_string()))?;
                Ok(IncomingMessage::Response(response))
            }
        }
    }
}

/// Parse a JSON-RPC identifier.
pub fn parse_id(value: &Value) -> McpResult<RequestId> {
    match value {
        Value::Number(number) => number
            .as_i64()
            .map(RequestId::Number)
            .ok_or_else(|| McpError::Protocol(format!("request id is not an integer: {value}"))),
        Value::String(text) => Ok(RequestId::String(text.clone())),
        other => Err(McpError::Protocol(format!(
            "request id has an unsupported type: {other}"
        ))),
    }
}

/// Monotonic request identifier generator.
///
/// Identifiers start at `1` and never repeat inside one client, which keeps
/// request logs readable and makes responses unambiguous.
#[derive(Debug)]
pub struct RequestIdGenerator {
    next: AtomicI64,
}

impl Default for RequestIdGenerator {
    fn default() -> Self {
        RequestIdGenerator::new()
    }
}

impl RequestIdGenerator {
    /// Create a generator whose first identifier is `1`.
    pub fn new() -> Self {
        RequestIdGenerator {
            next: AtomicI64::new(1),
        }
    }

    /// Return the next identifier.
    pub fn next_id(&self) -> RequestId {
        RequestId::Number(self.next.fetch_add(1, Ordering::Relaxed))
    }
}
