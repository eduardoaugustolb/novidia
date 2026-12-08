//! Erros produzidos pela camada de consulta de sessões.

use thiserror::Error;

use novidia_session::SessionError;

/// Erros da consulta de sessões e do registro das tools.
#[derive(Debug, Error)]
pub enum SessionQueryError {
    /// A sessão solicitada não existe no corpus consultado.
    #[error("sessão não encontrada: {0}")]
    SessionNotFound(String),

    /// O provider não conseguiu ler o corpus de sessões.
    #[error("falha ao consultar as sessões: {0}")]
    Query(String),

    /// O registry recusou o registro de uma tool.
    #[error("falha ao registrar a tool {tool}: {message}")]
    Registration {
        /// Nome da tool que não pôde ser registrada.
        tool: String,
        /// Motivo informado pelo registry.
        message: String,
    },

    /// Os argumentos recebidos pela tool são inválidos.
    #[error("argumento inválido: {0}")]
    InvalidArgument(String),
}

impl From<SessionError> for SessionQueryError {
    fn from(error: SessionError) -> Self {
        match error {
            SessionError::SessionNotFound(id) => SessionQueryError::SessionNotFound(id),
            other => SessionQueryError::Query(other.to_string()),
        }
    }
}

/// Resultado abreviado da camada de consulta.
pub type Result<T> = std::result::Result<T, SessionQueryError>;
