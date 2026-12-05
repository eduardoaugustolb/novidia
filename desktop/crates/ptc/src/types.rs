//! Public vocabulary of the PTC execution seam.
//!
//! The seam runs one program against host-provided asynchronous functions and
//! reports what the program printed, what it returned and how it failed. A
//! failing program is a *field* of the result, never an exception of the
//! service: only caller misuse rejects the `run` call.

use serde::{Deserialize, Serialize};
use serde_json::Value as JsonValue;
use thiserror::Error;

/// Source evaluation form of a program.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PtcMode {
    /// The program is the body of one async function: it runs once, may use
    /// `return` and its memory dies with the call.
    #[default]
    FunctionBody,
    /// The program is a sequence of REPL statements evaluated one after the
    /// other. The environment is retained between statements and between runs
    /// of the same state owner.
    Repl,
    /// The program is a script: statements are evaluated in order and the
    /// environment is retained only when script persistence is enabled.
    Script,
}

/// File policy applied to the host bindings of one execution.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FilePolicy {
    /// File reads and directory listings are allowed, writes and commands are
    /// denied.
    ReadOnly,
    /// File reads, writes, listings and commands are allowed inside the
    /// workspace root.
    #[default]
    WorkspaceReadWrite,
    /// Every file operation and every command is denied.
    DenyAll,
}

/// Host function exposed to the program.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BindingKind {
    /// Reads a text file relative to the workspace root.
    ReadFile,
    /// Creates or replaces a text file relative to the workspace root.
    WriteFile,
    /// Lists a directory relative to the workspace root.
    ListDir,
    /// Runs a shell command inside the workspace root.
    RunCommand,
}

/// One host function exposed to the program under `name`.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct PtcBinding {
    /// Identifier visible to the program.
    pub name: String,
    /// Host implementation behind the identifier.
    pub kind: BindingKind,
}

impl PtcBinding {
    /// Builds one binding.
    pub fn new(name: impl Into<String>, kind: BindingKind) -> Self {
        Self {
            name: name.into(),
            kind,
        }
    }
}

/// Inputs of one program execution.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct PtcRequest {
    /// Program source in the runtime language.
    pub program: String,
    /// Evaluation form of the source.
    pub mode: PtcMode,
    /// Host functions the program may call.
    pub bindings: Vec<PtcBinding>,
    /// File policy enforced on those functions.
    pub file_policy: FilePolicy,
    /// Owner of the optional retained environment.
    pub state_owner: Option<String>,
    /// Elapsed budget in milliseconds. `None` uses the runtime default.
    pub timeout_ms: Option<u64>,
}

/// Outcome of one program execution.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PtcResult {
    /// Text the program printed.
    pub stdout: String,
    /// Completion value of the program, when it is representable as JSON.
    pub value: Option<JsonValue>,
    /// Present only when the program failed.
    pub error: Option<PtcFailure>,
    /// Wall-clock duration of the execution in milliseconds.
    pub duration_ms: u64,
    /// Whether the environment of this execution stays retained for the owner.
    pub retained: bool,
}

impl PtcResult {
    /// Builds a successful result.
    pub fn success(stdout: impl Into<String>, value: Option<JsonValue>, duration_ms: u64) -> Self {
        Self {
            stdout: stdout.into(),
            value,
            error: None,
            duration_ms,
            retained: false,
        }
    }
}

/// Why a program failed.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PtcFailureKind {
    /// The program threw or could not be parsed.
    Exception,
    /// The elapsed budget expired.
    Timeout,
    /// The caller aborted the execution.
    Abort,
    /// A binding violated the file policy.
    PolicyDenied,
    /// The completion value could not cross the JSON boundary.
    InvalidOutput,
    /// The runtime itself failed.
    Internal,
}

/// A program failure, phrased for the model that wrote the program.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct PtcFailure {
    /// Failure class.
    pub kind: PtcFailureKind,
    /// Human-readable detail.
    pub message: String,
}

impl PtcFailure {
    /// Builds a failure.
    pub fn new(kind: PtcFailureKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
        }
    }
}

/// Contract misuse of the PTC service.
#[derive(Debug, Error)]
pub enum PtcError {
    /// The request is not admissible.
    #[error("invalid request: {0}")]
    InvalidRequest(String),
    /// The runtime cannot serve the request right now.
    #[error("runtime unavailable: {0}")]
    Unavailable(String),
    /// The workspace root could not be prepared.
    #[error("workspace error: {0}")]
    Workspace(String),
}
