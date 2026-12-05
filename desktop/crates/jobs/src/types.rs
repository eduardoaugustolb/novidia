//! Public vocabulary of the background-job subsystem.

use std::fmt;
use std::path::PathBuf;
use std::str::FromStr;
use std::time::Duration;

use serde::{Deserialize, Serialize};

/// Registry-issued identity of one background job.
///
/// Ids are opaque strings; the registry never interprets them beyond equality.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct JobId(String);

impl JobId {
    /// Wraps an already known id string.
    pub fn new(id: impl Into<String>) -> Self {
        Self(id.into())
    }

    /// Borrows the id as a string slice.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for JobId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl From<String> for JobId {
    fn from(value: String) -> Self {
        Self(value)
    }
}

impl From<&str> for JobId {
    fn from(value: &str) -> Self {
        Self(value.to_owned())
    }
}

impl From<JobId> for String {
    fn from(value: JobId) -> Self {
        value.0
    }
}

impl AsRef<str> for JobId {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

/// Failure to parse a [`JobId`] from a string.
#[derive(Debug, thiserror::Error)]
#[error("invalid job id: {0}")]
pub struct ParseJobIdError(String);

impl FromStr for JobId {
    type Err = ParseJobIdError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        if value.is_empty() {
            return Err(ParseJobIdError(value.to_owned()));
        }
        Ok(Self(value.to_owned()))
    }
}

/// Lifecycle state of one background job.
///
/// A job starts [`Running`](JobStatus::Running), may pass through
/// [`Stopping`](JobStatus::Stopping) when cancellation was requested, and
/// settles in exactly one terminal status.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobStatus {
    /// The process is live and still producing output.
    Running,
    /// Cancellation was requested; the process is still winding down.
    Stopping,
    /// The process finished successfully.
    Completed,
    /// The process was cancelled through [`JobRegistry::kill`].
    ///
    /// [`JobRegistry::kill`]: crate::JobRegistry::kill
    Killed,
    /// The process failed or exceeded its timeout.
    Failed,
}

impl JobStatus {
    /// Whether this status is terminal (the job will not change again).
    pub fn is_terminal(self) -> bool {
        matches!(self, Self::Completed | Self::Killed | Self::Failed)
    }
}

impl fmt::Display for JobStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let text = match self {
            Self::Running => "running",
            Self::Stopping => "stopping",
            Self::Completed => "completed",
            Self::Killed => "killed",
            Self::Failed => "failed",
        };
        f.write_str(text)
    }
}

/// Declaration of one background job to run.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct JobSpec {
    /// Executable to run, resolved through the process environment `PATH`.
    pub command: String,
    /// Arguments passed to the executable, without the executable itself.
    pub args: Vec<String>,
    /// Working directory of the process; the caller's directory when absent.
    pub cwd: Option<PathBuf>,
    /// Extra environment variables applied to the process.
    pub env: Vec<(String, String)>,
    /// Optional wall-clock limit; the process is killed when it elapses.
    pub timeout: Option<Duration>,
}

/// Compact projection of one job, used for listings.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct JobSummary {
    /// Registry-issued identity.
    pub id: JobId,
    /// Executable the job runs.
    pub command: String,
    /// Process id, absent when the process could not report one.
    pub pid: Option<u32>,
    /// Current lifecycle status.
    pub status: JobStatus,
    /// Unix epoch milliseconds when the job was registered.
    pub started_at_ms: u64,
    /// Unix epoch milliseconds when the job settled.
    pub finished_at_ms: Option<u64>,
    /// Exit code reported by the process, when it reported one.
    pub exit_code: Option<i32>,
    /// Total bytes of output produced so far, including evicted bytes.
    pub output_bytes: u64,
    /// Whether retention dropped older output chunks.
    pub truncated: bool,
}

/// Full projection of one job, including how it was started.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Job {
    /// Registry-issued identity.
    pub id: JobId,
    /// Executable the job runs.
    pub command: String,
    /// Arguments passed to the executable.
    pub args: Vec<String>,
    /// Working directory of the process.
    pub cwd: Option<PathBuf>,
    /// Extra environment variables applied to the process.
    pub env: Vec<(String, String)>,
    /// Process id, absent when the process could not report one.
    pub pid: Option<u32>,
    /// Current lifecycle status.
    pub status: JobStatus,
    /// Unix epoch milliseconds when the job was registered.
    pub started_at_ms: u64,
    /// Unix epoch milliseconds when the job settled.
    pub finished_at_ms: Option<u64>,
    /// Exit code reported by the process, when it reported one.
    pub exit_code: Option<i32>,
    /// Terminal reason, when the job settled.
    pub detail: Option<String>,
    /// Total bytes of output produced so far, including evicted bytes.
    pub output_bytes: u64,
    /// Bytes currently retained in the output ring.
    pub retained_bytes: u64,
    /// Whether retention dropped older output chunks.
    pub truncated: bool,
}

/// One retained slice of a job's output.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OutputChunk {
    /// Monotonic sequence number of this chunk within its job.
    pub seq: u64,
    /// Text captured for the chunk.
    pub text: String,
}

/// Result of reading a job's retained output.
///
/// The read is coalescing: every chunk produced since the caller's cursor is
/// handed out in one response, and the caller advances its cursor to
/// [`seq`](JobOutput::seq).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct JobOutput {
    /// Sequence number the next read should start from.
    pub seq: u64,
    /// Retained chunks produced at or after the requested cursor.
    pub chunks: Vec<OutputChunk>,
    /// Whether output was lost before the returned chunks.
    pub truncated: bool,
}

/// Terminal state of a settled job.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct JobOutcome {
    /// Status the job settled with.
    pub status: JobStatus,
    /// Exit code reported by the process, when it reported one.
    pub exit_code: Option<i32>,
    /// Unix epoch milliseconds when the job settled.
    pub finished_at_ms: u64,
    /// Terminal reason, when the job settled.
    pub detail: Option<String>,
}

/// Lifecycle and output notification published for one job.
///
/// A subscriber receives these events instead of polling the registry; the
/// terminal [`JobEvent::Finished`] event is the completion notice the owning
/// agent waits for.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum JobEvent {
    /// New output was appended to the job's ring.
    Output {
        /// Job the output belongs to.
        id: JobId,
        /// Sequence number of the newest chunk.
        seq: u64,
    },
    /// The job changed lifecycle status.
    Status {
        /// Job whose status changed.
        id: JobId,
        /// New status.
        status: JobStatus,
    },
    /// The job settled; this is the completion notice.
    Finished {
        /// Job that settled.
        id: JobId,
        /// Terminal state of the job.
        outcome: JobOutcome,
    },
    /// The job record was removed from the registry.
    Removed {
        /// Job that was removed.
        id: JobId,
    },
}
