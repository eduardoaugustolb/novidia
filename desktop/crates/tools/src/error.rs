use std::path::PathBuf;

use thiserror::Error;

#[derive(Debug, Error)]
pub enum ToolError {
    #[error("invalid arguments: {0}")]
    InvalidArguments(String),
    #[error("path escapes the working root: {0}")]
    PathEscape(PathBuf),
    #[error("symlink traversal is not allowed: {0}")]
    SymlinkTraversal(PathBuf),
    #[error("file is too large: {path} ({size} bytes exceeds the {limit}-byte limit)")]
    TooLarge {
        path: PathBuf,
        size: u64,
        limit: u64,
    },
    #[error("file not found: {0}")]
    NotFound(PathBuf),
    #[error("edit target was not unique: {path} contains {matches} occurrences of old_string")]
    EditNotUnique { path: PathBuf, matches: usize },
    #[error("approval was rejected for {operation}")]
    ApprovalRejected { operation: String },
    #[error("approval was cancelled for {operation}")]
    ApprovalCancelled { operation: String },
    #[error("approval is unavailable for {operation}")]
    ApprovalUnavailable { operation: String },
    #[error("approval handler failed for {operation}: {message}")]
    ApprovalHandler { operation: String, message: String },
    #[error("invalid regular expression: {0}")]
    InvalidRegex(String),
    #[error("invalid glob: {0}")]
    InvalidGlob(String),
    #[error("command timed out after {timeout_ms}ms")]
    CommandTimeout { timeout_ms: u64 },
    #[error("command could not be started: {0}")]
    CommandStart(String),
    #[error("I/O error at {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("tool is already registered: {0}")]
    DuplicateTool(String),
    #[error("unknown tool: {0}")]
    UnknownTool(String),
}

pub type Result<T> = std::result::Result<T, ToolError>;

pub(crate) fn io_error(path: impl Into<PathBuf>, source: std::io::Error) -> ToolError {
    match source.kind() {
        std::io::ErrorKind::NotFound => ToolError::NotFound(path.into()),
        _ => ToolError::Io {
            path: path.into(),
            source,
        },
    }
}
