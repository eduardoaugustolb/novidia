//! Error taxonomy shared by every configuration surface of the crate.

use std::path::PathBuf;

use thiserror::Error;

/// Result alias used throughout the crate.
pub type Result<T> = std::result::Result<T, ConfigError>;

/// Every failure a configuration surface can report.
#[derive(Debug, Error)]
pub enum ConfigError {
    /// A filesystem operation failed.
    #[error("io error at {path}: {source}")]
    Io {
        /// File the operation targeted.
        path: PathBuf,
        /// Underlying operating-system error.
        #[source]
        source: std::io::Error,
    },

    /// A document could not be parsed.
    #[error("invalid document at {path}: {message}")]
    Parse {
        /// File being parsed.
        path: PathBuf,
        /// Parser diagnostic, without the offending document contents.
        message: String,
    },

    /// A document could not be serialized.
    #[error("failed to serialize {what}: {message}")]
    Serialize {
        /// What was being serialized.
        what: String,
        /// Serializer diagnostic.
        message: String,
    },

    /// A value violated the field schema.
    #[error("invalid value for field \"{field}\": {message}")]
    Validation {
        /// Field whose value was refused.
        field: String,
        /// Why the value was refused.
        message: String,
    },

    /// The document names a field the schema does not declare.
    #[error("unknown field \"{field}\"")]
    UnknownField {
        /// Field name found in the document.
        field: String,
    },

    /// The requested field or account does not exist.
    #[error("{kind} \"{id}\" was not found")]
    NotFound {
        /// Kind of object that was looked up.
        kind: &'static str,
        /// Identifier that was looked up.
        id: String,
    },

    /// A write was refused because the stored revision moved on.
    #[error("configuration changed since it was read (expected revision {expected}, now {actual})")]
    Conflict {
        /// Revision the caller expected.
        expected: u64,
        /// Revision currently stored.
        actual: u64,
    },

    /// An account operation was refused because the account is busy.
    #[error("account \"{id}\" has requests in flight")]
    AccountBusy {
        /// Account that refused the operation.
        id: String,
    },

    /// Encryption or decryption failed.
    #[error("credential cryptography failed: {message}")]
    Crypto {
        /// Diagnostic that never contains secret material.
        message: String,
    },

    /// A credential key does not follow the `<provider>/<service>` grammar.
    #[error(
        "credential key \"{value}\" must be \"<provider>/<service>\" with lowercase hyphenated segments"
    )]
    InvalidCredentialKey {
        /// Rejected key.
        value: String,
    },
}

impl ConfigError {
    /// Wraps an I/O failure with the path that produced it.
    pub fn io(path: impl Into<PathBuf>, source: std::io::Error) -> Self {
        Self::Io {
            path: path.into(),
            source,
        }
    }

    /// Builds a validation failure for one field.
    pub fn validation(field: impl Into<String>, message: impl Into<String>) -> Self {
        Self::Validation {
            field: field.into(),
            message: message.into(),
        }
    }
}
