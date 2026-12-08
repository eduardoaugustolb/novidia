//! Política de timeout das chamadas de tool.
//!
//! Equivalente ao plugin `guard/timeout-policy` do harness original: cada
//! tool roda com um orçamento de tempo e, quando o prazo vence, o resultado
//! substituto marca o erro com o código estável `TOOL_TIMEOUT`, sem
//! abandonar a promessa da tool.

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use novidia_agent::ToolRegistry;
use novidia_agent::tool::{Tool, ToolContext, ToolError, ToolOutput};
use serde_json::Value;

/// Código estável do timeout de tool.
pub const TOOL_TIMEOUT: &str = "TOOL_TIMEOUT";

/// Orçamento padrão de uma chamada de tool.
pub const DEFAULT_TOOL_TIMEOUT: Duration = Duration::from_secs(120);

/// Tool que aplica um orçamento de tempo à execução de outra tool.
pub struct TimeoutTool {
    tool: Arc<dyn Tool>,
    timeout: Duration,
}

impl TimeoutTool {
    /// Embrulha uma tool com um orçamento de tempo.
    pub fn new(tool: Arc<dyn Tool>, timeout: Duration) -> Self {
        Self { tool, timeout }
    }
}

#[async_trait]
impl Tool for TimeoutTool {
    fn name(&self) -> &str {
        self.tool.name()
    }

    fn description(&self) -> &str {
        self.tool.description()
    }

    fn parameters_schema(&self) -> Value {
        self.tool.parameters_schema()
    }

    fn requires_approval(&self) -> bool {
        self.tool.requires_approval()
    }

    async fn execute(
        &self,
        arguments: Value,
        context: ToolContext,
    ) -> Result<ToolOutput, ToolError> {
        let millis = self.timeout.as_millis() as u64;
        match tokio::time::timeout(self.timeout, self.tool.execute(arguments, context)).await {
            Ok(result) => result,
            Err(_) => Err(timeout_error(millis)),
        }
    }
}

/// The error substituted when the deadline of a tool call wins.
pub fn timeout_error(millis: u64) -> ToolError {
    let message = format!("tool call timed out after {millis}ms");
    let mut metadata = serde_json::Map::new();
    metadata.insert("code".to_string(), Value::String(TOOL_TIMEOUT.to_owned()));
    ToolError::new(message).with_metadata(metadata)
}

/// Registers a copy of every tool of the registry with a time budget.
///
/// The original registrations are removed, so the agent only sees the
/// wrapped tools.
pub fn apply_timeout(registry: &ToolRegistry, timeout: Duration) -> Result<usize, ToolError> {
    apply_timeout_except(registry, timeout, &[])
}

/// Registers a time budget on every tool except the listed ones.
///
/// Blocking tools (for example the question tool, which waits for the user)
/// keep their own deadline so the budget of a regular call does not cut the
/// interaction short.
pub fn apply_timeout_except(
    registry: &ToolRegistry,
    timeout: Duration,
    exempt: &[&str],
) -> Result<usize, ToolError> {
    let tools = registry.list();
    let mut registered = 0;
    for tool in tools {
        if exempt.contains(&tool.name()) {
            continue;
        }
        registry.unregister(tool.name());
        registry
            .register(Arc::new(TimeoutTool::new(tool, timeout)))
            .map_err(|error| ToolError::new(error.to_string()))?;
        registered += 1;
    }
    Ok(registered)
}
