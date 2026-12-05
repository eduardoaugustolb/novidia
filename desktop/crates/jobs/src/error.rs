//! Errors reported by the background-job registry.

use crate::types::JobId;

/// Result alias used across the crate.
pub type Result<T> = std::result::Result<T, JobError>;

/// Failure of a background-job operation.
#[derive(Debug, thiserror::Error)]
pub enum JobError {
    /// The process could not be started.
    #[error("failed to spawn background job {command:?}: {source}")]
    Spawn {
        /// Executable that failed to start.
        command: String,
        /// Underlying operating-system error.
        #[source]
        source: std::io::Error,
    },
    /// The job id is unknown to the registry.
    #[error("unknown job {0}")]
    NotFound(JobId),
    /// The job is still live and cannot be removed.
    #[error("job {0} is still running")]
    StillRunning(JobId),
    /// The job declaration was rejected before anything started.
    #[error("invalid job spec: {0}")]
    InvalidSpec(String),
    /// The process could not be cancelled.
    #[error("failed to kill background job {id}: {source}")]
    Kill {
        /// Job whose process could not be cancelled.
        id: JobId,
        /// Underlying operating-system error.
        #[source]
        source: std::io::Error,
    },
    /// An internal invariant broke while running the job.
    #[error("background job {id} failed: {detail}")]
    Internal {
        /// Job that failed internally.
        id: JobId,
        /// Human-readable detail.
        detail: String,
    },
}
