//! Spawn configuration shared by every terminal backend.
//!
//! The configuration mirrors the semantics of the reference harness: an
//! explicit program/argv/cwd/environment, a terminal size, and bounded
//! scrollback retention. Environment entries always override the inherited
//! parent environment, matching the harness subprocess seam.

use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::error::{Result, TerminalError};

/// Default terminal height used when the caller does not specify one.
pub const DEFAULT_ROWS: u16 = 40;
/// Default terminal width used when the caller does not specify one.
pub const DEFAULT_COLS: u16 = 160;
/// Default number of retained scrollback lines.
pub const DEFAULT_SCROLLBACK_LINES: usize = 10_000;
/// Default number of retained scrollback bytes.
pub const DEFAULT_SCROLLBACK_MAX_BYTES: usize = 4 * 1024 * 1024;
/// Default grace period between `SIGTERM` and `SIGKILL` during teardown.
pub const DEFAULT_TERMINATE_GRACE: Duration = Duration::from_secs(2);
/// Default `TERM` value advertised to child processes.
pub const DEFAULT_TERM: &str = "xterm-256color";
/// Default `COLORTERM` value advertised to child processes.
pub const DEFAULT_COLORTERM: &str = "truecolor";

/// Identifies who owns a terminal session.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, Default, serde::Serialize, serde::Deserialize,
)]
#[serde(rename_all = "lowercase")]
pub enum TerminalOwner {
    /// Interactive terminal opened by the user.
    #[default]
    User,
    /// Command or shell session spawned by the agent.
    Agent,
}

impl TerminalOwner {
    /// Stable lowercase identifier for serialization and diagnostics.
    pub const fn as_str(self) -> &'static str {
        match self {
            TerminalOwner::User => "user",
            TerminalOwner::Agent => "agent",
        }
    }
}

/// Which backend should execute the process.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BackendPreference {
    /// Use a real PTY when the platform provides one, otherwise fall back to
    /// pipes. This is the default.
    #[default]
    Auto,
    /// Require a real PTY; fail when `/dev/ptmx` cannot be opened.
    Pty,
    /// Require plain pipes, even when a PTY is available.
    Pipe,
}

impl BackendPreference {
    /// Stable identifier of the preference, useful for diagnostics.
    pub const fn as_str(self) -> &'static str {
        match self {
            BackendPreference::Auto => "auto",
            BackendPreference::Pty => "pty",
            BackendPreference::Pipe => "pipe",
        }
    }
}

/// Fully resolved spawn request handed to a backend.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpawnSpec {
    /// Executable to run.
    pub program: PathBuf,
    /// Arguments passed to the executable.
    pub args: Vec<OsString>,
    /// Working directory of the child.
    pub cwd: Option<PathBuf>,
    /// Environment entries overriding the inherited parent environment.
    pub env: BTreeMap<String, String>,
    /// Whether the parent environment is inherited.
    pub inherit_env: bool,
    /// Initial terminal height in rows.
    pub rows: u16,
    /// Initial terminal width in columns.
    pub cols: u16,
}

/// User facing configuration of a [`crate::TerminalSession`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerminalConfig {
    /// Executable to run.
    pub program: PathBuf,
    /// Arguments passed to the executable.
    pub args: Vec<OsString>,
    /// Working directory of the child.
    pub cwd: Option<PathBuf>,
    /// Environment entries overriding the inherited parent environment.
    pub env: BTreeMap<String, String>,
    /// Whether the parent environment is inherited.
    pub inherit_env: bool,
    /// Initial terminal height in rows.
    pub rows: u16,
    /// Initial terminal width in columns.
    pub cols: u16,
    /// Maximum number of retained scrollback lines.
    pub scrollback_lines: usize,
    /// Maximum number of retained scrollback bytes.
    pub scrollback_max_bytes: usize,
    /// Backend selection.
    pub backend: BackendPreference,
    /// Grace period between `SIGTERM` and `SIGKILL`.
    pub terminate_grace: Duration,
    /// Who owns this terminal session (`user` or `agent`).
    pub owner: TerminalOwner,
}

impl TerminalConfig {
    /// Creates a configuration for `program` with harness defaults.
    pub fn new(program: impl Into<PathBuf>) -> Self {
        let mut env = BTreeMap::new();
        env.insert("TERM".to_owned(), DEFAULT_TERM.to_owned());
        env.insert("COLORTERM".to_owned(), DEFAULT_COLORTERM.to_owned());
        TerminalConfig {
            program: program.into(),
            args: Vec::new(),
            cwd: None,
            env,
            inherit_env: true,
            rows: DEFAULT_ROWS,
            cols: DEFAULT_COLS,
            scrollback_lines: DEFAULT_SCROLLBACK_LINES,
            scrollback_max_bytes: DEFAULT_SCROLLBACK_MAX_BYTES,
            backend: BackendPreference::Auto,
            terminate_grace: DEFAULT_TERMINATE_GRACE,
            owner: TerminalOwner::default(),
        }
    }

    /// Appends one argument.
    #[must_use]
    pub fn arg(mut self, arg: impl AsRef<OsStr>) -> Self {
        self.args.push(OsString::from(arg.as_ref()));
        self
    }

    /// Appends several arguments.
    #[must_use]
    pub fn args<I, S>(mut self, args: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        self.args
            .extend(args.into_iter().map(|arg| OsString::from(arg.as_ref())));
        self
    }

    /// Sets the working directory of the child.
    #[must_use]
    pub fn cwd(mut self, cwd: impl Into<PathBuf>) -> Self {
        self.cwd = Some(cwd.into());
        self
    }

    /// Adds or replaces one environment variable.
    #[must_use]
    pub fn env(mut self, key: impl Into<String>, value: impl Into<String>) -> Self {
        self.env.insert(key.into(), value.into());
        self
    }

    /// Adds or replaces several environment variables.
    #[must_use]
    pub fn envs<I, K, V>(mut self, entries: I) -> Self
    where
        I: IntoIterator<Item = (K, V)>,
        K: Into<String>,
        V: Into<String>,
    {
        for (key, value) in entries {
            self.env.insert(key.into(), value.into());
        }
        self
    }

    /// Chooses whether the parent environment is inherited.
    #[must_use]
    pub fn inherit_env(mut self, inherit: bool) -> Self {
        self.inherit_env = inherit;
        self
    }

    /// Sets the initial terminal size.
    #[must_use]
    pub fn size(mut self, rows: u16, cols: u16) -> Self {
        self.rows = rows;
        self.cols = cols;
        self
    }

    /// Sets the scrollback bounds.
    #[must_use]
    pub fn scrollback(mut self, lines: usize, max_bytes: usize) -> Self {
        self.scrollback_lines = lines;
        self.scrollback_max_bytes = max_bytes;
        self
    }

    /// Selects the backend.
    #[must_use]
    pub fn backend(mut self, backend: BackendPreference) -> Self {
        self.backend = backend;
        self
    }

    /// Sets the grace period between `SIGTERM` and `SIGKILL`.
    #[must_use]
    pub fn terminate_grace(mut self, grace: Duration) -> Self {
        self.terminate_grace = grace;
        self
    }

    /// Sets the owner of this terminal session.
    #[must_use]
    pub fn owner(mut self, owner: TerminalOwner) -> Self {
        self.owner = owner;
        self
    }

    /// Validates the configuration and converts it into a backend request.
    pub fn validate(&self) -> Result<SpawnSpec> {
        if self.program.as_os_str().is_empty() {
            return Err(TerminalError::InvalidConfig(
                "program must not be empty".to_owned(),
            ));
        }
        if self.rows == 0 || self.cols == 0 {
            return Err(TerminalError::InvalidConfig(
                "rows and cols must be greater than zero".to_owned(),
            ));
        }
        if self.scrollback_lines == 0 {
            return Err(TerminalError::InvalidConfig(
                "scrollback_lines must be greater than zero".to_owned(),
            ));
        }
        if self.scrollback_max_bytes == 0 {
            return Err(TerminalError::InvalidConfig(
                "scrollback_max_bytes must be greater than zero".to_owned(),
            ));
        }
        Ok(SpawnSpec {
            program: self.program.clone(),
            args: self.args.clone(),
            cwd: self.cwd.clone(),
            env: self.env.clone(),
            inherit_env: self.inherit_env,
            rows: self.rows,
            cols: self.cols,
        })
    }

    /// Builds the effective child environment.
    pub fn child_env(&self) -> BTreeMap<String, String> {
        let mut env = BTreeMap::new();
        if self.inherit_env {
            for (key, value) in std::env::vars_os() {
                if let Some(key) = key.to_str() {
                    env.insert(key.to_owned(), value.to_string_lossy().into_owned());
                }
            }
        }
        for (key, value) in &self.env {
            env.insert(key.clone(), value.clone());
        }
        env
    }

    /// Convenience helper that resolves the program path against `PATH`.
    pub fn resolve_program(&self) -> Result<PathBuf> {
        resolve_program(&self.program)
    }
}

/// Resolves `program` against `PATH` when it is not an absolute path.
pub fn resolve_program(program: &Path) -> Result<PathBuf> {
    if program.is_absolute() || program.components().count() > 1 {
        return Ok(program.to_path_buf());
    }
    let path = std::env::var_os("PATH").ok_or_else(|| {
        TerminalError::InvalidConfig("PATH is not set, cannot resolve program".to_owned())
    })?;
    for dir in std::env::split_paths(&path) {
        let candidate = dir.join(program);
        if candidate.is_file() {
            return Ok(candidate);
        }
    }
    Err(TerminalError::InvalidConfig(format!(
        "program `{}` was not found in PATH",
        program.display()
    )))
}
