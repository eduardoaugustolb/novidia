//! Compactação do histórico da conversa.
//!
//! A compactação seleciona um bloco de mensagens antigas, produz um resumo
//! com um [`Summarizer`] e devolve um histórico novo: as mensagens
//! essenciais (prompt de sistema, mensagens do usuário e a cauda recente)
//! permanecem literais, e o bloco removido vira um único item de resumo.
//!
//! A semântica segue o pacote `compaction`/`compaction-basic` do harness
//! original: o nó de sistema inicial fica fora do intervalo compactado e a
//! cauda recente é retida verbatim.

use std::sync::Arc;

use async_trait::async_trait;
use novidia_agent::{ChatMessage, ContentBlock, Role};
use novidia_team::context::{CompactionHook, ContextItem, ContextItemKind, TokenCounter};
use thiserror::Error;

use crate::fallback::FallbackSummarizer;

/// Erros da compactação.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum CompactionError {
    /// Não há mensagens que podem ser compactadas com segurança.
    #[error("não há mensagens antigas para compactar")]
    NothingToCompact,
    /// O summarizer falhou.
    #[error("falha ao resumir o histórico: {0}")]
    Summarizer(String),
    /// A configuração da compactação é inválida.
    #[error("configuração inválida de compactação: {0}")]
    InvalidConfig(String),
}

/// Resumo de um bloco de mensagens.
///
/// O runtime implementa este trait com o LLM da sessão; o crate oferece uma
/// implementação determinística ([`FallbackSummarizer`]) para testes e para
/// hosts sem modelo disponível.
#[async_trait]
pub trait Summarizer: Send + Sync {
    /// Produz o resumo das mensagens informadas.
    async fn summarize(&self, messages: &[ChatMessage]) -> Result<String, CompactionError>;
}

/// Adaptador que expõe um [`novidia_agent::Summarizer`] como [`Summarizer`].
pub struct AgentSummarizer {
    inner: Arc<dyn novidia_agent::Summarizer>,
}

impl AgentSummarizer {
    /// Cria o adaptador sobre um summarizer do crate `novidia-agent`.
    #[must_use]
    pub fn new(inner: Arc<dyn novidia_agent::Summarizer>) -> Self {
        Self { inner }
    }
}

#[async_trait]
impl Summarizer for AgentSummarizer {
    async fn summarize(&self, messages: &[ChatMessage]) -> Result<String, CompactionError> {
        self.inner
            .summarize(messages)
            .await
            .map_err(|error| CompactionError::Summarizer(error.to_string()))
    }
}

/// Política de compactação.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompactionConfig {
    /// Quantidade de mensagens finais preservadas literalmente.
    pub keep_recent_messages: usize,
    /// Preserva o prompt de sistema inicial fora do intervalo compactado.
    pub preserve_system_prompt: bool,
    /// Preserva todas as mensagens do usuário, em qualquer posição.
    pub preserve_user_messages: bool,
}

impl Default for CompactionConfig {
    fn default() -> Self {
        Self {
            keep_recent_messages: 6,
            preserve_system_prompt: true,
            preserve_user_messages: true,
        }
    }
}

/// Resultado de uma compactação bem-sucedida.
#[derive(Debug, Clone, PartialEq)]
pub struct CompactionResult {
    /// Texto do resumo produzido; quando há mais de um bloco compactado, os
    /// resumos são unidos em ordem.
    pub summary: String,
    /// Histórico compactado: mensagens preservadas e um item de resumo por
    /// bloco compactado, na ordem original.
    pub messages: Vec<ChatMessage>,
    /// Quantidade de mensagens removidas do histórico.
    pub compacted_messages: usize,
    /// Quantidade de mensagens preservadas no histórico.
    pub retained_messages: usize,
    /// Estimativa de tokens das mensagens removidas.
    pub shadowed_token_count: usize,
}

/// Compacta o histórico de uma conversa.
pub struct Compactor {
    config: CompactionConfig,
    summarizer: Arc<dyn Summarizer>,
    counter: Arc<dyn TokenCounter>,
}

impl Compactor {
    /// Cria um compactador com o summarizer informado.
    #[must_use]
    pub fn new(config: CompactionConfig, summarizer: Arc<dyn Summarizer>) -> Self {
        Self {
            config,
            summarizer,
            counter: Arc::new(novidia_team::context::HeuristicTokenCounter),
        }
    }

    /// Cria um compactador com o resumo determinístico de fallback.
    #[must_use]
    pub fn with_fallback(config: CompactionConfig) -> Self {
        Self::new(config, Arc::new(FallbackSummarizer::default()))
    }

    /// Troca a estratégia de contagem de tokens.
    #[must_use]
    pub fn with_token_counter(mut self, counter: Arc<dyn TokenCounter>) -> Self {
        self.counter = counter;
        self
    }

    /// Política em uso.
    #[must_use]
    pub fn config(&self) -> &CompactionConfig {
        &self.config
    }

    /// Compacta o histórico informado.
    ///
    /// Cada trecho contíguo de mensagens removíveis é substituído por um
    /// único item de resumo, na mesma posição do trecho. Mensagens
    /// preservadas (prompt de sistema, mensagens do usuário e a cauda
    /// recente) permanecem literais e na ordem original.
    ///
    /// Devolve [`CompactionError::NothingToCompact`] quando não existe um
    /// bloco removível que preserve as mensagens essenciais.
    pub async fn compact(
        &self,
        history: &[ChatMessage],
    ) -> Result<CompactionResult, CompactionError> {
        let segments = self.select(history);
        if !segments.iter().any(Segment::is_compacted) {
            return Err(CompactionError::NothingToCompact);
        }

        let mut messages = Vec::with_capacity(history.len());
        let mut summaries: Vec<String> = Vec::new();
        let mut compacted_messages = 0usize;
        let mut retained_messages = 0usize;
        let mut shadowed_token_count = 0usize;

        for segment in segments {
            match segment {
                Segment::Kept(message) => {
                    retained_messages += 1;
                    messages.push(message);
                }
                Segment::Compacted(block) => {
                    compacted_messages += block.len();
                    shadowed_token_count += block
                        .iter()
                        .map(|message| self.counter.count(&message.text()))
                        .sum::<usize>();
                    let summary = self.summarize_block(&block).await?;
                    summaries.push(summary.clone());
                    messages.push(summary_message(&summary));
                }
            }
        }

        Ok(CompactionResult {
            summary: summaries.join("\n\n"),
            compacted_messages,
            retained_messages,
            messages,
            shadowed_token_count,
        })
    }

    /// Resumo um bloco de mensagens, recusando resumos vazios.
    async fn summarize_block(&self, block: &[ChatMessage]) -> Result<String, CompactionError> {
        let summary = self.summarizer.summarize(block).await?.trim().to_owned();
        if summary.is_empty() {
            return Err(CompactionError::Summarizer(
                "o summarizer devolveu um resumo vazio".to_owned(),
            ));
        }
        Ok(summary)
    }

    /// Adapta o compactador a um [`CompactionHook`] do crate `novidia-team`.
    ///
    /// O hook é síncrono, então usa o resumo determinístico de fallback; o
    /// runtime pode usar o hook para fichas de contexto e o [`Compactor`]
    /// assíncrono para a compactação do histórico real.
    ///
    /// Os itens [`ContextItemKind::History`] antigos viram um único item de
    /// resumo, e a cauda recente (`keep_recent_messages`) permanece literal.
    /// Prompt de sistema, instruções do projeto, mensagens do usuário, skills
    /// e ferramentas são preservados na ordem original.
    #[must_use]
    pub fn context_hook(&self) -> CompactionHook {
        let counter = Arc::clone(&self.counter);
        let keep_recent = self.config.keep_recent_messages;
        Arc::new(move |items: &[ContextItem]| {
            let history_count = items
                .iter()
                .filter(|item| item.kind == ContextItemKind::History)
                .count();
            let compact_count = history_count.saturating_sub(keep_recent);
            if compact_count == 0 {
                return items.to_vec();
            }

            let mut summarized: Vec<ChatMessage> = Vec::with_capacity(compact_count);
            for (seen, item) in items
                .iter()
                .filter(|item| item.kind == ContextItemKind::History)
                .enumerate()
            {
                if seen >= compact_count {
                    break;
                }
                summarized.push(ChatMessage::new(
                    Role::User,
                    vec![ContentBlock::text(item.content.clone())],
                ));
            }

            let fallback = FallbackSummarizer::default();
            let Ok(summary) = fallback.summarize_block(&summarized) else {
                return items.to_vec();
            };
            let summary_item = ContextItem::new(
                ContextItemKind::History,
                format!("Resumo da conversa anterior:\n{summary}"),
            )
            .with_label("history:resumo");

            let mut result: Vec<ContextItem> = Vec::with_capacity(items.len() + 1);
            let mut injected = false;
            let mut history_seen = 0usize;
            for item in items {
                if item.kind == ContextItemKind::History {
                    history_seen += 1;
                    if history_seen <= compact_count {
                        if !injected {
                            result.push(summary_item.clone());
                            injected = true;
                        }
                        continue;
                    }
                }
                result.push(item.clone());
            }
            if !injected {
                result.push(summary_item);
            }
            let mut counted = result;
            for item in &mut counted {
                item.tokens = counter.count(&item.content);
            }
            counted
        })
    }

    /// Seleciona os trechos a compactar e as mensagens a preservar.
    ///
    /// O histórico é dividido em trechos contíguos: cada trecho de mensagens
    /// removíveis vira um bloco compactado e cada mensagem preservada fica
    /// isolada. Isso mantém a ordem original do histórico no resultado.
    fn select(&self, history: &[ChatMessage]) -> Vec<Segment> {
        let keep_recent = self.config.keep_recent_messages.min(history.len());
        let tail_start = history.len() - keep_recent;

        let mut preserved = vec![false; history.len()];
        for (index, message) in history.iter().enumerate() {
            let is_system_head =
                self.config.preserve_system_prompt && index == 0 && message.role == Role::System;
            let is_user = self.config.preserve_user_messages && message.role == Role::User;
            if is_system_head || is_user {
                preserved[index] = true;
            }
        }
        for slot in preserved.iter_mut().skip(tail_start) {
            *slot = true;
        }
        // Keep tool_call / tool_result groups atomic: if a Tool message is
        // preserved, preserve its owning Assistant message and all sibling Tool
        // messages in that turn so the API never sees orphaned tool results.
        for index in (0..history.len()).rev() {
            if preserved[index] && history[index].role == Role::Tool && index > 0 {
                preserved[index - 1] = true;
            }
        }
        for index in 0..history.len() {
            if preserved[index] && history[index].role == Role::Assistant && !history[index].tool_calls().is_empty() {
                let mut next = index + 1;
                while next < history.len() && history[next].role == Role::Tool {
                    preserved[next] = true;
                    next += 1;
                }
            }
        }

        let mut segments: Vec<Segment> = Vec::new();
        for (index, message) in history.iter().enumerate() {
            if preserved[index] {
                segments.push(Segment::Kept(message.clone()));
                continue;
            }
            match segments.last_mut() {
                Some(Segment::Compacted(block)) => block.push(message.clone()),
                _ => segments.push(Segment::Compacted(vec![message.clone()])),
            }
        }
        segments
    }
}

/// Trecho do histórico selecionado para compactação.
enum Segment {
    /// Mensagem preservada literalmente.
    Kept(ChatMessage),
    /// Bloco contíguo de mensagens substituído por um resumo.
    Compacted(Vec<ChatMessage>),
}

impl Segment {
    /// Indica se o trecho é um bloco compactado.
    fn is_compacted(&self) -> bool {
        matches!(self, Segment::Compacted(_))
    }
}

/// Cria a mensagem que substitui o bloco compactado.
fn summary_message(summary: &str) -> ChatMessage {
    ChatMessage::new(
        Role::System,
        vec![ContentBlock::text(format!(
            "Resumo da conversa anterior:\n{summary}"
        ))],
    )
}
