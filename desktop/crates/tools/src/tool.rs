use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::context::ToolContext;
use crate::error::Result;

#[derive(Clone, Debug, Serialize)]
pub struct ToolOutput {
    /// Canonical, lossless JSON result for programmatic consumers.
    pub data: Value,
    /// Model-facing text rendering of the result.
    pub content: String,
}

impl ToolOutput {
    pub fn new(data: Value, content: impl Into<String>) -> Self {
        Self {
            data,
            content: content.into(),
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct ToolSchema {
    pub name: String,
    pub description: String,
    pub input_schema: Value,
}

#[async_trait]
pub trait Tool: Send + Sync {
    fn name(&self) -> &str;
    fn description(&self) -> &str;
    fn input_schema(&self) -> Value;
    async fn call(&self, args: Value, ctx: &ToolContext) -> Result<ToolOutput>;
}
