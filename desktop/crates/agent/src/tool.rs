//! Tool contract: description, JSON Schema of the parameters and async execution.

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use thiserror::Error;

use crate::cancel::CancellationToken;

/// Free-form metadata attached to a tool result.
pub type ToolMetadata = Map<String, Value>;

/// Structured output of a tool.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolOutput {
    /// Model-facing content.
    pub content: Vec<crate::types::ContentBlock>,
    /// Optional structured metadata (not shown to the model by default).
    #[serde(default)]
    pub metadata: ToolMetadata,
}

impl ToolOutput {
    pub fn text(text: impl Into<String>) -> Self {
        Self {
            content: vec![crate::types::ContentBlock::text(text)],
            metadata: ToolMetadata::new(),
        }
    }

    pub fn with_metadata(mut self, metadata: ToolMetadata) -> Self {
        self.metadata = metadata;
        self
    }
}

/// Failure raised by a tool implementation.
#[derive(Debug, Error)]
#[error("{message}")]
pub struct ToolError {
    pub message: String,
    pub metadata: ToolMetadata,
}

impl ToolError {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            metadata: ToolMetadata::new(),
        }
    }

    pub fn with_metadata(mut self, metadata: ToolMetadata) -> Self {
        self.metadata = metadata;
        self
    }
}

/// Context handed to a tool execution.
#[derive(Debug, Clone)]
pub struct ToolContext {
    pub call_id: String,
    pub cancellation: CancellationToken,
}

impl ToolContext {
    pub fn new(call_id: impl Into<String>, cancellation: CancellationToken) -> Self {
        Self {
            call_id: call_id.into(),
            cancellation,
        }
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancellation.is_cancelled()
    }
}

/// A callable tool.
///
/// The handler receives already parsed and validated arguments.
#[async_trait]
pub trait Tool: Send + Sync {
    /// Unique name exposed to the model.
    fn name(&self) -> &str;

    /// Description shown to the model.
    fn description(&self) -> &str;

    /// JSON Schema of the parameters object.
    fn parameters_schema(&self) -> Value;

    /// Whether the tool needs an approval before running.
    fn requires_approval(&self) -> bool {
        false
    }

    /// Executes the tool.
    async fn execute(
        &self,
        arguments: Value,
        context: ToolContext,
    ) -> Result<ToolOutput, ToolError>;
}
