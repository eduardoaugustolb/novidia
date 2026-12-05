//! Erros públicos do crate de tools de agendamento.

use thiserror::Error;

/// Falha registrada ao cadastrar uma tool no registro de ferramentas.
#[derive(Debug, Error)]
pub enum ScheduleToolError {
    /// O registro recusou a ferramenta (nome duplicado ou registro envenenado).
    #[error("falha ao registrar a tool \"{name}\": {reason}")]
    Registration {
        /// Nome da ferramenta que não pôde ser registrada.
        name: String,
        /// Motivo informado pelo registro.
        reason: String,
    },
}

/// Falha de uma operação do serviço de agendamento.
#[derive(Debug, Error)]
pub enum ScheduleServiceError {
    /// A tarefa não existe.
    #[error("tarefa não encontrada: {0}")]
    NotFound(String),

    /// A regra informada é inválida.
    #[error("regra de agendamento inválida: {0}")]
    InvalidRule(String),

    /// O título ou o prompt não são válidos.
    #[error("entrada inválida: {0}")]
    InvalidPrompt(String),

    /// A tarefa não possui ocorrência futura.
    #[error("a tarefa não possui ocorrência futura: {0}")]
    NotFuture(String),

    /// A operação não é suportada pela implementação do serviço.
    #[error("operação não suportada: {0}")]
    Unsupported(String),

    /// Falha interna do agendador.
    #[error("falha interna do agendador: {0}")]
    Internal(String),
}

impl ScheduleServiceError {
    /// Código estável da falha, usado no resultado entregue ao modelo.
    #[must_use]
    pub fn code(&self) -> &'static str {
        match self {
            Self::NotFound(_) => "schedule_not_found",
            Self::InvalidRule(_) => "invalid_rule",
            Self::InvalidPrompt(_) => "invalid_prompt",
            Self::NotFuture(_) => "not_future",
            Self::Unsupported(_) => "unsupported",
            Self::Internal(_) => "internal_error",
        }
    }
}
