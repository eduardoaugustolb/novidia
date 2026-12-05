//! Erros públicos do crate.
//!
//! A biblioteca nunca usa `unwrap()`/`expect()`: qualquer falha de acesso ao
//! filesystem é convertida em [`ContextError`] e devolvida ao chamador.

use std::io;
use std::path::PathBuf;

use thiserror::Error;

/// Falha durante a coleta do contexto de tempo ou das instruções do workspace.
#[derive(Debug, Error)]
pub enum ContextError {
    /// Falha de leitura ou sondagem no filesystem.
    #[error("falha de IO ao acessar {path}: {source}")]
    Io {
        /// Caminho que falhou.
        path: PathBuf,
        /// Causa original.
        #[source]
        source: io::Error,
    },

    /// O conteúdo do arquivo não é UTF-8 válido.
    #[error("arquivo de instruções não é UTF-8 válido: {path}")]
    InvalidUtf8 {
        /// Caminho do arquivo inválido.
        path: PathBuf,
    },

    /// A montagem do contexto do modelo falhou.
    #[error("montagem do contexto falhou: {0}")]
    Context(String),
}

impl ContextError {
    /// Cria um erro de IO para o caminho informado.
    pub(crate) fn io(path: impl Into<PathBuf>, source: io::Error) -> Self {
        Self::Io {
            path: path.into(),
            source,
        }
    }
}
