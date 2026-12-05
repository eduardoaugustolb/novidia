//! Falhas da tool de workflow.
//!
//! O vocabulário de códigos espelha o harness original (`SCRIPT_PARSE`,
//! `META_INVALID`, `CANCELLED`, `RUN_FAILED`, ...), para que o runtime
//! consiga rotear a falha da mesma forma.

use thiserror::Error;

/// Código roteável de uma falha de workflow.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WorkflowErrorCode {
    /// O script não pôde ser lido.
    ScriptParse,
    /// O bloco `meta` viola o contrato de identidade.
    MetaInvalid,
    /// Argumento inválido no script ou na chamada da tool.
    InvalidArgument,
    /// Opção não suportada no script.
    UnsupportedOption,
    /// Schema de saída estruturada fora do subconjunto suportado.
    UnsupportedSchema,
    /// Limite de subagentes da execução estourado.
    AgentCap,
    /// Limite de itens de uma chamada combinatorial estourado.
    ItemCap,
    /// Um subagente não pôde ser iniciado.
    AgentStart,
    /// A execução de um subagente falhou.
    AgentResult,
    /// O valor de retorno do script não é JSON serializável.
    ResultUnserializable,
    /// A execução foi cancelada.
    Cancelled,
    /// A execução terminou com falha.
    RunFailed,
    /// A tool não pôde ser registrada no registro de tools.
    Registration,
}

impl WorkflowErrorCode {
    /// Código como texto estável.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ScriptParse => "SCRIPT_PARSE",
            Self::MetaInvalid => "META_INVALID",
            Self::InvalidArgument => "INVALID_ARGUMENT",
            Self::UnsupportedOption => "UNSUPPORTED_OPTION",
            Self::UnsupportedSchema => "UNSUPPORTED_SCHEMA",
            Self::AgentCap => "AGENT_CAP",
            Self::ItemCap => "ITEM_CAP",
            Self::AgentStart => "AGENT_START",
            Self::AgentResult => "AGENT_RESULT",
            Self::ResultUnserializable => "RESULT_UNSERIALIZABLE",
            Self::Cancelled => "CANCELLED",
            Self::RunFailed => "RUN_FAILED",
            Self::Registration => "REGISTRATION_FAILED",
        }
    }
}

impl std::fmt::Display for WorkflowErrorCode {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.as_str())
    }
}

/// Falha da tool de workflow.
///
/// A mensagem é voltada ao modelo que escreveu o script; por isso segue o
/// idioma do harness original (inglês), enquanto a documentação do crate e as
/// mensagens de interface do harness ficam em português do Brasil.
#[derive(Clone, Debug, Error)]
#[error("{message}")]
pub struct WorkflowError {
    /// Código roteável da falha.
    pub code: WorkflowErrorCode,
    /// Mensagem legível.
    pub message: String,
}

impl WorkflowError {
    /// Cria uma falha com código e mensagem.
    pub fn new(code: WorkflowErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }

    /// Argumento inválido.
    pub fn invalid_argument(message: impl Into<String>) -> Self {
        Self::new(WorkflowErrorCode::InvalidArgument, message)
    }

    /// Script ilegível.
    pub fn script_parse(message: impl Into<String>) -> Self {
        Self::new(WorkflowErrorCode::ScriptParse, message)
    }

    /// Bloco `meta` inválido; lista todas as violações encontradas.
    pub fn meta_invalid(violations: &[String]) -> Self {
        Self::new(
            WorkflowErrorCode::MetaInvalid,
            format!("invalid meta: {}", violations.join("; ")),
        )
    }

    /// Execução cancelada, com ou sem motivo.
    pub fn cancelled(reason: Option<&str>) -> Self {
        let message = match reason {
            Some(reason) => format!("workflow run was cancelled ({reason})"),
            None => "workflow run was cancelled".to_owned(),
        };
        Self::new(WorkflowErrorCode::Cancelled, message)
    }

    /// Execução terminada com falha.
    pub fn run_failed(cause: impl Into<String>) -> Self {
        Self::new(
            WorkflowErrorCode::RunFailed,
            format!("workflow run failed: {}", cause.into()),
        )
    }

    /// Falha ao registrar a tool.
    pub fn registration(message: impl Into<String>) -> Self {
        Self::new(WorkflowErrorCode::Registration, message)
    }
}
