//! Erros raised pelo crate de entregáveis.

use thiserror::Error;

use novidia_agent::ToolRegistryError;

/// Erro levantado pelas operações do crate.
#[derive(Debug, Error)]
pub enum DeliverableError {
    /// Configuração inválida (limites não positivos, por exemplo).
    #[error("configuração inválida: {0}")]
    InvalidConfig(String),
    /// Falha ao registrar uma tool no registro do agente.
    #[error("falha ao registrar a tool: {0}")]
    Registration(#[from] ToolRegistryError),
    /// O arquivo declarado não existe.
    #[error(
        "não foi possível entregar {0}: arquivo não encontrado. Verifique o caminho, crie o arquivo se necessário e tente de novo."
    )]
    FileNotFound(String),
    /// O caminho declarado não é um arquivo regular (diretório, socket ou link simbólico final).
    #[error("não foi possível entregar {0}: não é um arquivo regular")]
    NotARegularFile(String),
    /// O agente não tem permissão para ler o caminho declarado.
    #[error("não foi possível entregar {0}: permissão negada")]
    PermissionDenied(String),
    /// Caminho inválido (vazio ou fora da raiz permitida).
    #[error("caminho inválido: {0}")]
    InvalidPath(String),
    /// O diretório não é um repositório git ou o git não está disponível.
    #[error("git indisponível para relatar mudanças do workspace: {0}")]
    GitUnavailable(String),
    /// Um comando git terminou com código diferente de zero.
    #[error("comando git falhou: {0}")]
    GitCommand(String),
    /// Erro de sistema de arquivos.
    #[error("erro de io: {0}")]
    Io(#[from] std::io::Error),
}

impl DeliverableError {
    /// Código estável do erro, usado nos metadados das tools.
    pub fn code(&self) -> &'static str {
        match self {
            Self::InvalidConfig(_) => "INVALID_CONFIG",
            Self::Registration(_) => "REGISTRATION_FAILED",
            Self::FileNotFound(_) => "FS_NOT_FOUND",
            Self::NotARegularFile(_) => "FS_NOT_REGULAR_FILE",
            Self::PermissionDenied(_) => "FS_PERMISSION_DENIED",
            Self::InvalidPath(_) => "INVALID_ARGS",
            Self::GitUnavailable(_) => "GIT_UNAVAILABLE",
            Self::GitCommand(_) => "GIT_COMMAND_FAILED",
            Self::Io(_) => "IO_ERROR",
        }
    }
}
