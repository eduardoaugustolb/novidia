//! Testes de integração da compactação no runtime: poda antes da requisição,
//! comando de slash `/compact` e compactação automática por orçamento.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use ivvo_agent::SessionSink;
use ivvo_agent::types::{ChatMessage, ContentBlock, ToolCallResult};
use ivvo_compaction::{CompactionConfig, Compactor};
use ivvo_host::{EventPublisher, HostError, SessionEvent as HostSessionEvent};
use ivvo_runtime::{
    COMPACTED_EVENT, ContextCompactionSink, PRUNED_EVENT, SessionCompactionService,
    build_session_command_registry, command_context, default_pruner,
};
use ivvo_session::{CreateSessionOptions, MessageBlock, SessionStore};
use serde_json::Value;

#[derive(Default)]
struct RecordingPublisher {
    events: Mutex<Vec<(String, String, Value)>>,
}

impl RecordingPublisher {
    fn kinds(&self) -> Vec<String> {
        self.events
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .iter()
            .map(|(_, kind, _)| kind.clone())
            .collect()
    }

    fn data_of(&self, kind: &str) -> Option<Value> {
        self.events
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .iter()
            .find(|(_, event_kind, _)| event_kind == kind)
            .map(|(_, _, data)| data.clone())
    }
}

#[async_trait::async_trait]
impl EventPublisher for RecordingPublisher {
    async fn publish(
        &self,
        session_id: &str,
        kind: &str,
        data: Value,
    ) -> Result<HostSessionEvent, HostError> {
        self.events
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push((session_id.to_owned(), kind.to_owned(), data.clone()));
        Ok(HostSessionEvent {
            id: 1,
            session_id: session_id.to_owned(),
            kind: kind.to_owned(),
            data,
            created_at: chrono::Utc::now().to_rfc3339(),
        })
    }
}

async fn session_with_store() -> (SessionStore, String) {
    let store = SessionStore::open_in_memory().await.expect("store");
    let session = store
        .create_session(CreateSessionOptions::default())
        .await
        .expect("session");
    (store, session.id)
}

fn tool_result_message(call_id: &str, size: usize) -> ChatMessage {
    ChatMessage::tool_result(ToolCallResult::success(
        call_id,
        vec![ContentBlock::text("X".repeat(size))],
    ))
}

#[tokio::test]
async fn prunes_large_tool_results_before_the_model_request() {
    let (store, session_id) = session_with_store().await;
    let recorder = Arc::new(RecordingPublisher::default());
    let publisher: Arc<dyn EventPublisher> = recorder.clone();
    let sink = Arc::new(ivvo_runtime::StoreSessionSink::new(
        session_id.clone(),
        store.clone(),
        publisher.clone(),
    ));
    sink.append(ChatMessage::assistant("chamando a ferramenta"))
        .await
        .expect("append");
    sink.append(tool_result_message("call-1", 20_000))
        .await
        .expect("append");

    let compactor = Arc::new(Compactor::with_fallback(CompactionConfig::default()));
    let service = Arc::new(SessionCompactionService::new(
        store.clone(),
        session_id.clone(),
        compactor,
        Some(publisher.clone()),
    ));
    let sink = Arc::new(ContextCompactionSink::new(
        sink,
        default_pruner(),
        service,
        1_000_000,
    ));

    let history = sink.history().await.expect("history");
    let result = history
        .iter()
        .flat_map(|message| message.content.iter())
        .find_map(|block| match block {
            ContentBlock::ToolResult { result } => Some(result),
            _ => None,
        })
        .expect("tool result");

    assert_eq!(result.call_id, "call-1");
    assert!(result.text().contains("[... conteúdo podado ...]"));
    assert!(result.text().len() < 20_000);
    assert_eq!(result.metadata.get("pruned"), Some(&Value::Bool(true)));

    assert!(recorder.kinds().iter().any(|kind| kind == PRUNED_EVENT));
    let data = recorder.data_of(PRUNED_EVENT).expect("prune event");
    assert!(data.get("bytesSaved").and_then(Value::as_u64).unwrap_or(0) > 0);
    assert_eq!(data.get("items").and_then(Value::as_u64), Some(1));
}

#[tokio::test]
async fn small_tool_results_are_kept_untouched() {
    let (store, session_id) = session_with_store().await;
    let recorder = Arc::new(RecordingPublisher::default());
    let publisher: Arc<dyn EventPublisher> = recorder.clone();
    let sink = Arc::new(ivvo_runtime::StoreSessionSink::new(
        session_id.clone(),
        store.clone(),
        publisher.clone(),
    ));
    sink.append(tool_result_message("call-1", 32))
        .await
        .expect("append");

    let compactor = Arc::new(Compactor::with_fallback(CompactionConfig::default()));
    let service = Arc::new(SessionCompactionService::new(
        store.clone(),
        session_id.clone(),
        compactor,
        Some(publisher.clone()),
    ));
    let sink = Arc::new(ContextCompactionSink::new(
        sink,
        default_pruner(),
        service,
        1_000_000,
    ));

    let history = sink.history().await.expect("history");
    let result = history
        .iter()
        .flat_map(|message| message.content.iter())
        .find_map(|block| match block {
            ContentBlock::ToolResult { result } => Some(result),
            _ => None,
        })
        .expect("tool result");
    assert_eq!(result.text().len(), 32);
    assert!(!recorder.kinds().iter().any(|kind| kind == PRUNED_EVENT));
}

#[tokio::test]
async fn compact_command_replaces_the_persisted_history() {
    let (store, session_id) = session_with_store().await;
    let recorder = Arc::new(RecordingPublisher::default());
    let publisher: Arc<dyn EventPublisher> = recorder.clone();
    let sink = Arc::new(ivvo_runtime::StoreSessionSink::new(
        session_id.clone(),
        store.clone(),
        publisher.clone(),
    ));
    sink.append(ChatMessage::system("prompt do sistema"))
        .await
        .expect("append");
    sink.append(ChatMessage::user("primeira pergunta"))
        .await
        .expect("append");
    for index in 0..6 {
        sink.append(ChatMessage::assistant(format!("resposta {index}")))
            .await
            .expect("append");
    }

    let compactor = Arc::new(Compactor::with_fallback(CompactionConfig {
        keep_recent_messages: 2,
        preserve_system_prompt: true,
        preserve_user_messages: true,
    }));
    let service = Arc::new(SessionCompactionService::new(
        store.clone(),
        session_id.clone(),
        compactor,
        Some(publisher.clone()),
    ));
    let registry = build_session_command_registry(service).expect("registry");
    assert!(registry.resolve("/compact").is_some());

    let output = registry
        .execute("/compact", &command_context("call-1"))
        .await
        .expect("execute")
        .expect("command handled");
    assert!(output.contains("Histórico compactado"));

    let persisted = store.open_session(&session_id).await.expect("session");
    assert!(persisted.messages.len() < 8);
    let has_summary = persisted.messages.iter().any(|message| {
        message.blocks.iter().any(
            |block| matches!(block, MessageBlock::Text { text } if text.starts_with("Resumo da conversa anterior:")),
        )
    });
    assert!(has_summary, "o resumo deve substituir as mensagens antigas");
    let kept_middle = persisted.messages.iter().any(|message| {
        message.blocks.iter().any(
            |block| matches!(block, MessageBlock::Text { text } if text.contains("resposta 2")),
        )
    });
    assert!(!kept_middle, "as mensagens do meio devem sair do histórico");
    assert!(recorder.kinds().iter().any(|kind| kind == COMPACTED_EVENT));
}

#[tokio::test]
async fn compact_command_rejects_arguments() {
    let (store, session_id) = session_with_store().await;
    let recorder = Arc::new(RecordingPublisher::default());
    let publisher: Arc<dyn EventPublisher> = recorder.clone();
    let sink = Arc::new(ivvo_runtime::StoreSessionSink::new(
        session_id.clone(),
        store.clone(),
        publisher.clone(),
    ));
    sink.append(ChatMessage::user("pergunta"))
        .await
        .expect("append");
    sink.append(ChatMessage::assistant("resposta"))
        .await
        .expect("append");

    let compactor = Arc::new(Compactor::with_fallback(CompactionConfig::default()));
    let service = Arc::new(SessionCompactionService::new(
        store.clone(),
        session_id.clone(),
        compactor,
        Some(publisher.clone()),
    ));
    let registry = build_session_command_registry(service).expect("registry");
    let error = registry
        .execute("/compact agora", &command_context("call-1"))
        .await
        .expect_err("usage error");
    assert!(error.to_string().contains("Uso: /compact"));
}

#[tokio::test]
async fn budget_pressure_auto_compacts_instead_of_only_masking() {
    let (store, session_id) = session_with_store().await;
    let recorder = Arc::new(RecordingPublisher::default());
    let publisher: Arc<dyn EventPublisher> = recorder.clone();
    let sink = Arc::new(ivvo_runtime::StoreSessionSink::new(
        session_id.clone(),
        store.clone(),
        publisher.clone(),
    ));
    sink.append(ChatMessage::system("prompt do sistema"))
        .await
        .expect("append");
    sink.append(ChatMessage::user("primeira pergunta"))
        .await
        .expect("append");
    for index in 0..6 {
        sink.append(ChatMessage::assistant(format!("resposta {index}")))
            .await
            .expect("append");
    }

    let compactor = Arc::new(Compactor::with_fallback(CompactionConfig {
        keep_recent_messages: 2,
        preserve_system_prompt: true,
        preserve_user_messages: true,
    }));
    let service = Arc::new(SessionCompactionService::new(
        store.clone(),
        session_id.clone(),
        compactor,
        Some(publisher.clone()),
    ));
    let sink = Arc::new(ContextCompactionSink::new(
        sink,
        default_pruner(),
        service,
        1,
    ));

    let history = sink.history().await.expect("history");
    // system + user preservados, bloco do meio resumido, cauda recente literal.
    assert!(
        history.len() < 8,
        "histórico deveria compactar: {}",
        history.len()
    );
    let rendered = history
        .iter()
        .map(ChatMessage::text)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(rendered.contains("prompt do sistema"));
    assert!(rendered.contains("primeira pergunta"));
    assert!(rendered.contains("Resumo da conversa anterior:"));

    let persisted = store.open_session(&session_id).await.expect("session");
    assert_eq!(persisted.messages.len(), history.len());
    assert!(recorder.kinds().iter().any(|kind| kind == COMPACTED_EVENT));
}

#[tokio::test]
async fn keeps_the_history_when_the_budget_fits() {
    let (store, session_id) = session_with_store().await;
    let recorder = Arc::new(RecordingPublisher::default());
    let publisher: Arc<dyn EventPublisher> = recorder.clone();
    let sink = Arc::new(ivvo_runtime::StoreSessionSink::new(
        session_id.clone(),
        store.clone(),
        publisher.clone(),
    ));
    sink.append(ChatMessage::user("pergunta"))
        .await
        .expect("append");
    sink.append(ChatMessage::assistant("resposta"))
        .await
        .expect("append");

    let compactor = Arc::new(Compactor::with_fallback(CompactionConfig::default()));
    let service = Arc::new(SessionCompactionService::new(
        store.clone(),
        session_id.clone(),
        compactor,
        Some(publisher.clone()),
    ));
    let sink = Arc::new(ContextCompactionSink::new(
        sink,
        default_pruner(),
        service,
        1_000_000,
    ));

    let history = sink.history().await.expect("history");
    assert_eq!(history.len(), 2);
    let persisted = store.open_session(&session_id).await.expect("session");
    assert_eq!(persisted.messages.len(), 2);
    assert!(!recorder.kinds().iter().any(|kind| kind == COMPACTED_EVENT));
}

#[derive(Default)]
struct CountingSink {
    messages: Mutex<Vec<ChatMessage>>,
    history_calls: Arc<AtomicUsize>,
}

#[async_trait::async_trait]
impl SessionSink for CountingSink {
    async fn history(
        &self,
    ) -> Result<std::sync::Arc<Vec<ChatMessage>>, ivvo_agent::session::SessionError> {
        self.history_calls.fetch_add(1, Ordering::SeqCst);
        Ok(std::sync::Arc::new(
            self.messages
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .clone(),
        ))
    }

    async fn append(
        &self,
        message: ChatMessage,
    ) -> Result<(), ivvo_agent::session::SessionError> {
        self.messages
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push(message);
        Ok(())
    }

    async fn replace_range(
        &self,
        range: std::ops::Range<usize>,
        messages: Vec<ChatMessage>,
    ) -> Result<(), ivvo_agent::session::SessionError> {
        self.messages
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .splice(range, messages);
        Ok(())
    }

    async fn emit(
        &self,
        _event: ivvo_agent::types::SessionEvent,
    ) -> Result<(), ivvo_agent::session::SessionError> {
        Ok(())
    }
}

#[tokio::test]
async fn sink_reuses_cached_history_between_rounds() {
    let (store, session_id) = session_with_store().await;
    let counting = Arc::new(CountingSink::default());
    let calls = Arc::clone(&counting.history_calls);
    let inner: Arc<dyn SessionSink> = counting;

    let compactor = Arc::new(Compactor::with_fallback(CompactionConfig::default()));
    let service = Arc::new(SessionCompactionService::new(
        store, session_id, compactor, None,
    ));
    let sink = ContextCompactionSink::new(inner, default_pruner(), service, 1_000_000);

    sink.append(ChatMessage::user("oi")).await.expect("append");
    let first = sink.history().await.expect("history");
    assert_eq!(first.len(), 1);
    assert_eq!(calls.load(Ordering::SeqCst), 1);

    sink.append(ChatMessage::assistant("olá"))
        .await
        .expect("append");
    let second = sink.history().await.expect("history");
    assert_eq!(second.len(), 2);
    assert!(
        second
            .iter()
            .map(ChatMessage::text)
            .any(|text| text.contains("olá"))
    );
    assert_eq!(
        calls.load(Ordering::SeqCst),
        1,
        "segunda leitura deve usar o cache"
    );

    let _ = sink.history().await.expect("history");
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}
