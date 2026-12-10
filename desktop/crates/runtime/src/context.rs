//! Contexto do sistema injetado no prompt do agente.
//!
//! O crate `novidia-context-tools` monta os blocos de contexto (hora atual,
//! duração da sessão e arquivos de instrução do projeto, como `AGENTS.md`).
//! Este módulo liga esses blocos ao agent loop por meio de um
//! [`SessionSink`] que antecede o histórico real com as mensagens de sistema.

use std::{path::PathBuf, sync::Arc};

use async_trait::async_trait;
use chrono::Local;
use novidia_agent::session::{SessionError, SessionSink};
use novidia_agent::types::ChatMessage;
use novidia_context_tools::{ContextBlock, ContextRuntime};

/// Sink que injeta o contexto do sistema antes do histórico da sessão.
///
/// Para preservar o prefix cache do modelo (disciplina DSH), o prefixo de sistema
/// (`CODING_HARNESS_GUIDANCE` + instruções estáticas do projeto) permanece
/// imutável entre turnos, enquanto o contexto dinâmico de tempo é anexado no
/// sufixo da conversa como mensagem `<system-reminder>`.
pub struct ContextSessionSink {
    inner: Arc<dyn SessionSink>,
    context: Arc<ContextRuntime>,
    static_prefix: tokio::sync::OnceCell<Vec<ChatMessage>>,
    config_roots: Vec<PathBuf>,
}

/// Diretriz concisa de engenharia (ACI / SWE-agent) para orientar modelos de
/// todos os portes no fluxo `buscar -> ler -> editar -> verificar`.
const CODING_HARNESS_GUIDANCE: &str = "\
Coding workflow & tool discipline:
1. Locate before reading: use `search_files` or `list_directory` to find exact paths; never guess file paths.
2. Read before editing: inspect the target region with `read_file` (use `offset`/`limit` on large files) and copy exact lines and indentation into `edit_file`.
3. Minimal, focused edits: prefer `edit_file` over overwriting whole files; keep unrelated code and comments intact.
4. Verify after changes: run the relevant tests, type-checker, or build with `run_command` after editing and report only observed results.
5. Recover cleanly: if a tool returns an error, read the error and schema hint carefully and adjust your arguments instead of repeating the exact same call.";

impl ContextSessionSink {
    pub fn new(inner: Arc<dyn SessionSink>, context: Arc<ContextRuntime>) -> Self {
        Self {
            inner,
            context,
            static_prefix: tokio::sync::OnceCell::new(),
            config_roots: Vec::new(),
        }
    }

    pub(crate) fn with_config_roots(mut self, roots: Vec<PathBuf>) -> Self {
        self.config_roots = roots;
        self
    }

    /// Prefixo imutável do sistema (diretriz de engenharia + instruções do projeto),
    /// carregado uma vez por sessão para manter o prefix-cache estável.
    async fn system_messages(&self) -> Vec<ChatMessage> {
        self.static_prefix
            .get_or_init(|| async {
                let blocks = match self.context.agent_instructions().await {
                    Ok(blocks) => blocks,
                    Err(error) => {
                        tracing::warn!(%error, "não foi possível carregar instruções do projeto");
                        Vec::new()
                    }
                };
                let mut messages = vec![ChatMessage::system(CODING_HARNESS_GUIDANCE)];
                for root in &self.config_roots {
                    let runtime = ContextRuntime::new(root.clone()).with_instruction_config(
                        novidia_context_tools::InstructionConfig {
                            project_root_markers: Vec::new(),
                            max_total_bytes: 8192,
                            ..Default::default()
                        },
                    );
                    if let Ok(blocks) = runtime.agent_instructions().await {
                        messages.extend(blocks_to_messages(blocks));
                    }
                }
                messages.extend(
                    blocks
                        .into_iter()
                        .filter(|block| !block.content.trim().is_empty())
                        .map(|block| ChatMessage::system(block.content)),
                );
                messages
            })
            .await
            .clone()
    }
}

#[async_trait]
impl SessionSink for ContextSessionSink {
    async fn history(&self) -> Result<Vec<ChatMessage>, SessionError> {
        let mut history = self.inner.history().await?;
        let mut messages = self.system_messages().await;
        messages.append(&mut history);
        let time_block = self.context.time_context(Local::now()).await;
        if !time_block.content.trim().is_empty() {
            messages.push(time_block.into_chat_message());
        }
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
