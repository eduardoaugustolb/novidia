//! Backend abstraction shared by the PTY and pipe implementations.
//!
//! A backend turns a [`SpawnSpec`] into a live [`TerminalProcess`]. The
//! process exposes byte oriented stdin/stdout, a resize operation, signal
//! delivery and an exit notification. Both the PTY backend and the pipe
//! fallback implement the same contract, so consumers never branch on the
//! execution mode.

use std::future::Future;
use std::pin::Pin;

use tokio::io::AsyncRead;
use tokio::sync::watch;

use crate::config::SpawnSpec;
use crate::error::Result;

/// Signals that may be delivered to a terminal process group.
///
/// The set matches the reference harness terminal seam.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TerminalSignal {
    /// Interrupt.
    SIGINT,
    /// Terminate.
    SIGTERM,
    /// Kill immediately.
    SIGKILL,
    /// Stop.
    SIGTSTP,
    /// Hang up.
    SIGHUP,
}

impl std::fmt::Display for TerminalSignal {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.name())
    }
}

impl TerminalSignal {
    /// POSIX signal number.
    pub const fn as_raw(self) -> i32 {
        match self {
            TerminalSignal::SIGINT => libc::SIGINT,
            TerminalSignal::SIGTERM => libc::SIGTERM,
            TerminalSignal::SIGKILL => libc::SIGKILL,
            TerminalSignal::SIGTSTP => libc::SIGTSTP,
            TerminalSignal::SIGHUP => libc::SIGHUP,
        }
    }

    /// Canonical signal name.
    pub const fn name(self) -> &'static str {
        match self {
            TerminalSignal::SIGINT => "SIGINT",
            TerminalSignal::SIGTERM => "SIGTERM",
            TerminalSignal::SIGKILL => "SIGKILL",
            TerminalSignal::SIGTSTP => "SIGTSTP",
            TerminalSignal::SIGHUP => "SIGHUP",
        }
    }

    /// Maps a POSIX signal number back to the typed signal.
    pub fn from_raw(raw: i32) -> Option<Self> {
        match raw {
            libc::SIGINT => Some(TerminalSignal::SIGINT),
            libc::SIGTERM => Some(TerminalSignal::SIGTERM),
            libc::SIGKILL => Some(TerminalSignal::SIGKILL),
            libc::SIGTSTP => Some(TerminalSignal::SIGTSTP),
            libc::SIGHUP => Some(TerminalSignal::SIGHUP),
            _ => None,
        }
    }
}

/// Exit status of a terminal process.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExitStatus {
    /// Exit code, or `None` when the process was terminated by a signal.
    pub code: Option<i32>,
    /// Signal number that terminated the process.
    pub signal: Option<i32>,
}

impl ExitStatus {
    /// Builds a status from a code.
    pub const fn from_code(code: i32) -> Self {
        ExitStatus {
            code: Some(code),
            signal: None,
        }
    }

    /// Builds a status from a terminating signal.
    pub const fn from_signal(signal: i32) -> Self {
        ExitStatus {
            code: None,
            signal: Some(signal),
        }
    }

    /// Whether the process exited with code zero.
    pub const fn success(&self) -> bool {
        matches!(self.code, Some(0))
    }
}

/// A live terminal process owned by a backend.
pub trait TerminalProcess: Send + Sync {
    /// Identifier of the backend that created the process.
    fn backend_name(&self) -> &'static str;

    /// Process id of the child, when the backend has one.
    fn pid(&self) -> Option<i32>;

    /// Writes bytes to the terminal input.
    fn write<'a>(&'a self, data: &'a [u8])
    -> Pin<Box<dyn Future<Output = Result<()>> + Send + 'a>>;

    /// Resizes the terminal window.
    fn resize(&self, rows: u16, cols: u16) -> Result<()>;

    /// Delivers a signal to the terminal process group.
    fn signal(&self, signal: TerminalSignal) -> Result<()>;

    /// Takes the output stream of the process.
    fn take_reader(&self) -> Result<Box<dyn AsyncRead + Send + Unpin>>;

    /// Closes the input side of the terminal.
    fn close_stdin(&self) -> Pin<Box<dyn Future<Output = Result<()>> + Send + '_>>;

    /// Subscribes to the exit notification of the process.
    fn subscribe_exit(&self) -> watch::Receiver<Option<ExitStatus>>;
}

/// Future returned by a backend spawn operation.
pub type SpawnFuture<'a> =
    Pin<Box<dyn Future<Output = Result<Box<dyn TerminalProcess>>> + Send + 'a>>;

/// Provider of terminal processes.
pub trait TerminalBackend: Send + Sync {
    /// Stable identifier of the backend, for example `pty` or `pipe`.
    fn type_name(&self) -> &'static str;

    /// Whether the backend can run in the current environment.
    fn is_available(&self) -> bool;

    /// Creates a live terminal process.
    ///
    /// The operation is asynchronous because the child process is created by
    /// the async process runtime.
    fn spawn<'a>(&'a self, spec: &'a SpawnSpec) -> SpawnFuture<'a>;
}
