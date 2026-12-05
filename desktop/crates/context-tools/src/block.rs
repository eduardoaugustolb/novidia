//! Bloco de contexto pronto para o modelo.

use novidia_agent::types::{ChatMessage, ContentBlock, Role};
use novidia_team::context::{ContextItem, ContextItemKind};
use serde_json::Value;

/// Um bloco de contexto produzido por este crate.
///
/// O bloco é agnóstico em relação ao transporte: o `novidia-runtime` pode
/// convertê-lo em um [`ContextItem`] do `novidia-team` (para o
/// [`ContextBuilder`]) ou em uma [`ChatMessage`] do `novidia-agent`.
#[derive(Clone, Debug, PartialEq)]
pub struct ContextBlock {
    /// Natureza do bloco (usada pelo orçamento do contexto).
    pub kind: ContextItemKind,
    /// Texto enviado ao modelo.
    pub content: String,
    /// Rótulo estável do bloco (ex.: `time-context`, `instructions:AGENTS.md`).
    pub label: Option<String>,
    /// Metadados livres (origem, tamanhos, flags de truncamento).
    pub metadata: Option<Value>,
}

impl ContextBlock {
    /// Cria um bloco sem rótulo nem metadados.
    #[must_use]
    pub fn new(kind: ContextItemKind, content: impl Into<String>) -> Self {
        Self {
            kind,
            content: content.into(),
            label: None,
            metadata: None,
        }
    }

    /// Define o rótulo do bloco.
    #[must_use]
    pub fn with_label(mut self, label: impl Into<String>) -> Self {
        self.label = Some(label.into());
        self
    }

    /// Define os metadados do bloco.
    #[must_use]
    pub fn with_metadata(mut self, metadata: Value) -> Self {
        self.metadata = Some(metadata);
        self
    }

    /// Converte o bloco em um item de contexto do `novidia-team`.
    #[must_use]
    pub fn into_context_item(self) -> ContextItem {
        let mut item = ContextItem::new(self.kind, self.content);
        if let Some(label) = self.label {
            item = item.with_label(label);
        }
        if let Some(metadata) = self.metadata {
            item = item.with_metadata(metadata);
        }
        item
    }

    /// Converte o bloco em uma mensagem de usuário para o `novidia-agent`.
    ///
    /// O texto é envolvido em `<system-reminder>`, como no harness original.
    #[must_use]
    pub fn into_chat_message(self) -> ChatMessage {
        let body = format!("<system-reminder>\n{}\n</system-reminder>", self.content);
        ChatMessage::new(Role::User, vec![ContentBlock::text(body)])
    }
}

impl From<ContextBlock> for ContextItem {
    fn from(block: ContextBlock) -> Self {
        block.into_context_item()
    }
}
