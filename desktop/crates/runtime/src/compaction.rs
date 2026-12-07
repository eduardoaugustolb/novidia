//! Integração do crate `novidia-compaction` no runtime do harness.
//!
//! O módulo liga os três pontos descritos pelo próprio crate:
//!
//! 1. **Poda antes de cada requisição.** O [`ContextCompactionSink`] embrulha
//!    o sink de sessão e poda os resultados de ferramenta grandes do
//!    histórico justo antes de ele ser enviado ao modelo, publicando o
//!    [`PruneReport`] como evento de sessão (`context.pruned`).
//! 2. **Compactação explícita (`/compact`).** O comando de slash é registrado
//!    no registro de comandos do runtime por [`build_command_registry`] e
//!    executado por [`CompactCommandHandler`], que substitui o histórico
//!    persistido da sessão pelo histórico compactado.
//! 3. **Compactação automática por pressão.** O mesmo sink dispara a
//!    compactação quando o orçamento de tokens do contexto estoura, antes de
//!    cada passo do agente.
//!
//! Nenhuma API é inventada aqui: a poda, a compactação e o comando chegam
//! prontos do crate `novidia-compaction`; o runtime só fornece o modelo
//! (resumo), a persistência e os eventos.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use novidia_agent::session::{SessionError, SessionSink};
use novidia_agent::types::{ChatMessage, ContentBlock, SessionEvent};
use novidia_agent::{CancellationToken, ChatProvider, ProviderSummarizer, ToolContext};
use novidia_compaction::{
    AgentSummarizer, CompactionConfig, CompactionError, CompactionResult, Compactor, ContextItem,
    ContextItemKind, FallbackSummarizer, PruneReport, Summarizer, TokenCounter,
    ToolResultPruneConfig, ToolResultPruner, chat_messages_from_session,
    compact_command_descriptor, handle_compact_command, session_message_from_chat,
};
use novidia_host::EventPublisher;
use novidia_interaction_tools::{
    BuiltinCommand, CommandRegistry, InteractionError, SessionCompactor, SlashCommand,
    SlashHandlerFuture,
};
use novidia_session::{CreateSessionOptions, SessionStore};
use novidia_team::context::HeuristicTokenCounter;
use thiserror::Error;

/// Orçamento padrão de tokens do contexto antes de acionar compactação.
pub const DEFAULT_MAX_CONTEXT_TOKENS: usize = 32_000;

/// Quantidade padrão de resultados de ferramenta recentes preservados na íntegra
/// durante o mascaramento determinístico de observações (The Complexity Trap).
pub const DEFAULT_KEEP_RECENT_OBSERVATIONS: usize = 4;

/// Evento publicado quando resultados de ferramenta são podados.
pub const PRUNED_EVENT: &str = "context.pruned";

/// Evento publicado quando o histórico é compactado.
pub const COMPACTED_EVENT: &str = "context.compacted";

/// Erros da camada de compactação do runtime.
#[derive(Debug, Error)]
pub enum CompactionRuntimeError {
    /// Falha ao ler ou escrever a sessão persistida.
    #[error("falha na sessão persistida: {0}")]
    Session(#[from] novidia_session::SessionError),
    /// Falha da compactação do histórico.
    #[error("falha na compactação: {0}")]
    Compaction(#[from] CompactionError),
    /// Falha do fluxo de interação (comandos de slash).
    #[error("falha na interação: {0}")]
    Interaction(#[from] InteractionError),
}

/// Summarizer que memoriza os resumos já produzidos.
///
/// O comando `/compact` produz o resumo uma única vez: o texto exibido ao
/// usuário e o histórico persistido vêm da mesma compactação.
pub struct CachingSummarizer {
    inner: Arc<dyn Summarizer>,
    cache: Mutex<HashMap<String, String>>,
}

impl CachingSummarizer {
    /// Cria o summarizer sobre outro summarizer.
    pub fn new(inner: Arc<dyn Summarizer>) -> Self {
        Self {
            inner,
            cache: Mutex::new(HashMap::new()),
        }
    }

    /// Resumos memorizados até agora.
    #[must_use]
    pub fn cached(&self) -> usize {
        self.cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .len()
    }
}

#[async_trait]
impl Summarizer for CachingSummarizer {
    async fn summarize(&self, messages: &[ChatMessage]) -> Result<String, CompactionError> {
        let key = block_key(messages);
        if let Some(cached) = self
            .cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get(&key)
            .cloned()
        {
            return Ok(cached);
        }
        let summary = self.inner.summarize(messages).await?;
        self.cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(key, summary.clone());
        Ok(summary)
    }
}

/// Summarizer que recorre ao resumo determinístico quando o modelo falha.
pub struct FallbackFirstSummarizer {
    primary: Arc<dyn Summarizer>,
    fallback: Arc<dyn Summarizer>,
}

impl FallbackFirstSummarizer {
    /// Cria o summarizer com o modelo preferencial e o fallback.
    pub fn new(primary: Arc<dyn Summarizer>, fallback: Arc<dyn Summarizer>) -> Self {
        Self { primary, fallback }
    }
}

#[async_trait]
impl Summarizer for FallbackFirstSummarizer {
    async fn summarize(&self, messages: &[ChatMessage]) -> Result<String, CompactionError> {
        match self.primary.summarize(messages).await {
            Ok(summary) => Ok(summary),
            Err(error) => {
                tracing::warn!(%error, "falha ao resumir com o modelo; usando o resumo de fallback");
                self.fallback.summarize(messages).await
            }
        }
    }
}

/// Cria o compactador do runtime sobre o modelo da sessão.
///
/// O resumo usa o LLM da sessão (`ProviderSummarizer` do `novidia-agent`,
/// adaptador por `AgentSummarizer`) e cai para o resumo determinístico do
/// crate quando o modelo não está disponível.
#[must_use]
pub fn build_compactor(
    provider: Arc<dyn ChatProvider>,
    model: Option<String>,
    config: CompactionConfig,
) -> Arc<Compactor> {
    let primary: Arc<dyn Summarizer> = Arc::new(AgentSummarizer::new(Arc::new(
        ProviderSummarizer::new(provider, model),
    )));
    let resilient = Arc::new(FallbackFirstSummarizer::new(
        primary,
        Arc::new(FallbackSummarizer::default()),
    ));
    Arc::new(Compactor::new(
        config,
        Arc::new(CachingSummarizer::new(resilient)),
    ))
}

/// Chave de cache de um bloco de mensagens.
fn block_key(messages: &[ChatMessage]) -> String {
    messages
        .iter()
        .map(|message| format!("{:?}\n{}", message.role, message.text()))
        .collect::<Vec<_>>()
        .join("\n---\n")
}

/// Poda os resultados de ferramenta grandes do histórico.
///
/// Os resultados de ferramenta viram [`ContextItem`] de tipo
/// [`ContextItemKind::Tool`], são podados pelo [`ToolResultPruner`] e voltam
/// para as mensagens com o conteúdo truncado. O relatório da poda é
/// devolvido junto com o histórico.
#[must_use]
pub fn prune_history(
    history: &[ChatMessage],
    pruner: &ToolResultPruner,
) -> (Vec<ChatMessage>, PruneReport) {
    let (mut items, slots) = tool_result_items(history);
    let report = pruner.prune(&mut items);

    let mut messages = history.to_vec();
    for pruned in &report.pruned {
        let Some(slot) = slots.get(pruned.index) else {
            continue;
        };
        let Some(ContentBlock::ToolResult { result }) =
            messages[slot.message].content.get_mut(slot.block)
        else {
            continue;
        };
        let item = &items[pruned.index];
        result.content = vec![ContentBlock::text(item.content.clone())];
        if let Some(metadata) = item
            .metadata
            .as_ref()
            .and_then(|metadata| metadata.as_object())
        {
            for key in ["pruned", "chars_before"] {
                if let Some(value) = metadata.get(key) {
                    result.metadata.insert(key.to_owned(), value.clone());
                }
            }
        }
    }

    (messages, report)
}

/// Posição de um resultado de ferramenta dentro do histórico.
struct ToolSlot {
    message: usize,
    block: usize,
}

/// Converte o histórico em itens de contexto podáveis.
fn tool_result_items(history: &[ChatMessage]) -> (Vec<ContextItem>, Vec<ToolSlot>) {
    let mut items = Vec::new();
    let mut slots = Vec::new();
    for (message_index, message) in history.iter().enumerate() {
        for (block_index, block) in message.content.iter().enumerate() {
            let ContentBlock::ToolResult { result } = block else {
                continue;
            };
            items.push(
                ContextItem::new(ContextItemKind::Tool, result.text())
                    .with_label(result.call_id.clone()),
            );
            slots.push(ToolSlot {
                message: message_index,
                block: block_index,
            });
        }
    }
    (items, slots)
}

/// Serviço de compactação de uma sessão do runtime.
pub struct SessionCompactionService {
    store: SessionStore,
    session_id: String,
    compactor: Arc<Compactor>,
    publisher: Option<Arc<dyn EventPublisher>>,
}

impl SessionCompactionService {
    /// Cria o serviço de compactação da sessão.
    pub fn new(
        store: SessionStore,
        session_id: impl Into<String>,
        compactor: Arc<Compactor>,
        publisher: Option<Arc<dyn EventPublisher>>,
    ) -> Self {
        Self {
            store,
            session_id: session_id.into(),
            compactor,
            publisher,
        }
    }

    /// Identificador da sessão.
    #[must_use]
    pub fn session_id(&self) -> &str {
        &self.session_id
    }

    /// Compactador em uso.
    #[must_use]
    pub fn compactor(&self) -> &Compactor {
        self.compactor.as_ref()
    }

    /// Publicador de eventos da sessão, quando existe.
    #[must_use]
    pub fn publisher(&self) -> Option<&Arc<dyn EventPublisher>> {
        self.publisher.as_ref()
    }

    /// Histórico persistido da sessão, traduzido para mensagens de conversa.
    pub async fn history(&self) -> Result<Vec<ChatMessage>, CompactionRuntimeError> {
        let session = self.store.open_session(&self.session_id).await?;
        Ok(chat_messages_from_session(&session.messages))
    }

    /// Compacta o histórico e substitui o histórico persistido.
    pub async fn compact_and_persist(
        &self,
        history: &[ChatMessage],
    ) -> Result<CompactionResult, CompactionRuntimeError> {
        let result = self.compactor.compact(history).await?;
        self.replace_history(&result.messages).await?;
        self.publish_compacted(&result).await;
        Ok(result)
    }

    /// Substitui o histórico persistido da sessão.
    pub async fn replace_history(
        &self,
        messages: &[ChatMessage],
    ) -> Result<(), CompactionRuntimeError> {
        replace_persisted_history(&self.store, &self.session_id, messages).await
    }

    /// Publica o evento de compactação da sessão.
    async fn publish_compacted(&self, result: &CompactionResult) {
        tracing::info!(
            session = %self.session_id,
            compacted = result.compacted_messages,
            retained = result.retained_messages,
            shadowed_tokens = result.shadowed_token_count,
            "histórico da sessão compactado"
        );
        if let Some(publisher) = &self.publisher {
            publisher
                .publish(
                    &self.session_id,
                    COMPACTED_EVENT,
                    serde_json::json!({
                        "compactedMessages": result.compacted_messages,
                        "retainedMessages": result.retained_messages,
                        "shadowedTokenCount": result.shadowed_token_count,
                        "summary": result.summary,
                    }),
                )
                .await
                .ok();
        }
    }
}

/// Substitui as mensagens persistidas da sessão por um novo histórico.
///
/// O `novidia-session` ainda não expõe uma operação de substituição de
/// mensagens; a troca é feita recriando a sessão com o mesmo identificador e
/// preservando título, modelo, diretório de trabalho, estado e o log de
/// eventos.
pub async fn replace_persisted_history(
    store: &SessionStore,
    session_id: &str,
    messages: &[ChatMessage],
) -> Result<(), CompactionRuntimeError> {
    let session = store.open_session(session_id).await?;
    store.delete_session(session_id).await?;
    store
        .create_session(CreateSessionOptions {
            id: Some(session_id.to_owned()),
            title: session.title.clone(),
            working_directory: session.working_directory.clone(),
            model: session.model.clone(),
            state: Some(session.state),
        })
        .await?;

    let now = chrono::Utc::now();
    for (index, message) in messages.iter().enumerate() {
        let id = format!(
            "message-{}-{}",
            now.timestamp_nanos_opt().unwrap_or_default(),
            index
        );
        store
            .append_message(session_id, session_message_from_chat(id, message, now))
            .await?;
    }
    for event in &session.events {
        store.append_event(session_id, event.kind.clone()).await?;
    }
    Ok(())
}

/// Sink que compacta e poda o contexto antes de cada requisição ao modelo.
pub struct ContextCompactionSink {
    inner: Arc<dyn SessionSink>,
    pruner: ToolResultPruner,
    service: Arc<SessionCompactionService>,
    max_context_tokens: usize,
}

impl ContextCompactionSink {
    /// Cria o sink de contexto da sessão.
    pub fn new(
        inner: Arc<dyn SessionSink>,
        pruner: ToolResultPruner,
        service: Arc<SessionCompactionService>,
        max_context_tokens: usize,
    ) -> Self {
        Self {
            inner,
            pruner,
            service,
            max_context_tokens,
        }
    }

    /// Orçamento de tokens do contexto.
    #[must_use]
    pub fn max_context_tokens(&self) -> usize {
        self.max_context_tokens
    }

    /// Estima o tamanho do histórico em tokens (incluindo tool calls e framing).
    #[must_use]
    pub fn estimate_tokens(history: &[ChatMessage]) -> usize {
        let counter = HeuristicTokenCounter;
        history
            .iter()
            .map(|message| {
                let mut tokens = 4usize; // framing por mensagem
                for block in &message.content {
                    match block {
                        ContentBlock::Text { text } => tokens += counter.count(text),
                        ContentBlock::ToolResult { result } => {
                            tokens += counter.count(&result.text());
                        }
                        ContentBlock::ToolCall { call } => {
                            tokens += counter.count(&call.name)
                                + counter.count(&call.arguments.to_string());
                        }
                    }
                }
                tokens
            })
            .sum()
    }

    /// Indica se o histórico estourou o orçamento de tokens.
    #[must_use]
    pub fn over_budget(&self, history: &[ChatMessage]) -> bool {
        Self::estimate_tokens(history) > self.max_context_tokens
    }

    /// Publica o relatório da poda como evento da sessão.
    async fn publish_pruned(&self, report: &PruneReport) {
        if report.pruned.is_empty() {
            return;
        }
        tracing::info!(
            session = %self.service.session_id(),
            items = report.pruned.len(),
            chars_saved = report.chars_saved,
            bytes_saved = report.bytes_saved,
            "resultados de ferramenta podados"
        );
        if let Some(publisher) = self.service.publisher() {
            let pruned = report
                .pruned
                .iter()
                .map(|item| {
                    serde_json::json!({
                        "label": item.label,
                        "charsBefore": item.chars_before,
                        "charsAfter": item.chars_after,
                        "bytesSaved": item.bytes_saved,
                    })
                })
                .collect::<Vec<_>>();
            publisher
                .publish(
                    self.service.session_id(),
                    PRUNED_EVENT,
                    serde_json::json!({
                        "items": report.pruned.len(),
                        "charsSaved": report.chars_saved,
                        "bytesSaved": report.bytes_saved,
                        "pruned": pruned,
                    }),
                )
                .await
                .ok();
        }
    }
}

#[async_trait]
impl SessionSink for ContextCompactionSink {
    async fn history(&self) -> Result<Vec<ChatMessage>, SessionError> {
        let stored = self.inner.history().await?;
        let (mut working, mut report) = prune_history(&stored, &self.pruner);

        // Estágio 1 (Observation Masking — JetBrains "The Complexity Trap"):
        // Se ainda estiver acima do orçamento, mascara observações antigas mantendo
        // as `DEFAULT_KEEP_RECENT_OBSERVATIONS` mais recentes intactas antes de
        // recorrer à sumarização por LLM.
        if self.over_budget(&working) {
            mask_older_tool_results(&mut working, DEFAULT_KEEP_RECENT_OBSERVATIONS);
        }

        // Estágio 2 (LLM Compaction): só resume se mesmo após poda + mascaramento
        // o histórico ainda ultrapassar o orçamento.
        let history = if self.over_budget(&working) {
            match self.service.compact_and_persist(&stored).await {
                Ok(result) => {
                    let (pruned_after, report_after) = prune_history(&result.messages, &self.pruner);
                    report = report_after;
                    pruned_after
                }
                Err(error) => {
                    tracing::warn!(
                        session = %self.service.session_id(),
                        %error,
                        "não foi possível compactar o histórico automaticamente"
                    );
                    working
                }
            }
        } else {
            working
        };

        self.publish_pruned(&report).await;
        Ok(history)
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

    async fn emit(&self, event: SessionEvent) -> Result<(), SessionError> {
        self.inner.emit(event).await
    }
}

/// Handler do comando de slash `/compact`.
pub struct CompactCommandHandler {
    service: Arc<SessionCompactionService>,
}

impl CompactCommandHandler {
    /// Cria o handler sobre o serviço de compactação da sessão.
    pub fn new(service: Arc<SessionCompactionService>) -> Self {
        Self { service }
    }

    /// Executa o comando sobre o histórico persistido da sessão.
    ///
    /// O comando não aceita argumentos, como no harness original; o histórico
    /// compactado substitui o histórico persistido.
    pub async fn run(&self, input: &str) -> Result<String, InteractionError> {
        let history = self
            .service
            .history()
            .await
            .map_err(|error| InteractionError::Sink(error.to_string()))?;
        let outcome = handle_compact_command(input, self.service.compactor(), &history)
            .await
            .map_err(|error| InteractionError::Sink(error.to_string()))?;
        let result = self
            .service
            .compactor()
            .compact(&history)
            .await
            .map_err(|error| InteractionError::Sink(error.to_string()))?;
        self.service
            .replace_history(&result.messages)
            .await
            .map_err(|error| InteractionError::Sink(error.to_string()))?;
        self.service.publish_compacted(&result).await;
        Ok(outcome.message)
    }
}

#[async_trait]
impl SessionCompactor for CompactCommandHandler {
    async fn compact(&self, _context: &ToolContext) -> Result<String, InteractionError> {
        self.run("").await
    }
}

/// Handler de comando de slash que recebe o texto digitado pelo usuário.
///
/// O registro de comandos do runtime entrega os argumentos do comando ao
/// handler; o `/compact` não aceita argumentos e devolve o erro de uso do
/// próprio crate quando recebe algum.
#[async_trait]
pub trait CompactCommandRunner: Send + Sync {
    /// Executa o comando `/compact` com o texto digitado.
    async fn run_compact(&self, input: &str) -> Result<String, InteractionError>;
}

#[async_trait]
impl CompactCommandRunner for CompactCommandHandler {
    async fn run_compact(&self, input: &str) -> Result<String, InteractionError> {
        self.run(input).await
    }
}

/// Cria o registro de comandos de slash do runtime.
///
/// O registro já traz o `/help` e recebe o `/compact`, com o nome e a
/// descrição do crate `novidia-compaction` e o alias aceito pelo runtime.
pub fn build_command_registry(
    handler: Arc<dyn CompactCommandRunner>,
) -> Result<CommandRegistry, InteractionError> {
    let mut registry = CommandRegistry::with_help()?;
    let descriptor = compact_command_descriptor();
    let command = SlashCommand::new(
        descriptor.name,
        descriptor.description,
        move |input: &str, _context: &ToolContext| {
            let handler = Arc::clone(&handler);
            Box::pin(async move { handler.run_compact(input).await }) as SlashHandlerFuture<'_>
        },
    )
    .with_aliases(BuiltinCommand::Compact.aliases().iter().copied());
    registry.register(command)?;
    Ok(registry)
}

/// Cria o registro de comandos com o handler de compactação da sessão.
pub fn build_session_command_registry(
    service: Arc<SessionCompactionService>,
) -> Result<CommandRegistry, InteractionError> {
    build_command_registry(Arc::new(CompactCommandHandler::new(service)))
}

/// Cria o compactador padrão do runtime para uma sessão.
#[must_use]
pub fn session_compactor(provider: Arc<dyn ChatProvider>, model: Option<String>) -> Arc<Compactor> {
    build_compactor(provider, model, CompactionConfig::default())
}

/// Contexto de tool usado na execução dos comandos de slash.
#[must_use]
pub fn command_context(call_id: impl Into<String>) -> ToolContext {
    ToolContext::new(call_id, CancellationToken::new())
}

/// Política de poda usada pelo runtime antes de cada requisição.
#[must_use]
pub fn default_pruner() -> ToolResultPruner {
    ToolResultPruner::new(ToolResultPruneConfig::default()).unwrap_or_default()
}

/// Mascara resultados de ferramenta antigos no histórico em memória, preservando
/// os `keep_recent` mais recentes na íntegra.
pub fn mask_older_tool_results(messages: &mut [ChatMessage], keep_recent: usize) -> usize {
    let mut positions: Vec<(usize, usize)> = Vec::new();
    for (msg_idx, msg) in messages.iter().enumerate() {
        for (block_idx, block) in msg.content.iter().enumerate() {
            if matches!(block, ContentBlock::ToolResult { .. }) {
                positions.push((msg_idx, block_idx));
            }
        }
    }
    let protected = keep_recent.min(positions.len());
    let mask_end = positions.len().saturating_sub(protected);
    let mut masked = 0usize;

    for &(msg_idx, block_idx) in &positions[..mask_end] {
        if let Some(ContentBlock::ToolResult { result }) =
            messages[msg_idx].content.get_mut(block_idx)
        {
            let chars = result.text().chars().count();
            if chars > 200 {
                let status = if result.is_error { "erro" } else { "ok" };
                result.content = vec![ContentBlock::text(format!(
                    "[Observação anterior omitida para economizar contexto (call_id: {}, ~{} chars, status: {}). Use read_file/search se precisar reler.]",
                    result.call_id, chars, status
                ))];
                masked += 1;
            }
        }
    }
    masked
}
