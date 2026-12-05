use std::sync::Arc;
use std::time::Duration;

use novidia_agent::{CancellationToken, Tool, ToolContext, ToolOutput, ToolRegistry};
use novidia_runtime::timeout::{DEFAULT_TOOL_TIMEOUT, TOOL_TIMEOUT, apply_timeout};
use serde_json::{Value, json};

/// Tool that never finishes, to exercise the deadline.
struct SlowTool;

#[async_trait::async_trait]
impl Tool for SlowTool {
    fn name(&self) -> &str {
        "lenta"
    }

    fn description(&self) -> &str {
        "tool que nunca termina"
    }

    fn parameters_schema(&self) -> Value {
        json!({ "type": "object" })
    }

    async fn execute(
        &self,
        _arguments: Value,
        _context: ToolContext,
    ) -> Result<ToolOutput, novidia_agent::ToolError> {
        std::future::pending::<()>().await;
        Ok(ToolOutput::text("nunca chega"))
    }
}

/// Tool that answers immediately.
struct FastTool;

#[async_trait::async_trait]
impl Tool for FastTool {
    fn name(&self) -> &str {
        "rapida"
    }

    fn description(&self) -> &str {
        "tool que responde na hora"
    }

    fn parameters_schema(&self) -> Value {
        json!({ "type": "object" })
    }

    async fn execute(
        &self,
        _arguments: Value,
        _context: ToolContext,
    ) -> Result<ToolOutput, novidia_agent::ToolError> {
        Ok(ToolOutput::text("pronto"))
    }
}

#[tokio::test]
async fn uma_tool_lenta_vira_erro_de_timeout() {
    let registry = ToolRegistry::new();
    registry
        .register(Arc::new(SlowTool))
        .expect("a tool é registrada");

    let wrapped =
        apply_timeout(&registry, Duration::from_millis(50)).expect("o timeout é aplicado");
    assert_eq!(wrapped, 1);

    let tool = registry.get("lenta").expect("a tool continua registrada");
    let error = tool
        .execute(
            json!({}),
            ToolContext::new("call-1", CancellationToken::new()),
        )
        .await
        .expect_err("a chamada vence o prazo");
    assert_eq!(
        error.metadata.get("code").and_then(Value::as_str),
        Some(TOOL_TIMEOUT)
    );
    assert!(error.message.contains("timed out"), "{}", error.message);
}

#[tokio::test]
async fn uma_tool_rapida_passa_pelo_timeout() {
    let registry = ToolRegistry::new();
    registry
        .register(Arc::new(FastTool))
        .expect("a tool é registrada");
    apply_timeout(&registry, Duration::from_secs(5)).expect("o timeout é aplicado");

    let tool = registry.get("rapida").expect("a tool continua registrada");
    let output = tool
        .execute(
            json!({}),
            ToolContext::new("call-1", CancellationToken::new()),
        )
        .await
        .expect("a chamada responde");
    assert_eq!(output.content.len(), 1);
}

#[test]
fn o_orcamento_padrao_e_de_dois_minutos() {
    assert_eq!(DEFAULT_TOOL_TIMEOUT, Duration::from_secs(120));
}
