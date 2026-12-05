//! Registro reutilizável do comando de slash `/compact`.
//!
//! O harness original registra o comando em um registro de comandos do
//! runtime. Aqui o crate expõe o registro de forma agnóstica: o runtime
//!Adapta [`CompactCommandDescriptor`] ao seu próprio registro e usa
//! [`handle_compact_command`] como handler.

use novidia_agent::ChatMessage;

use crate::compactor::{CompactionError, Compactor};

/// Nome do comando, sem a barra inicial.
pub const COMPACT_COMMAND_NAME: &str = "compact";

/// Texto de uso exibido quando o comando recebe argumentos.
pub const COMPACT_COMMAND_USAGE: &str = "Uso: /compact (sem argumentos)";

/// Erros do comando de compactação.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum CompactCommandError {
    /// O comando não aceita argumentos.
    #[error("{0}")]
    Usage(String),
    /// A compactação em si falhou.
    #[error("{0}")]
    Compaction(#[from] CompactionError),
}

/// Metadados do comando, prontos para registro no runtime.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompactCommandDescriptor {
    /// Nome do comando, sem a barra inicial.
    pub name: &'static str,
    /// Descrição exibida nas telas de descoberta.
    pub description: &'static str,
    /// Texto de uso do comando.
    pub usage: &'static str,
}

/// Descritor padrão do comando `/compact`.
#[must_use]
pub fn compact_command_descriptor() -> CompactCommandDescriptor {
    CompactCommandDescriptor {
        name: COMPACT_COMMAND_NAME,
        description: "Compactar o histórico antigo da conversa",
        usage: COMPACT_COMMAND_USAGE,
    }
}

/// Resultado do comando `/compact`.
#[derive(Debug, Clone, PartialEq)]
pub struct CompactCommandOutcome {
    /// Texto exibido ao usuário.
    pub message: String,
    /// Quantidade de mensagens compactadas.
    pub compacted_messages: usize,
    /// Quantidade de mensagens preservadas.
    pub retained_messages: usize,
    /// Estimativa de tokens das mensagens removidas.
    pub shadowed_token_count: usize,
}

/// Executa o comando `/compact` sobre um histórico.
///
/// O comando não aceita argumentos, como no harness original: qualquer texto
/// adicional devolve [`CompactCommandError::Usage`].
pub async fn handle_compact_command(
    input: &str,
    compactor: &Compactor,
    history: &[ChatMessage],
) -> Result<CompactCommandOutcome, CompactCommandError> {
    if !input.trim().is_empty() {
        return Err(CompactCommandError::Usage(COMPACT_COMMAND_USAGE.to_owned()));
    }

    let result = compactor.compact(history).await?;
    let message = format!(
        "Histórico compactado: {} mensagens (~{} tokens).",
        result.compacted_messages, result.shadowed_token_count
    );
    Ok(CompactCommandOutcome {
        message,
        compacted_messages: result.compacted_messages,
        retained_messages: result.retained_messages,
        shadowed_token_count: result.shadowed_token_count,
    })
}
