//! Typed errors produced by terminal sessions and backends.
//!
//! Every failure carries enough context to decide whether the operation can be
//! retried (for example [`TerminalError::BackendUnavailable`]) or whether the
//! session is broken (`spawn`, `io`, `closed`).

use std::io;

use crate::backend::TerminalSignal;

/// Result alias used throughout the crate.
pub type Result<T> = std::result::Result<T, TerminalError>;

/// Failures raised while creating, driving, or tearing down a terminal.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum TerminalError {
    /// The spawn request was rejected before any process was created.
    #[error("invalid terminal configuration: {0}")]
    InvalidConfig(String),

    /// The requested backend cannot run in this environment.
    #[error("terminal backend `{backend}` is unavailable: {reason}")]
    BackendUnavailable {
        /// Backend that was probed.
        backend: &'static str,
        /// Human readable reason for the rejection.
        reason: String,
    },

    /// No backend matched the requested preference.
    #[error("no terminal backend is available for the requested preference")]
    NoBackendAvailable,

    /// The child process could not be created.
    #[error("failed to spawn `{program}`: {source}")]
    Spawn {
        /// Program that was requested.
        program: String,
        /// Underlying operating system error.
        #[source]
        source: io::Error,
    },

    /// A PTY specific operation failed (opening the pair, attaching the
    /// controlling terminal, or resizing it).
    #[error("pty operation `{operation}` failed: {source}")]
    Pty {
        /// Operation that failed, for example `open` or `resize`.
        operation: &'static str,
        /// Underlying operating system error.
        #[source]
        source: io::Error,
    },

    /// An I/O operation on the terminal stream failed.
    #[error("terminal i/o operation `{operation}` failed: {source}")]
    Io {
        /// Operation that failed, for example `write`.
        #[source]
        source: io::Error,
        /// Operation that failed.
        operation: &'static str,
    },

    /// A signal could not be delivered to the terminal process group.
    #[error("failed to deliver `{signal}` to the terminal process group: {source}")]
    Signal {
        /// Signal that was requested.
        signal: TerminalSignal,
        /// Underlying operating system error.
        #[source]
        source: io::Error,
    },

    /// The session was already closed.
    #[error("terminal session is closed")]
    Closed,

    /// The session ended and no further output will arrive.
    #[error("terminal session reached end of output")]
    EndOfOutput,
}

impl TerminalError {
    /// Wraps an [`io::Error`] with an operation label.
    pub fn io(operation: &'static str, source: io::Error) -> Self {
        TerminalError::Io { operation, source }
    }
}

impl From<nix::errno::Errno> for TerminalError {
    fn from(value: nix::errno::Errno) -> Self {
        TerminalError::io("nix", io::Error::from_raw_os_error(value as i32))
    }
}
