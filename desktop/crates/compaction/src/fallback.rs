//! Resumo determinístico de fallback, sem modelo.
//!
//! Usado quando o runtime não tem um LLM plugado, e nos testes. A
//! implementação preserva o essencial do bloco: as primeiras e as últimas
//! mensagens, cada uma truncada, e a contagem do que foi omitido.

use async_trait::async_trait;
use novidia_agent::{ChatMessage, Role};

use crate::compactor::{CompactionError, Summarizer};

/// Política do resumo determinístico.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FallbackConfig {
    /// Quantidade de mensagens iniciais preservadas.
    pub head_messages: usize,
    /// Quantidade de mensagens finais preservadas.
    pub tail_messages: usize,
    /// Quantidade máxima de caracteres por mensagem preservada.
    pub max_chars_per_message: usize,
}

impl Default for FallbackConfig {
    fn default() -> Self {
        Self {
            head_messages: 1,
            tail_messages: 1,
            max_chars_per_message: 400,
        }
    }
}

/// Summarizer determinístico que trunca o bloco preservando extremos.
#[derive(Debug, Clone, Default)]
pub struct FallbackSummarizer {
    config: FallbackConfig,
}

impl FallbackSummarizer {
    /// Cria o summarizer com a política informada.
    #[must_use]
    pub fn new(config: FallbackConfig) -> Self {
        Self { config }
    }

    /// Política em uso.
    #[must_use]
    pub fn config(&self) -> &FallbackConfig {
        &self.config
    }

    /// Produz o resumo determinístico do bloco.
    ///
    /// Devolve [`CompactionError::NothingToCompact`] quando o bloco está
    /// vazio.
    pub fn summarize_block(&self, messages: &[ChatMessage]) -> Result<String, CompactionError> {
        if messages.is_empty() {
            return Err(CompactionError::NothingToCompact);
        }

        let total = messages.len();
        let head = self.config.head_messages.min(total);
        let tail = self.config.tail_messages.min(total.saturating_sub(head));

        let mut parts: Vec<String> = Vec::new();
        for message in &messages[..head] {
            parts.push(self.render(message));
        }
        let omitted = total.saturating_sub(head + tail);
        if omitted > 0 {
            parts.push(format!(
                "[... {omitted} mensagens intermediárias omitidas ...]"
            ));
        }
        if tail > 0 {
            for message in &messages[total - tail..] {
                parts.push(self.render(message));
            }
        }

        Ok(parts.join("\n"))
    }

    /// Renderiza uma mensagem preservando o início do texto.
    fn render(&self, message: &ChatMessage) -> String {
        let role = match message.role {
            Role::System => "system",
            Role::User => "user",
            Role::Assistant => "assistant",
            Role::Tool => "tool",
        };
        let text = message.text();
        let text: String = text
            .chars()
            .take(self.config.max_chars_per_message)
            .collect();
        format!("{role}: {text}")
    }
}

#[async_trait]
impl Summarizer for FallbackSummarizer {
    async fn summarize(&self, messages: &[ChatMessage]) -> Result<String, CompactionError> {
        self.summarize_block(messages)
    }
}
