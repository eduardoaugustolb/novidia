use thiserror::Error;

/// Errors produced by the session store.
#[derive(Debug, Error)]
pub enum SessionError {
    #[error("database error: {0}")]
    Database(#[from] rusqlite::Error),

    #[error("serialization error: {0}")]
    Serialization(#[from] serde_json::Error),

    #[error("i/o error: {0}")]
    Io(#[from] std::io::Error),

    #[error("session not found: {0}")]
    SessionNotFound(String),

    #[error("message not found in session {session_id}: {message_id}")]
    MessageNotFound {
        session_id: String,
        message_id: String,
    },

    #[error("invalid value: {0}")]
    InvalidValue(String),

    #[error("database schema is newer than this build supports: {found} > {supported}")]
    UnsupportedSchema { found: u32, supported: u32 },
}

/// Convenient result alias for this crate.
pub type Result<T> = std::result::Result<T, SessionError>;
