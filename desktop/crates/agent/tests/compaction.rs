//! Compaction and schema-validation tests.

mod common;

use std::sync::Arc;

use async_trait::async_trait;
use common::FakeProvider;
use novidia_agent::{
    ChatMessage, ChatProvider, CompactionConfig, Compactor, MemorySession, ProviderEvent,
    SessionSink, Summarizer,
};
use serde_json::json;

struct FixedSummarizer;

#[async_trait]
impl Summarizer for FixedSummarizer {
    async fn summarize(
        &self,
        _messages: &[ChatMessage],
    ) -> Result<String, novidia_agent::CompactionError> {
        Ok("resumo do histórico".to_owned())
    }
}

#[tokio::test]
async fn compaction_replaces_old_messages_and_keeps_recent_ones() {
    let session = MemorySession::new();
    for index in 0..10 {
        session
            .append(ChatMessage::user(format!(
                "mensagem {index} {}",
                "x".repeat(200)
            )))
            .await
            .expect("append message");
    }

    let compactor = Compactor::new(
        CompactionConfig {
            max_context_tokens: 100,
            keep_recent_messages: 3,
            model: None,
        },
        Some(Arc::new(FixedSummarizer)),
    );

    let outcome = compactor
        .compact_if_needed(&session, None)
        .await
        .expect("compaction succeeds");

    assert!(outcome.compacted);
    assert_eq!(outcome.compacted_messages, 7);
    assert_eq!(outcome.summary.as_deref(), Some("resumo do histórico"));

    let messages = session.messages();
    assert_eq!(messages.len(), 4);
    assert!(messages[0].text().contains("resumo do histórico"));
    assert!(messages[1].text().contains("mensagem 7"));
    assert!(messages[3].text().contains("mensagem 9"));
}

#[tokio::test]
async fn compaction_is_skipped_below_the_limit() {
    let session = MemorySession::new();
    session
        .append(ChatMessage::user("curta"))
        .await
        .expect("append message");

    let compactor = Compactor::new(CompactionConfig::default(), Some(Arc::new(FixedSummarizer)));
    let outcome = compactor
        .compact_if_needed(&session, None)
        .await
        .expect("compaction succeeds");

    assert!(!outcome.compacted);
    assert_eq!(session.messages().len(), 1);
}

#[tokio::test]
async fn default_summarizer_uses_the_provider() {
    let session = MemorySession::new();
    for index in 0..6 {
        session
            .append(ChatMessage::user(format!(
                "mensagem {index} {}",
                "y".repeat(200)
            )))
            .await
            .expect("append message");
    }

    let fake = Arc::new(FakeProvider::new(vec![vec![ProviderEvent::TextDelta {
        text: "resumo gerado pelo modelo".to_owned(),
    }]]));
    let provider: Arc<dyn ChatProvider> = fake.clone();

    let compactor = Compactor::new(
        CompactionConfig {
            max_context_tokens: 50,
            keep_recent_messages: 2,
            model: None,
        },
        None,
    );

    let outcome = compactor
        .compact_if_needed(&session, Some(&provider))
        .await
        .expect("compaction succeeds");

    assert!(outcome.compacted);
    assert_eq!(
        outcome.summary.as_deref(),
        Some("resumo gerado pelo modelo")
    );
    assert_eq!(fake.request_count(), 1);
    assert_eq!(session.messages().len(), 3);
}

#[test]
fn arguments_are_validated_against_the_schema() {
    let schema = json!({
        "type": "object",
        "properties": {
            "path": { "type": "string", "minLength": 2 },
            "depth": { "type": "integer", "minimum": 1, "maximum": 5 }
        },
        "required": ["path"],
        "additionalProperties": false
    });

    let error = novidia_agent::parse_tool_arguments("read", r#"{"depth": 9}"#, &schema)
        .expect_err("missing required field");
    assert!(error.to_string().contains("path"));
    assert!(error.to_string().contains("obrigatório"));

    let error =
        novidia_agent::parse_tool_arguments("read", r#"{"path": "a", "depth": 9}"#, &schema)
            .expect_err("value out of range");
    assert!(error.to_string().contains("máximo"));

    let error =
        novidia_agent::parse_tool_arguments("read", r#"{"path": "a", "extra": 1}"#, &schema)
            .expect_err("additional property rejected");
    assert!(error.to_string().contains("não permitido"));

    let error = novidia_agent::parse_tool_arguments("read", "não é json", &schema)
        .expect_err("invalid json rejected");
    assert!(error.to_string().contains("JSON"));

    let value = novidia_agent::parse_tool_arguments("read", r#"{"path": "ok"}"#, &schema)
        .expect("valid arguments");
    assert_eq!(value, json!({ "path": "ok" }));
}

#[tokio::test]
async fn compaction_never_splits_tool_call_and_result_pairs() {
    let session = MemorySession::new();
    session
        .append(ChatMessage::user("tarefa"))
        .await
        .expect("append");
    session
        .append(ChatMessage::assistant("vou ler"))
        .await
        .expect("append");
    session
        .append(ChatMessage::new(
            novidia_agent::Role::Assistant,
            vec![novidia_agent::ContentBlock::ToolCall {
                call: novidia_agent::ToolCall::new("c1", "read_file", json!({"path": "a.rs"})),
            }],
        ))
        .await
        .expect("append");
    session
        .append(ChatMessage::tool_result(novidia_agent::ToolCallResult::success(
            "c1",
            vec![novidia_agent::ContentBlock::text("conteudo")],
        )))
        .await
        .expect("append");

    let compactor = Compactor::new(
        CompactionConfig {
            max_context_tokens: 1,
            keep_recent_messages: 1,
            model: None,
        },
        Some(Arc::new(FixedSummarizer)),
    );

    let outcome = compactor
        .compact_if_needed(&session, None)
        .await
        .expect("compacts safely");
    assert!(outcome.compacted);
    let msgs = session.messages();
    assert_eq!(msgs.len(), 3);
    assert_eq!(msgs[1].role, novidia_agent::Role::Assistant);
    assert_eq!(msgs[2].role, novidia_agent::Role::Tool);
}

#[tokio::test]
async fn overflow_summary_keeps_turn_instructions_out_of_storage_and_in_retry() {
    use novidia_agent::{AgentLoop, AgentLoopConfig, ApprovalPolicy, ProviderError};

    let session = MemorySession::new();
    for text in ["Anterior", "Pedido atual"] {
        session.append(ChatMessage::user(text)).await.expect("append");
    }
    let provider = Arc::new(FakeProvider::scripted(
        [
            vec![Err(ProviderError::Request("context_length".into()))],
            vec![
                Ok(ProviderEvent::TextDelta { text: "Plano".into() }),
                Ok(ProviderEvent::Done),
            ],
        ].into(),
    ));
    let compactor = Compactor::new(
        CompactionConfig {
            max_context_tokens: 1000,
            keep_recent_messages: 1,
            model: None,
        },
        Some(Arc::new(FixedSummarizer)),
    );
    AgentLoop::new(
        Arc::new(session.clone()),
        provider.clone(),
        Default::default(),
        ApprovalPolicy::Auto,
    )
    .with_compactor(compactor)
    .with_config(AgentLoopConfig {
        goal: Some("Validar".into()),
        plan_mode: true,
        ..Default::default()
    })
    .run()
    .await
    .expect("retry");
    let requests = provider.requests();
    let retry = &requests[1].messages;
    assert!(retry[0].text().contains("resumo do histórico"));
    assert_eq!(retry[1].text(), "Pedido atual");
    assert!(retry[2].text().contains("Plan mode"));
    assert!(retry[3].text().contains("Objetivo atual da sessão: Validar"));
    let stored = session.history().await.expect("history");
    assert_eq!(stored.len(), 3);
    assert_eq!(stored[1].text(), "Pedido atual");
    assert_eq!(stored[2].text(), "Plano");
}
