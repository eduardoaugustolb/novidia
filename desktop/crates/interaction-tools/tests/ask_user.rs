//! Testes da tool `ask_user` e do fluxo de resposta.

use std::sync::Arc;

use novidia_agent::{CancellationToken, Tool, ToolContext, ToolRegistry};
use novidia_interaction_tools::{
    Answer, AnswerItem, AskUserTool, ChannelQuestionSink, InteractionError, QuestionSink,
    ask_approval,
};
use novidia_team::interaction::{ApprovalOutcome, ApprovalRequest, InteractionMode};
use serde_json::{Value, json};

fn context(token: CancellationToken) -> ToolContext {
    ToolContext::new("call-ask", token)
}

fn arguments() -> Value {
    json!({
        "questions": [{
            "id": "q1",
            "question": "Qual ambiente devo usar?",
            "header": "Ambiente",
            "options": [
                {"label": "produção", "description": "ambiente de produção"},
                {"label": "homologação"}
            ]
        }]
    })
}

#[tokio::test]
async fn ask_user_forwards_the_optional_timeout_to_the_sink() {
    let (sink, channel) = ChannelQuestionSink::channel();
    let tool = AskUserTool::new(Arc::new(sink));

    let handle = tokio::spawn(async move {
        let mut arguments = arguments();
        arguments["timeout"] = json!(45);
        tool.execute(arguments, context(CancellationToken::new()))
            .await
    });

    let request = channel.recv().await.expect("pergunta recebida");
    assert_eq!(request.timeout, Some(45));

    channel
        .respond(Answer::new(vec![AnswerItem::new(
            "q1",
            vec!["homologação".to_string()],
        )]))
        .expect("resposta enviada");

    handle
        .await
        .expect("tarefa concluída")
        .expect("execução da tool");
}

#[tokio::test]
async fn ask_user_asks_the_question_and_returns_the_answer() {
    let (sink, channel) = ChannelQuestionSink::channel();
    let tool = AskUserTool::new(Arc::new(sink));

    let handle = tokio::spawn(async move {
        tool.execute(arguments(), context(CancellationToken::new()))
            .await
    });

    let request = channel.recv().await.expect("pergunta recebida");
    assert_eq!(request.questions.len(), 1);
    assert_eq!(request.questions[0].id, "q1");
    assert_eq!(request.questions[0].options.len(), 2);
    assert_eq!(request.questions[0].options[0].label, "produção");

    channel
        .respond(Answer::new(vec![AnswerItem::new(
            "q1",
            vec!["homologação".to_string()],
        )]))
        .expect("resposta enviada");

    let output = handle
        .await
        .expect("tarefa concluída")
        .expect("execução da tool");
    let text = output
        .content
        .first()
        .and_then(|block| match block {
            novidia_agent::ContentBlock::Text { text } => Some(text.clone()),
            _ => None,
        })
        .expect("conteúdo textual");
    let payload: Value = serde_json::from_str(&text).expect("json da resposta");
    assert_eq!(payload["answers"][0]["id"], "q1");
    assert_eq!(payload["answers"][0]["selected"][0], "homologação");
}

#[tokio::test]
async fn ask_user_reports_cancellation_before_the_question() {
    let (sink, _channel) = ChannelQuestionSink::channel();
    let tool = AskUserTool::new(Arc::new(sink));
    let token = CancellationToken::new();
    token.cancel();

    let result = tool.execute(arguments(), context(token)).await;
    let error = result.expect_err("execução cancelada");
    assert!(
        error.message.contains("cancelada"),
        "mensagem: {}",
        error.message
    );
}

#[tokio::test]
async fn ask_user_cancellation_while_waiting_stops_the_call() {
    let (sink, channel) = ChannelQuestionSink::channel();
    let tool = AskUserTool::new(Arc::new(sink));
    let token = CancellationToken::new();

    let handle = {
        let token = token.clone();
        tokio::spawn(async move { tool.execute(arguments(), context(token)).await })
    };

    let _request = channel.recv().await.expect("pergunta recebida");
    token.cancel();

    let result = handle.await.expect("tarefa concluída");
    let error = result.expect_err("execução cancelada");
    assert!(
        error.message.contains("cancelada"),
        "mensagem: {}",
        error.message
    );
}

#[tokio::test]
async fn ask_user_rejects_invalid_arguments() {
    let (sink, _channel) = ChannelQuestionSink::channel();
    let tool = AskUserTool::new(Arc::new(sink));

    let empty = tool
        .execute(json!({"questions": []}), context(CancellationToken::new()))
        .await;
    assert!(empty.is_err(), "lista de perguntas vazia deve falhar");

    let missing = tool
        .execute(json!({}), context(CancellationToken::new()))
        .await;
    assert!(missing.is_err(), "campo ausente deve falhar");

    let incomplete = tool
        .execute(
            json!({"questions": [{"id": "q1"}]}),
            context(CancellationToken::new()),
        )
        .await;
    assert!(incomplete.is_err(), "pergunta sem texto deve falhar");
}

#[tokio::test]
async fn ask_user_propagates_sink_failure() {
    struct FailingSink;

    #[async_trait::async_trait]
    impl QuestionSink for FailingSink {
        async fn ask(
            &self,
            _request: novidia_interaction_tools::QuestionRequest,
            _context: &ToolContext,
        ) -> Result<Answer, InteractionError> {
            Err(InteractionError::Sink("interface offline".to_string()))
        }
    }

    let tool = AskUserTool::new(Arc::new(FailingSink));
    let result = tool
        .execute(arguments(), context(CancellationToken::new()))
        .await;
    let error = result.expect_err("falha do respondente");
    assert!(
        error.message.contains("interface offline"),
        "mensagem: {}",
        error.message
    );
}

#[tokio::test]
async fn ask_user_rejects_mismatched_answers() {
    let (sink, channel) = ChannelQuestionSink::channel();
    let tool = AskUserTool::new(Arc::new(sink));

    let handle = tokio::spawn(async move {
        tool.execute(arguments(), context(CancellationToken::new()))
            .await
    });
    let _request = channel.recv().await.expect("pergunta recebida");
    channel
        .respond(Answer::new(vec![AnswerItem::new(
            "outra",
            vec!["x".to_string()],
        )]))
        .expect("resposta enviada");

    let result = handle.await.expect("tarefa concluída");
    assert!(result.is_err(), "resposta com id desconhecido deve falhar");
}

#[tokio::test]
async fn register_tools_registers_the_ask_user_tool_once() {
    let (sink, _channel) = ChannelQuestionSink::channel();
    let tool = AskUserTool::new(Arc::new(sink));
    let registry = ToolRegistry::new();

    let registered = tool.register_tools(&registry).expect("registro da tool");
    assert_eq!(registered, 1);
    assert!(registry.get("ask_user").is_some());

    let duplicate = tool.register_tools(&registry);
    assert!(matches!(
        duplicate,
        Err(InteractionError::ToolRegistration(_))
    ));
}

#[tokio::test]
async fn ask_user_is_denied_in_read_only_mode() {
    let (sink, _channel) = ChannelQuestionSink::channel();
    let tool = AskUserTool::new(Arc::new(sink)).with_interaction_mode(InteractionMode::ReadOnly);

    let result = tool
        .execute(arguments(), context(CancellationToken::new()))
        .await;
    let error = result.expect_err("execução negada");
    assert!(
        error.message.contains("somente_leitura"),
        "mensagem: {}",
        error.message
    );
}

#[tokio::test]
async fn ask_approval_reuses_the_team_approval_contract() {
    let (sink, channel) = ChannelQuestionSink::channel();
    let request = ApprovalRequest {
        id: "req-1".to_string(),
        tool: "write_file".to_string(),
        arguments: json!({}),
        path: None,
        command: None,
        agent: None,
        reason: "a ferramenta write_file precisa de aprovação".to_string(),
    };

    let handle = tokio::spawn(async move {
        ask_approval(&sink, request, &context(CancellationToken::new())).await
    });

    let pending = channel.recv().await.expect("pergunta recebida");
    assert_eq!(pending.questions[0].id, "approval");
    channel
        .respond(Answer::new(vec![AnswerItem::new(
            "approval",
            vec!["permitir".to_string()],
        )]))
        .expect("resposta enviada");

    let outcome = handle.await.expect("tarefa concluída").expect("aprovação");
    assert_eq!(outcome, ApprovalOutcome::Allowed);
}
