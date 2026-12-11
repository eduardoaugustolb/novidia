//! Minimal LLM contract consumed by the agent loop.
//!
//! `novidia-llm` is still being implemented in parallel, so this crate owns
//! the trait it consumes. The expected integration surface is documented in
//! the crate report; once `novidia-llm` exposes the same shape, an adapter can
//! be added without changing the loop.

use async_trait::async_trait;
use futures::stream::BoxStream;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use thiserror::Error;

use crate::types::ToolCall;

/// Tool declaration sent to the model.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolSchema {
    pub name: String,
    pub description: String,
    /// JSON Schema object describing the parameters.
    pub parameters: Value,
}

/// One request sent to the model.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChatRequest {
    pub model: Option<String>,
    pub messages: Vec<crate::types::ChatMessage>,
    #[serde(default)]
    pub tools: Vec<ToolSchema>,
}

/// Token accounting reported by the provider.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Usage {
    pub prompt_tokens: u32,
    pub completion_tokens: u32,
}

/// Events streamed by a provider.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ProviderEvent {
    TextDelta { text: String },
    ToolCall { call: ToolCall },
    Usage { usage: Usage },
    Done,
}

/// Errors produced by the provider boundary.
#[derive(Debug, Error)]
pub enum ProviderError {
    #[error("Limite de saída do provedor ({0})")]
    OutputLimit(String),
    #[error("provider request failed: {0}")]
    Request(String),
    #[error("provider stream failed: {0}")]
    Stream(String),
}

/// Streaming chat provider.
///
/// Expected `novidia-llm` counterpart:
/// `async fn stream(&self, request: ChatRequest) -> Result<BoxStream<'static, ProviderEvent>, ProviderError>`.
#[async_trait]
pub trait ChatProvider: Send + Sync {
    /// Identifier of the adapter (for diagnostics and compaction metadata).
    fn id(&self) -> &str;

    /// Streams the answer to one request.
    async fn stream(
        &self,
        request: ChatRequest,
    ) -> Result<BoxStream<'static, Result<ProviderEvent, ProviderError>>, ProviderError>;
}
