//! LLM adapter layer of the NOVIDIA Harness clone.
//!
//! The crate exposes one [`LlmAdapter`] trait and the adapters that implement
//! it: OpenAI-compatible APIs, Anthropic-compatible APIs and the local NVIDIA
//! Playground proxy.

mod anthropic;
mod error;
mod http;
mod nvidia;
mod openai;
mod sse;
mod stream;
mod types;

use std::pin::Pin;

use async_trait::async_trait;
use futures::Stream;

pub use anthropic::AnthropicAdapter;
pub use error::{LlmError, LlmResult};
pub use http::{AdapterConfig, RetryPolicy};
pub use nvidia::NvidiaPlaygroundAdapter;
pub use openai::OpenAiAdapter;
pub use sse::{SseDecoder, SseEvent};
pub use types::{
    ChatRequest, Message, MessageRole, ModelInfo, ReasoningEffort, StreamEvent, ToolCall,
    ToolDefinition, Usage,
};

/// Stream of items returned by an adapter.
pub type BoxStream<'a, T> = Pin<Box<dyn Stream<Item = T> + Send + 'a>>;

/// A provider adapter able to list models and stream a chat completion.
#[async_trait]
pub trait LlmAdapter: Send + Sync {
    /// Stable identifier of the adapter.
    fn id(&self) -> &str;

    /// Lists the models exposed by the provider.
    async fn models(&self) -> LlmResult<Vec<ModelInfo>>;

    /// Starts a chat completion and returns its event stream.
    async fn stream(&self, request: ChatRequest) -> LlmResult<BoxStream<'static, StreamEvent>>;
}
