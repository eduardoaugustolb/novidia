//! Política de timeout das chamadas de tool.
//!
//! Equivalente ao plugin `guard/timeout-policy` do harness original: cada
//! tool roda com um orçamento de tempo e, quando o prazo vence, a tarefa é
//! abortada e aguardada (reaped) antes de devolver o erro estável
//! `TOOL_TIMEOUT` — nada fica órfão nem silenciosamente abandonado.

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use ivvo_agent::ToolRegistry;
use ivvo_agent::tool::{Tool, ToolContext, ToolError, ToolOutput};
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
        let tool = Arc::clone(&self.tool);
        let mut handle = tokio::spawn(async move { tool.execute(arguments, context).await });
        match tokio::time::timeout(self.timeout, &mut handle).await {
            Ok(Ok(result)) => result,
            Ok(Err(join_error)) => Err(ToolError::new(format!("tool task failed: {join_error}"))),
            Err(_) => {
                handle.abort();
                let _ = (&mut handle).await;
                Err(timeout_error(millis))
            }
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

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, Ordering};

    use super::*;
    use ivvo_agent::CancellationToken;

    struct DropGuard(Arc<AtomicBool>);

    impl Drop for DropGuard {
        fn drop(&mut self) {
            self.0.store(true, Ordering::SeqCst);
        }
    }

    struct PendingTool {
        dropped: Arc<AtomicBool>,
    }

    #[async_trait]
    impl Tool for PendingTool {
        fn name(&self) -> &str {
            "pending"
        }

        fn description(&self) -> &str {
            "nunca termina"
        }

        fn parameters_schema(&self) -> Value {
            serde_json::json!({ "type": "object" })
        }

        async fn execute(
            &self,
            _arguments: Value,
            _context: ToolContext,
        ) -> Result<ToolOutput, ToolError> {
            let _guard = DropGuard(Arc::clone(&self.dropped));
            std::future::pending::<()>().await;
            unreachable!()
        }
    }

    #[tokio::test]
    async fn timeout_aborta_e_colhe_a_tarefa() {
        let dropped = Arc::new(AtomicBool::new(false));
        let tool = TimeoutTool::new(
            Arc::new(PendingTool {
                dropped: Arc::clone(&dropped),
            }),
            Duration::from_millis(25),
        );
        let context = ToolContext::new("call-1", CancellationToken::new());
        let error = tool
            .execute(serde_json::json!({}), context)
            .await
            .expect_err("deve estourar o prazo");
        assert_eq!(
            error.metadata.get("code"),
            Some(&Value::String(TOOL_TIMEOUT.to_owned()))
        );
        assert!(
            dropped.load(Ordering::SeqCst),
            "a tarefa abortada deve ser encerrada antes do retorno"
        );
    }
}
