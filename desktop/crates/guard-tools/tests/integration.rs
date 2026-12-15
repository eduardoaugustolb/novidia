//! Testes de integração do adaptador `ReminderTool` com o `ivvo-agent`.

use std::sync::Arc;

use ivvo_agent::cancel::CancellationToken;
use ivvo_agent::tool::{Tool, ToolContext, ToolError, ToolOutput};
use ivvo_guard_tools::{
    Config, REMINDER_METADATA_KEY, ReminderKind, RepeatToolReminder, shared, wrap,
};
use serde_json::{Value, json};

struct ProbeTool;

#[async_trait::async_trait]
impl Tool for ProbeTool {
    fn name(&self) -> &str {
        "probe"
    }

    fn description(&self) -> &str {
        "tool de teste"
    }

    fn parameters_schema(&self) -> Value {
        json!({"type": "object"})
    }

    async fn execute(
        &self,
        _arguments: Value,
        _context: ToolContext,
    ) -> Result<ToolOutput, ToolError> {
        Ok(ToolOutput::text("ok"))
    }
}

#[tokio::test]
async fn tool_envolta_publica_o_lembrete_no_metadata() {
    let reminder = RepeatToolReminder::new(Config::default()).expect("configuração válida");
    let state = shared(reminder);
    let tool = wrap(Arc::new(ProbeTool), Arc::clone(&state));
    let context = ToolContext::new("call-1", CancellationToken::new());

    for _ in 0..2 {
        let output = tool
            .execute(json!({"q": 1}), context.clone())
            .await
            .expect("tool executa");
        assert!(output.metadata.get(REMINDER_METADATA_KEY).is_none());
        assert!(output.metadata.is_empty());
    }

    let output = tool
        .execute(json!({"q": 1}), context)
        .await
        .expect("tool executa");
    let text = output
        .metadata
        .get(REMINDER_METADATA_KEY)
        .and_then(Value::as_str)
        .expect("lembrete no metadata");
    assert!(text.contains("repetindo exatamente a mesma chamada"));
    // O lembrete também precisa estar no conteúdo visível ao modelo; só
    // metadata é descartado na serialização para o provedor.
    let visible = output
        .content
        .iter()
        .map(|block| match block {
            ivvo_agent::types::ContentBlock::Text { text } => text.clone(),
            _ => String::new(),
        })
        .collect::<String>();
    assert!(
        visible.contains("repetindo exatamente a mesma chamada"),
        "lembrete ausente do conteúdo visível: {visible}"
    );
    assert_eq!(
        output.metadata.get("repeat_tool_reminder_count"),
        Some(&json!(3))
    );
}

#[tokio::test]
async fn argumentos_diferentes_nao_disparam_o_lembrete() {
    let reminder = RepeatToolReminder::new(Config::default()).expect("configuração válida");
    let state = shared(reminder);
    let probe = wrap(Arc::new(ProbeTool), Arc::clone(&state));
    let context = ToolContext::new("call-1", CancellationToken::new());

    for q in 1..=3 {
        let output = probe
            .execute(json!({"q": q}), context.clone())
            .await
            .expect("tool executa");
        assert!(output.metadata.get(REMINDER_METADATA_KEY).is_none());
    }
    let guard = state.lock().await;
    assert_eq!(guard.current_count(), 1);
}

#[test]
fn lembrete_exposto_tem_tipo_e_resumo() {
    let mut reminder = RepeatToolReminder::new(Config::default()).expect("configuração válida");
    assert!(reminder.observe("probe", &json!({})).is_none());
    assert!(reminder.observe("probe", &json!({})).is_none());
    let emitted = reminder.observe("probe", &json!({})).expect("lembrete");
    assert_eq!(emitted.kind, ReminderKind::Gentle);
    assert_eq!(emitted.summary, "probe × 3");
    assert_eq!(emitted.arguments_preview, "{}");
}
