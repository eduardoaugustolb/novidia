//! Erros tipados do subsistema de subagentes.

use thiserror::Error;

/// Erro levantado quando a delegação ultrapassa a profundidade máxima.
///
/// Equivale ao `SubagentDepthError` do harness original: carrega a
/// profundidade tentada e o teto configurado.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("subagent depth {attempted_depth} exceeds max depth {max_depth}")]
pub struct SubagentDepthError {
    /// Profundidade que o novo filho teria.
    pub attempted_depth: usize,
    /// Teto de profundidade configurado no manager.
    pub max_depth: usize,
}

/// Falhas do subsistema de subagentes.
#[derive(Debug, Error)]
pub enum SubagentError {
    /// A profundidade do filho excede o limite configurado.
    #[error(transparent)]
    Depth(#[from] SubagentDepthError),
    /// O filho informado não existe no registro do manager.
    #[error("subagent not found: {0}")]
    NotFound(String),
    /// Nenhum provider registrado com o nome pedido.
    #[error("no provider registered for subagent \"{0}\"")]
    ProviderNotFound(String),
    /// O provider falhou durante a criação ou a execução do filho.
    #[error("provider \"{0}\" failed: {1}")]
    Provider(String, String),
    /// Os argumentos da operação são inválidos.
    #[error("invalid subagent arguments: {0}")]
    InvalidArguments(String),
    /// A operação foi cancelada antes de concluir.
    #[error("subagent operation cancelled")]
    Cancelled,
    /// O harness remoto respondeu com uma falha.
    #[error("remote harness failed: {0}")]
    Remote(String),
    /// O registro interno do manager foi corrompido por um panic.
    #[error("subagent registry lock poisoned")]
    Poisoned,
}
