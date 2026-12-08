use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use novidia_team::{
    AgentId, CancelToken, ContextItem, ContextItemKind, Subagent, SubagentOutput, SubagentRegistry,
    SubagentRequest, SubagentRunner, SubagentSpec, SubagentStatus,
};

struct RecordingRunner {
    seen: Mutex<Vec<SubagentRequest>>,
}

#[async_trait]
impl SubagentRunner for RecordingRunner {
    async fn run(
        &self,
        request: SubagentRequest,
    ) -> Result<SubagentOutput, novidia_team::TeamError> {
        let name = request.name.clone();
        self.seen.lock().expect("lock").push(request);
        Ok(SubagentOutput {
            text: format!("saída de {name}"),
            structured: None,
            tool_calls: vec![],
        })
    }
}

struct WaitingRunner;

#[async_trait]
impl SubagentRunner for WaitingRunner {
    async fn run(
        &self,
        request: SubagentRequest,
    ) -> Result<SubagentOutput, novidia_team::TeamError> {
        request.cancel.cancelled().await;
        Err(novidia_team::TeamError::Cancelled)
    }
}

struct StructuredRunner;

#[async_trait]
impl SubagentRunner for StructuredRunner {
    async fn run(
        &self,
        _request: SubagentRequest,
    ) -> Result<SubagentOutput, novidia_team::TeamError> {
        Ok(SubagentOutput {
            text: "pronto".into(),
            structured: Some(serde_json::json!({"resposta": "ok"})),
            tool_calls: vec![],
        })
    }
}

fn item(text: &str) -> ContextItem {
    ContextItem::new(ContextItemKind::History, text)
}

#[tokio::test]
async fn subagent_context_is_isolated_from_siblings() {
    let runner = Arc::new(RecordingRunner {
        seen: Mutex::new(Vec::new()),
    });

    let alpha = Subagent::spawn(
        runner.clone(),
        SubagentSpec::new("alpha", "tarefa alpha").with_context(vec![item("contexto alpha")]),
    );
    let beta = Subagent::spawn(
        runner.clone(),
        SubagentSpec::new("beta", "tarefa beta").with_context(vec![item("contexto beta")]),
    );

    alpha.join().await.expect("alpha");
    beta.join().await.expect("beta");

    let seen = runner.seen.lock().expect("lock").clone();
    assert_eq!(seen.len(), 2);

    let alpha_request = seen
        .iter()
        .find(|request| request.name == "alpha")
        .expect("pedido do alpha");
    let beta_request = seen
        .iter()
        .find(|request| request.name == "beta")
        .expect("pedido do beta");

    assert_eq!(alpha_request.context.len(), 1);
    assert_eq!(alpha_request.context[0].content, "contexto alpha");
    assert_eq!(beta_request.context[0].content, "contexto beta");
}

#[tokio::test]
async fn registry_keeps_contexts_separate() {
    let runner = Arc::new(RecordingRunner {
        seen: Mutex::new(Vec::new()),
    });
    let registry = SubagentRegistry::new();

    let alpha = Arc::new(Subagent::spawn(
        runner.clone(),
        SubagentSpec::new("alpha", "tarefa alpha").with_context(vec![item("alpha-1")]),
    ));
    let beta = Arc::new(Subagent::spawn(
        runner.clone(),
        SubagentSpec::new("beta", "tarefa beta").with_context(vec![item("beta-1")]),
    ));
    registry.register(alpha).expect("registro do alpha");
    registry.register(beta).expect("registro do beta");

    registry
        .push_context("alpha", item("alpha-2"))
        .expect("push de contexto");

    let alpha_context = registry.get("alpha").expect("alpha registrado").context();
    let beta_context = registry.get("beta").expect("beta registrado").context();

    assert_eq!(alpha_context.len(), 2);
    assert_eq!(beta_context.len(), 1);
    assert_eq!(alpha_context[1].content, "alpha-2");
}

#[tokio::test]
async fn subagent_can_be_cancelled() {
    let subagent = Subagent::spawn(
        Arc::new(WaitingRunner),
        SubagentSpec::new("espera", "tarefa longa"),
    );

    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    subagent.cancel();
    let error = subagent.join().await.expect_err("execução cancelada");
    assert!(matches!(error, novidia_team::TeamError::Cancelled));
    assert_eq!(subagent.status(), SubagentStatus::Cancelled);
}

#[tokio::test]
async fn structured_output_is_validated() {
    let schema = serde_json::json!({
        "type": "object",
        "properties": {"resposta": {"type": "string"}},
        "required": ["resposta"],
        "additionalProperties": false
    });

    let subagent = Subagent::spawn(
        Arc::new(StructuredRunner),
        SubagentSpec::new("estruturado", "responder").with_output_schema(schema),
    );

    let result = subagent.join().await.expect("resultado");
    assert_eq!(result.status, SubagentStatus::Completed);
    assert_eq!(
        result.structured,
        Some(serde_json::json!({"resposta": "ok"}))
    );
}

#[tokio::test]
async fn invalid_structured_output_is_rejected() {
    let schema = serde_json::json!({
        "type": "object",
        "properties": {"resposta": {"type": "number"}},
        "required": ["resposta"]
    });

    let subagent = Subagent::spawn(
        Arc::new(StructuredRunner),
        SubagentSpec::new("estruturado", "responder").with_output_schema(schema),
    );

    let error = subagent.join().await.expect_err("saída inválida");
    assert!(matches!(
        error,
        novidia_team::TeamError::InvalidStructuredOutput(_)
    ));
}

#[tokio::test]
async fn cancel_token_is_shared_between_clones() {
    let token = CancelToken::new();
    let clone = token.clone();
    assert!(!token.is_cancelled());
    clone.cancel();
    assert!(token.is_cancelled());
    token.cancelled().await;
}

#[test]
fn agent_id_is_stable() {
    let id = AgentId::new("lead");
    assert_eq!(id.as_str(), "lead");
    assert_eq!(id.to_string(), "lead");
}
