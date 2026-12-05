use std::time::Duration;

/// Failure modes shared by every adapter in this crate.
#[derive(Debug, thiserror::Error)]
pub enum LlmError {
    #[error("adapter {adapter} is not configured correctly: {message}")]
    Config { adapter: String, message: String },

    #[error("adapter {adapter} timed out after {timeout_ms} ms")]
    Timeout { adapter: String, timeout_ms: u64 },

    #[error("adapter {adapter} transport failure: {source}")]
    Transport {
        adapter: String,
        #[source]
        source: reqwest::Error,
    },

    #[error("adapter {adapter} returned HTTP {status}: {message}")]
    HttpStatus {
        adapter: String,
        status: u16,
        message: String,
    },

    #[error("adapter {adapter} returned an invalid response: {message}")]
    InvalidResponse { adapter: String, message: String },

    #[error("adapter {adapter} stream failed: {message}")]
    Stream { adapter: String, message: String },
}

impl LlmError {
    pub(crate) fn config(adapter: &str, message: impl Into<String>) -> Self {
        Self::Config {
            adapter: adapter.to_owned(),
            message: message.into(),
        }
    }

    pub(crate) fn timeout(adapter: &str, timeout: Duration) -> Self {
        Self::Timeout {
            adapter: adapter.to_owned(),
            timeout_ms: timeout.as_millis() as u64,
        }
    }

    pub(crate) fn transport(adapter: &str, source: reqwest::Error) -> Self {
        Self::Transport {
            adapter: adapter.to_owned(),
            source,
        }
    }

    pub(crate) fn invalid_response(adapter: &str, message: impl Into<String>) -> Self {
        Self::InvalidResponse {
            adapter: adapter.to_owned(),
            message: message.into(),
        }
    }
}

/// Result alias used by the adapter trait and its implementations.
pub type LlmResult<T> = Result<T, LlmError>;
