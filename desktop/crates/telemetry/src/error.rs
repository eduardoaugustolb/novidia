//! Erros públicos do crate de telemetria.

use thiserror::Error;

/// Falhas operacionais da telemetria e do feedback.
#[derive(Debug, Error)]
pub enum TelemetryError {
    /// Falha de leitura/escrita no armazenamento local.
    #[error("erro de io: {0}")]
    Io(#[from] std::io::Error),
    /// Falha de (de)serialização JSON.
    #[error("erro de json: {0}")]
    Json(#[from] serde_json::Error),
    /// Falha de (de)serialização YAML.
    #[error("erro de yaml: {0}")]
    Yaml(#[from] serde_yaml::Error),
    /// Falha de rede ao falar com o proxy ou com o endpoint de exportação.
    #[error("erro http: {0}")]
    Http(#[from] reqwest::Error),
    /// Configuração inválida ou incompleta.
    #[error("configuração inválida: {0}")]
    Config(String),
    /// Evento de telemetria inválido (versão desconhecida, campos obrigatórios).
    #[error("evento inválido: {0}")]
    InvalidEvent(String),
    /// Feedback inválido (mensagem vazia, tamanho excedido, categoria inválida).
    #[error("feedback inválido: {0}")]
    InvalidFeedback(String),
    /// O recorder foi encerrado e não aceita mais eventos.
    #[error("recorder encerrado")]
    RecorderClosed,
    /// Versão de esquema do evento posterior à suportada por esta biblioteca.
    #[error("versão de esquema {0} não suportada (máxima suportada: {1})")]
    UnsupportedVersion(u32, u32),
}
