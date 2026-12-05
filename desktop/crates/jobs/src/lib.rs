//! Background job subsystem of the NVIDIA harness.
//!
//! This crate is the Rust port of the `jobs`, `jobs-local` and `tool-jobs`
//! packages of the original TypeScript harness. A [`JobRegistry`] starts
//! background processes, retains their output in a bounded ring, and settles
//! each job exactly once. The owning agent observes a job through
//! [`JobRegistry::subscribe`], whose terminal [`JobEvent::Finished`] event is
//! the completion notice that replaces polling.
//!
//! ```no_run
//! # use novidia_jobs::{JobRegistry, JobSpec};
//! # async fn example() -> Result<(), novidia_jobs::JobError> {
//! let registry = JobRegistry::new();
//! let id = registry
//!     .spawn(JobSpec {
//!         command: "/bin/sh".to_owned(),
//!         args: vec!["-c".to_owned(), "echo hello".to_owned()],
//!         ..JobSpec::default()
//!     })
//!     .await?;
//! let outcome = registry.wait(&id).await?;
//! let output = registry.output(&id, 0).await;
//! # Ok(())
//! # }
//! ```

#![warn(missing_docs)]

mod error;
mod registry;
mod ring;
mod types;

pub use error::{JobError, Result};
pub use registry::{
    DEFAULT_EVENT_BUFFER, DEFAULT_OUTPUT_CAP_BYTES, DEFAULT_POLL_INTERVAL, JobRegistry,
    JobRegistryConfig,
};
pub use types::{
    Job, JobEvent, JobId, JobOutcome, JobOutput, JobSpec, JobStatus, JobSummary, OutputChunk,
    ParseJobIdError,
};
