//! Taxonomia de erros da área de trabalho.

use std::path::{Path, PathBuf};

use thiserror::Error;

/// Falhas operacionais da área de trabalho.
#[derive(Debug, Error)]
pub enum WorkspaceError {
    /// Falha de I/O com o caminho afetado.
    #[error("io error at {path}: {source}")]
    Io {
        /// Caminho onde a falha ocorreu.
        path: PathBuf,
        /// Erro original do sistema.
        #[source]
        source: std::io::Error,
    },

    /// O caminho resolve para fora da raiz do workspace.
    #[error("path escapes the workspace root: {path}")]
    PathEscape {
        /// Caminho rejeitado.
        path: PathBuf,
    },

    /// O caminho percorre um link simbólico.
    #[error("path traverses a symbolic link: {path}")]
    Symlink {
        /// Caminho rejeitado.
        path: PathBuf,
    },

    /// O caminho não é utilizável (absoluto, vazio ou malformado).
    #[error("invalid path {path}: {reason}")]
    InvalidPath {
        /// Caminho rejeitado.
        path: PathBuf,
        /// Motivo da rejeição.
        reason: String,
    },

    /// O alvo não existe.
    #[error("not found: {path}")]
    NotFound {
        /// Caminho ausente.
        path: PathBuf,
    },

    /// O alvo já existe e a operação exige ausência.
    #[error("already exists: {path}")]
    AlreadyExists {
        /// Caminho existente.
        path: PathBuf,
    },

    /// O alvo existe mas não é um arquivo regular.
    #[error("not a regular file: {path}")]
    NotRegularFile {
        /// Caminho inspecionado.
        path: PathBuf,
    },

    /// O conteúdo excede o limite de leitura.
    #[error("content of {path} is {size} bytes, above the {limit}-byte limit")]
    TooLarge {
        /// Caminho inspecionado.
        path: PathBuf,
        /// Tamanho observado.
        size: u64,
        /// Limite aplicado.
        limit: u64,
    },

    /// O conteúdo armazenado não corresponde ao hash registrado.
    #[error("attachment integrity check failed for {path}")]
    AttachmentCorrupt {
        /// Caminho inspecionado.
        path: PathBuf,
    },

    /// O front-matter do documento não pôde ser interpretado.
    #[error("invalid front matter: {reason}")]
    InvalidFrontMatter {
        /// Motivo da rejeição.
        reason: String,
    },

    /// Operação sem suporte no estado atual.
    #[error("unsupported operation: {reason}")]
    Unsupported {
        /// Motivo da rejeição.
        reason: String,
    },

    /// A árvore da área de trabalho está ausente ou incompleta.
    #[error("workspace is not initialized at {path}")]
    NotInitialized {
        /// Raiz inspecionada.
        path: PathBuf,
    },

    /// Falha de (de)serialização JSON.
    #[error("json error: {0}")]
    Json(#[from] serde_json::Error),
}

/// Resultado das operações da área de trabalho.
pub type Result<T> = std::result::Result<T, WorkspaceError>;

/// Constrói um erro de I/O já anotando com o caminho afetado.
pub(crate) fn io_error(path: impl AsRef<Path>, source: std::io::Error) -> WorkspaceError {
    WorkspaceError::Io {
        path: path.as_ref().to_path_buf(),
        source,
    }
}
