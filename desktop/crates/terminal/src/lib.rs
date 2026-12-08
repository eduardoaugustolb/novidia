//! Terminal execution for the NVIDIA harness native app.
//!
//! This crate is the Rust counterpart of the terminal packages of the
//! reference DeepSeek harness (`dsh-terminal`, `dsh-terminal-bash` and the
//! subprocess terminal seam). It provides:
//!
//! * [`TerminalSession`], an asynchronous session that owns one child process
//!   and exposes writing, resizing, output reading, exit status and cleanup;
//! * two interchangeable backends behind the [`TerminalBackend`] and
//!   [`TerminalProcess`] traits: a real Linux PTY ([`PtyBackend`]) and a
//!   pipe based fallback ([`PipeBackend`]) for environments without
//!   `/dev/ptmx`;
//! * [`TerminalParser`], a minimal ANSI parser that keeps a character grid
//!   and a bounded scrollback, so the native UI can render the terminal and
//!   read back previous output.
//!
//! # Example
//!
//! ```no_run
//! use novidia_terminal::{TerminalConfig, TerminalSession};
//!
//! # async fn example() -> novidia_terminal::Result<()> {
//! let config = TerminalConfig::new("/bin/sh")
//!     .arg("-c")
//!     .arg("echo hello")
//!     .size(24, 80);
//! let session = TerminalSession::spawn(config).await?;
//! session.write_str("echo hello\n").await?;
//! let status = session.wait_exit().await?;
//! assert!(status.success());
//! # Ok(())
//! # }
//! ```
//!
//! # Environment
//!
//! The child inherits the parent environment by default; entries configured
//! through [`TerminalConfig::env`] override the inherited values. The working
//! directory defaults to the current directory of the process.
//!
//! # Exit status
//!
//! [`ExitStatus`] carries the exit code of the child, or the signal that
//! terminated it. A child killed by a signal has no exit code, matching the
//! POSIX convention and the reference harness.

#![forbid(unsafe_op_in_unsafe_fn)]
#![warn(missing_docs)]

pub mod backend;
pub mod config;
pub mod error;
mod io;
pub mod parser;
pub mod pipe;
pub mod process;
pub mod pty;
pub mod scrollback;
pub mod session;

pub use backend::{ExitStatus, TerminalBackend, TerminalProcess, TerminalSignal};
pub use config::{
    BackendPreference, DEFAULT_COLORTERM, DEFAULT_COLS, DEFAULT_ROWS, DEFAULT_SCROLLBACK_LINES,
    DEFAULT_SCROLLBACK_MAX_BYTES, DEFAULT_TERM, DEFAULT_TERMINATE_GRACE, SpawnSpec,
    TerminalConfig, TerminalOwner,
};
pub use error::{Result, TerminalError};
pub use parser::TerminalParser;
pub use pipe::PipeBackend;
pub use pty::PtyBackend;
pub use scrollback::BoundedScrollback;
pub use session::{SessionStatus, TerminalOutput, TerminalSession};
