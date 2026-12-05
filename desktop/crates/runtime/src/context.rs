//! Contexto do sistema injetado no prompt do agente.
//!
//! O crate `novidia-context-tools` monta os blocos de contexto (hora atual,
//! duração da sessão e arquivos de instrução do projeto, como `AGENTS.md`).
//! Este módulo liga esses blocos ao agent loop por meio de um
//! [`SessionSink`] que antecede o histórico real com as mensagens de sistema.

use std::sync::Arc;

use async_trait::async_trait;
use chrono::Local;
use novidia_agent::session::{SessionError, SessionSink};
use novidia_agent::types::ChatMessage;
use novidia_context_tools::{ContextBlock, ContextRuntime};

/// Sink que injeta o contexto do sistema antes do histórico da sessão.
pub struct ContextSessionSink {
    inner: Arc<dyn SessionSink>,
    context: Arc<ContextRuntime>,
}

impl ContextSessionSink {
    pub fn new(inner: Arc<dyn SessionSink>, context: Arc<ContextRuntime>) -> Self {
        Self { inner, context }
    }

    /// Mensagens de sistema do contexto (hora + instruções do projeto).
    async fn system_messages(&self) -> Vec<ChatMessage> {
        let blocks = match self.context.build_system_context().await {
            Ok(blocks) => blocks,
            Err(error) => {
                tracing::warn!(%error, "não foi possível montar o contexto do sistema");
                Vec::new()
            }
        };
        blocks
            .into_iter()
            .filter(|block| !block.content.trim().is_empty())
            .map(|block| ChatMessage::system(block.content))
            .collect()
    }
}

#[async_trait]
impl SessionSink for ContextSessionSink {
    async fn history(&self) -> Result<Vec<ChatMessage>, SessionError> {
        let mut history = self.inner.history().await?;
        let mut messages = self.system_messages().await;
        messages.append(&mut history);
        Ok(messages)
    }

    async fn append(&self, message: ChatMessage) -> Result<(), SessionError> {
        self.inner.append(message).await
    }

    async fn replace_range(
        &self,
        range: std::ops::Range<usize>,
        messages: Vec<ChatMessage>,
    ) -> Result<(), SessionError> {
        self.inner.replace_range(range, messages).await
    }

    async fn emit(&self, event: novidia_agent::types::SessionEvent) -> Result<(), SessionError> {
        self.inner.emit(event).await
    }
}

/// Converte os blocos de contexto em mensagens de sistema.
pub fn blocks_to_messages(blocks: Vec<ContextBlock>) -> Vec<ChatMessage> {
    blocks
        .into_iter()
        .filter(|block| !block.content.trim().is_empty())
        .map(|block| ChatMessage::system(block.content))
        .collect()
}

/// Cria o contexto do sistema para o workspace da sessão.
pub fn context_runtime(workspace: &std::path::Path) -> Arc<ContextRuntime> {
    Arc::new(ContextRuntime::new(workspace.to_path_buf()).with_session_started_at(Local::now()))
}
