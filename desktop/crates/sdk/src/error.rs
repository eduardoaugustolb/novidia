use std::fmt;

/// Resultado alias do crate.
pub type Result<T> = std::result::Result<T, SdkError>;

/// ErrosPublicos do SDK.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum SdkError {
    /// URL base do host invalida.
    #[error("URL base do host invalida: {0}")]
    InvalidBaseUrl(String),

    /// Falha HTTP do reqwest.
    #[error("falha HTTP: {0}")]
    Http(#[from] reqwest::Error),

    /// Resposta HTTP com status de erro.
    #[error("host respondeu {status}: {body}")]
    Status {
        /// Status HTTP recebido.
        status: u16,
        /// Corpo textual da resposta (truncado pelo cliente).
        body: String,
    },

    /// Payload JSON invalido ou incompativel com o contrato.
    #[error("payload invalido: {0}")]
    Decode(#[from] serde_json::Error),

    /// Resposta JSON-RPC de erro.
    #[error("erro JSON-RPC {code}: {message}")]
    Rpc {
        /// Codigo JSON-RPC.
        code: i64,
        /// Mensagem do agente.
        message: String,
    },

    /// Violacao de protocolo ou payload inesperado.
    #[error("violacao de protocolo: {0}")]
    Protocol(String),

    /// Transporte ACP fechado antes do fim da operacao.
    #[error("transporte ACP fechado: {0}")]
    TransportClosed(String),

    /// Timeout de uma operacao.
    #[error("timeout em {operation}")]
    Timeout {
        /// Nome da operacao que expirou.
        operation: String,
    },

    /// Falha de I/O no transporte ACP.
    #[error("falha de I/O: {0}")]
    Io(#[from] std::io::Error),
}

impl SdkError {
    /// Cria um erro de protocolo com mensagem formatada.
    pub fn protocol(message: impl fmt::Display) -> Self {
        Self::Protocol(message.to_string())
    }

    /// Cria um erro de transporte fechado.
    pub fn closed(message: impl fmt::Display) -> Self {
        Self::TransportClosed(message.to_string())
    }
}
