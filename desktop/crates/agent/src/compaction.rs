//! Context compaction: summarize old messages and keep the recent ones.

use std::sync::Arc;

use async_trait::async_trait;
use futures::StreamExt;
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::provider::{ChatProvider, ChatRequest, ProviderEvent};
use crate::session::SessionSink;
use crate::types::{ChatMessage, Role};

/// Errors raised by the compaction pipeline.
#[derive(Debug, Error)]
pub enum CompactionError {
    #[error("failed to read the session history: {0}")]
    Session(String),
    #[error("failed to write the compacted history: {0}")]
    Write(String),
    #[error("summarizer failed: {0}")]
    Summarizer(String),
    #[error("there is no old message to compact")]
    NothingToCompact,
}

/// Compaction policy.
#[derive(Debug, Clone)]
pub struct CompactionConfig {
    /// Approximate token budget of the context.
    pub max_context_tokens: usize,
    /// How many recent messages are kept verbatim.
    pub keep_recent_messages: usize,
    /// Optional model used by the default summarizer.
    pub model: Option<String>,
}

impl Default for CompactionConfig {
    fn default() -> Self {
        Self {
            max_context_tokens: 8_000,
            keep_recent_messages: 6,
            model: None,
        }
    }
}

/// Produces the summary that replaces the compacted messages.
#[async_trait]
pub trait Summarizer: Send + Sync {
    async fn summarize(&self, messages: &[ChatMessage]) -> Result<String, CompactionError>;
}

/// Summarizer backed by the same chat provider used by the agent loop.
pub struct ProviderSummarizer {
    provider: Arc<dyn ChatProvider>,
    model: Option<String>,
}

impl ProviderSummarizer {
    pub fn new(provider: Arc<dyn ChatProvider>, model: Option<String>) -> Self {
        Self { provider, model }
    }
}

#[async_trait]
impl Summarizer for ProviderSummarizer {
    async fn summarize(&self, messages: &[ChatMessage]) -> Result<String, CompactionError> {
        let transcript = messages
            .iter()
            .map(|message| {
                let role = match message.role {
                    Role::System => "system",
                    Role::User => "user",
                    Role::Assistant => "assistant",
                    Role::Tool => "tool",
                };
                format!("{role}: {}", message.text())
            })
            .collect::<Vec<_>>()
            .join("\n");

        let request = ChatRequest {
            model: self.model.clone(),
            messages: vec![
                ChatMessage::system(
                    "Resuma a conversa abaixo preservando decisões, contexto e o que ainda está pendente. \
                     Responda apenas com o resumo.",
                ),
                ChatMessage::user(transcript),
            ],
            tools: Vec::new(),
        };

        let mut stream = self
            .provider
            .stream(request)
            .await
            .map_err(|error| CompactionError::Summarizer(error.to_string()))?;

        let mut summary = String::new();
        while let Some(event) = stream.next().await {
            match event {
                Ok(ProviderEvent::TextDelta { text }) => summary.push_str(&text),
                Ok(ProviderEvent::Done) => break,
                Ok(_) => {}
                Err(error) => {
                    return Err(CompactionError::Summarizer(error.to_string()));
                }
            }
        }

        if summary.trim().is_empty() {
            return Err(CompactionError::Summarizer(
                "o summarizer devolveu um resumo vazio".to_owned(),
            ));
        }
        Ok(summary)
    }
}

/// Result of a compaction attempt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompactionOutcome {
    /// Whether a compaction was performed.
    pub compacted: bool,
    /// Number of messages replaced by the summary.
    pub compacted_messages: usize,
    /// The generated summary.
    pub summary: Option<String>,
}

/// Compacts the session history when it exceeds the configured budget.
pub struct Compactor {
    config: CompactionConfig,
    summarizer: Option<Arc<dyn Summarizer>>,
}

impl Compactor {
    pub fn new(config: CompactionConfig, summarizer: Option<Arc<dyn Summarizer>>) -> Self {
        Self { config, summarizer }
    }

    pub fn config(&self) -> &CompactionConfig {
        &self.config
    }

    /// Approximate token count of a message list (4 characters per token),
    /// accounting for text, tool calls, tool results, and per-message framing overhead.
    pub fn estimate_tokens(messages: &[ChatMessage]) -> usize {
        let characters: usize = messages
            .iter()
            .map(|message| {
                let mut len = 16usize; // per-message role/framing overhead
                for block in &message.content {
                    match block {
                        crate::types::ContentBlock::Text { text } => len += text.chars().count(),
                        crate::types::ContentBlock::ToolResult { result } => {
                            len += result.call_id.chars().count() + result.text().chars().count();
                        }
                        crate::types::ContentBlock::ToolCall { call } => {
                            len += call.id.chars().count()
                                + call.name.chars().count()
                                + call.arguments.to_string().chars().count();
                        }
                    }
                }
                len
            })
            .sum();
        characters.div_ceil(4)
    }

    /// Compacts the session when the history exceeds the budget.
    pub async fn compact_if_needed(
        &self,
        session: &dyn SessionSink,
        provider: Option<&Arc<dyn ChatProvider>>,
    ) -> Result<CompactionOutcome, CompactionError> {
        let history = session
            .history()
            .await
            .map_err(|error| CompactionError::Session(error.to_string()))?;

        if Self::estimate_tokens(&history) <= self.config.max_context_tokens {
            return Ok(CompactionOutcome {
                compacted: false,
                compacted_messages: 0,
                summary: None,
            });
        }

        // Só materializa a cópia mutável depois que o orçamento estourou.
        self.compact(session, history.iter().cloned().collect(), provider)
            .await
    }

    /// Compacts the session unconditionally.
    pub async fn compact(
        &self,
        session: &dyn SessionSink,
        history: Vec<ChatMessage>,
        provider: Option<&Arc<dyn ChatProvider>>,
    ) -> Result<CompactionOutcome, CompactionError> {
        let keep = self.config.keep_recent_messages.min(history.len());
        let mut split = history.len() - keep;
        // Never split inside a ToolCall -> ToolResult group: if `history[split]`
        // is a Tool message, walk backward to include its owning Assistant message.
        while split > 0 && history[split].role == Role::Tool {
            split -= 1;
        }
        if split == 0 {
            return Err(CompactionError::NothingToCompact);
        }

        let (old, _recent) = history.split_at(split);
        let summary = self.summarize(old, provider).await?;

        // The compacted range is replaced by the summary; the recent messages
        // stay in place, right after it.
        let replacement = vec![ChatMessage::new(
            Role::System,
            vec![crate::types::ContentBlock::text(format!(
                "Resumo da conversa anterior:\n{summary}"
            ))],
        )];

        session
            .replace_range(0..split, replacement)
            .await
            .map_err(|error| CompactionError::Write(error.to_string()))?;

        Ok(CompactionOutcome {
            compacted: true,
            compacted_messages: split,
            summary: Some(summary),
        })
    }

    async fn summarize(
        &self,
        messages: &[ChatMessage],
        provider: Option<&Arc<dyn ChatProvider>>,
    ) -> Result<String, CompactionError> {
        if let Some(summarizer) = &self.summarizer {
            return summarizer.summarize(messages).await;
        }
        if let Some(provider) = provider {
            let summarizer =
                ProviderSummarizer::new(Arc::clone(provider), self.config.model.clone());
            return summarizer.summarize(messages).await;
        }
        Err(CompactionError::Summarizer(
            "nenhum summarizer configurado para a compactação".to_owned(),
        ))
    }
}
