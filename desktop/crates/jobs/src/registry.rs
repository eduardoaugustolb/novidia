//! Process-local registry of background jobs.
//!
//! The registry owns the lifecycle of every job it starts: it spawns the
//! process, retains a bounded ring of its output, publishes lifecycle events
//! to subscribers, and settles the job exactly once. This is the Rust port of
//! the `jobs` / `jobs-local` seam of the original TypeScript harness.

use std::sync::{Arc, RwLock, RwLockReadGuard, RwLockWriteGuard};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use std::process::Stdio;
use tokio::io::{AsyncRead, AsyncReadExt};

use tokio::process::{Child, ChildStderr, ChildStdout, Command};
use tokio::sync::{Mutex, broadcast, watch};
use tokio::time::sleep;

use crate::error::{JobError, Result};
use crate::ring::OutputBuffer;
use crate::types::{Job, JobEvent, JobId, JobOutcome, JobSpec, JobStatus, JobSummary};

/// Default retention budget of one job's output ring (1 MiB).
pub const DEFAULT_OUTPUT_CAP_BYTES: usize = 1024 * 1024;

/// Default capacity of one job's event broadcast channel.
pub const DEFAULT_EVENT_BUFFER: usize = 256;

/// Default interval used to notice that a child process exited.
pub const DEFAULT_POLL_INTERVAL: Duration = Duration::from_millis(20);

/// Tunable limits of a [`JobRegistry`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JobRegistryConfig {
    /// Maximum bytes retained per job; older chunks are evicted beyond it.
    pub output_cap_bytes: usize,
    /// Capacity of each job's event broadcast channel.
    pub event_buffer: usize,
    /// Interval used to notice that a child process exited.
    pub poll_interval: Duration,
    /// Maximum number of settled jobs kept in the registry; older settled
    /// jobs are pruned when a new job starts. `None` keeps them all.
    pub finished_job_limit: Option<usize>,
}

impl Default for JobRegistryConfig {
    fn default() -> Self {
        Self {
            output_cap_bytes: DEFAULT_OUTPUT_CAP_BYTES,
            event_buffer: DEFAULT_EVENT_BUFFER,
            poll_interval: DEFAULT_POLL_INTERVAL,
            finished_job_limit: Some(64),
        }
    }
}

/// Mutable state of one running or settled job.
struct JobState {
    status: JobStatus,
    pid: Option<u32>,
    started_at_ms: u64,
    finished_at_ms: Option<u64>,
    exit_code: Option<i32>,
    detail: Option<String>,
    output: OutputBuffer,
    child: Option<Child>,
    kill_requested: bool,
}

/// One registered job.
struct JobEntry {
    id: JobId,
    command: String,
    args: Vec<String>,
    cwd: Option<std::path::PathBuf>,
    env: Vec<(String, String)>,
    state: Mutex<JobState>,
    events: broadcast::Sender<JobEvent>,
    outcome_tx: watch::Sender<Option<JobOutcome>>,
}

struct RegistryInner {
    jobs: RwLock<Vec<Arc<JobEntry>>>,
    config: JobRegistryConfig,
}

/// Registry of background jobs running in this process.
///
/// Every method is async and returns fresh projections; the registry never
/// hands out its internal state.
#[derive(Clone)]
pub struct JobRegistry {
    inner: Arc<RegistryInner>,
}

impl std::fmt::Debug for JobRegistry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("JobRegistry")
            .field("config", &self.inner.config)
            .finish_non_exhaustive()
    }
}

impl JobRegistry {
    /// Creates a registry with the default limits.
    pub fn new() -> Self {
        Self::with_config(JobRegistryConfig::default())
    }

    /// Creates a registry with explicit limits.
    pub fn with_config(config: JobRegistryConfig) -> Self {
        Self {
            inner: Arc::new(RegistryInner {
                jobs: RwLock::new(Vec::new()),
                config,
            }),
        }
    }

    /// Starts a background job and registers it.
    ///
    /// The call returns once the process was spawned and registered; the job
    /// keeps running in the background. Rejections happen before any process
    /// starts, so a failed call leaves no job behind.
    pub async fn spawn(&self, spec: JobSpec) -> Result<JobId> {
        if spec.command.trim().is_empty() {
            return Err(JobError::InvalidSpec(
                "command must not be empty".to_owned(),
            ));
        }

        let mut command = Command::new(&spec.command);
        command.args(&spec.args);
        if let Some(cwd) = spec.cwd.as_ref() {
            command.current_dir(cwd);
        }
        for (key, value) in &spec.env {
            command.env(key, value);
        }
        command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);

        let mut child = command.spawn().map_err(|source| JobError::Spawn {
            command: spec.command.clone(),
            source,
        })?;
        let pid = child.id();
        let stdout = child.stdout.take();
        let stderr = child.stderr.take();

        let id = new_job_id();
        let (events, _) = broadcast::channel(self.inner.config.event_buffer.max(1));
        let (outcome_tx, _) = watch::channel(None);
        let entry = Arc::new(JobEntry {
            id: id.clone(),
            command: spec.command.clone(),
            args: spec.args.clone(),
            cwd: spec.cwd.clone(),
            env: spec.env.clone(),
            state: Mutex::new(JobState {
                status: JobStatus::Running,
                pid,
                started_at_ms: now_ms(),
                finished_at_ms: None,
                exit_code: None,
                detail: None,
                output: OutputBuffer::new(self.inner.config.output_cap_bytes),
                child: Some(child),
                kill_requested: false,
            }),
            events,
            outcome_tx,
        });

        {
            let mut jobs = self.jobs_write();
            jobs.push(entry.clone());
        }
        self.prune_finished();

        tokio::spawn(monitor(
            entry,
            stdout,
            stderr,
            self.inner.config.poll_interval,
            spec.timeout,
        ));

        Ok(id)
    }

    /// Lists every registered job, in registration order.
    pub async fn list(&self) -> Vec<JobSummary> {
        let entries = self.entries();
        let mut summaries = Vec::with_capacity(entries.len());
        for entry in entries {
            summaries.push(summary_of(&entry).await);
        }
        summaries
    }

    /// Projects one job, without moving its output cursor.
    pub async fn get(&self, id: &JobId) -> Option<Job> {
        let entry = self.entry(id)?;
        let state = entry.state.lock().await;
        Some(Job {
            id: entry.id.clone(),
            command: entry.command.clone(),
            args: entry.args.clone(),
            cwd: entry.cwd.clone(),
            env: entry.env.clone(),
            pid: state.pid,
            status: state.status,
            started_at_ms: state.started_at_ms,
            finished_at_ms: state.finished_at_ms,
            exit_code: state.exit_code,
            detail: state.detail.clone(),
            output_bytes: state.output.total_bytes(),
            retained_bytes: state.output.retained_bytes(),
            truncated: state.output.truncated(),
        })
    }

    /// Reads the output produced since `since_seq`.
    ///
    /// The read is coalescing: every retained chunk produced at or after the
    /// cursor comes back in one response. An unknown job yields an empty
    /// result; use [`JobRegistry::try_output`] when that distinction matters.
    pub async fn output(&self, id: &JobId, since_seq: u64) -> crate::types::JobOutput {
        self.try_output(id, since_seq).await.unwrap_or_default()
    }

    /// Reads the output produced since `since_seq`, failing for unknown jobs.
    pub async fn try_output(&self, id: &JobId, since_seq: u64) -> Result<crate::types::JobOutput> {
        let entry = self
            .entry(id)
            .ok_or_else(|| JobError::NotFound(id.clone()))?;
        let state = entry.state.lock().await;
        Ok(state.output.read(since_seq))
    }

    /// Requests cancellation of a live job.
    ///
    /// The call is idempotent: cancelling an already settled job succeeds and
    /// leaves its terminal state untouched.
    pub async fn kill(&self, id: &JobId) -> Result<()> {
        let entry = self
            .entry(id)
            .ok_or_else(|| JobError::NotFound(id.clone()))?;
        let mut state = entry.state.lock().await;
        if state.status.is_terminal() {
            return Ok(());
        }
        state.kill_requested = true;
        state.status = JobStatus::Stopping;
        if let Some(child) = state.child.as_mut() {
            match child.try_wait() {
                Ok(Some(_)) => {}
                Ok(None) => {
                    child.start_kill().map_err(|source| JobError::Kill {
                        id: id.clone(),
                        source,
                    })?;
                }
                Err(source) => {
                    return Err(JobError::Kill {
                        id: id.clone(),
                        source,
                    });
                }
            }
        }
        drop(state);
        let _ = entry.events.send(JobEvent::Status {
            id: entry.id.clone(),
            status: JobStatus::Stopping,
        });
        Ok(())
    }

    /// Waits until the job settles and returns its terminal state.
    ///
    /// The wait is released by the registry's own settlement, never by a
    /// timeout; callers that need a bound should wrap the call themselves.
    pub async fn wait(&self, id: &JobId) -> Result<JobOutcome> {
        let entry = self
            .entry(id)
            .ok_or_else(|| JobError::NotFound(id.clone()))?;
        let mut receiver = entry.outcome_tx.subscribe();
        loop {
            if let Some(outcome) = receiver.borrow().clone() {
                return Ok(outcome);
            }
            receiver
                .changed()
                .await
                .map_err(|_| JobError::NotFound(id.clone()))?;
        }
    }

    /// Removes a settled job from the registry.
    ///
    /// Live jobs cannot be removed: cancel and await them first.
    pub async fn remove(&self, id: &JobId) -> Result<()> {
        let entry = self
            .entry(id)
            .ok_or_else(|| JobError::NotFound(id.clone()))?;
        {
            let state = entry.state.lock().await;
            if !state.status.is_terminal() {
                return Err(JobError::StillRunning(id.clone()));
            }
        }
        {
            let mut jobs = self.jobs_write();
            jobs.retain(|candidate| candidate.id != *id);
        }
        let _ = entry.events.send(JobEvent::Removed { id: id.clone() });
        Ok(())
    }

    /// Subscribes to one job's lifecycle and output events.
    ///
    /// The returned receiver receives the terminal
    /// [`JobEvent::Finished`] event when the job settles, which is the
    /// completion notice the owning agent waits for. Subscribing to an
    /// unknown job yields a closed receiver.
    pub fn subscribe(&self, id: &JobId) -> broadcast::Receiver<JobEvent> {
        match self.entry(id) {
            Some(entry) => entry.events.subscribe(),
            None => {
                let (sender, receiver) = broadcast::channel(1);
                drop(sender);
                receiver
            }
        }
    }

    /// Removes settled jobs, optionally keeping only the most recent ones.
    ///
    /// `max_age` bounds how old a settled job may be; `None` removes every
    /// settled job.
    pub async fn cleanup_finished(&self, max_age: Option<Duration>) -> Vec<JobId> {
        let now = now_ms();
        let removed: Vec<JobId> = {
            let mut jobs = self.jobs_write();
            let mut keep = Vec::with_capacity(jobs.len());
            let mut removed = Vec::new();
            for entry in jobs.drain(..) {
                let finished_at = entry
                    .outcome_tx
                    .borrow()
                    .as_ref()
                    .map(|outcome| outcome.finished_at_ms);
                let expired = match finished_at {
                    Some(finished_at_ms) => match max_age {
                        Some(age) => now.saturating_sub(finished_at_ms) >= age.as_millis() as u64,
                        None => true,
                    },
                    None => false,
                };
                if expired {
                    removed.push(entry.id.clone());
                } else {
                    keep.push(entry);
                }
            }
            *jobs = keep;
            removed
        };
        for id in &removed {
            if let Some(entry) = self.entry(id) {
                let _ = entry.events.send(JobEvent::Removed { id: id.clone() });
            }
        }
        removed
    }

    /// Number of registered jobs.
    pub async fn count(&self) -> usize {
        self.entries().len()
    }

    fn entries(&self) -> Vec<Arc<JobEntry>> {
        let jobs = self.jobs_read();
        jobs.clone()
    }

    fn entry(&self, id: &JobId) -> Option<Arc<JobEntry>> {
        let jobs = self.jobs_read();
        jobs.iter().find(|entry| entry.id == *id).cloned()
    }

    fn jobs_read(&self) -> RwLockReadGuard<'_, Vec<Arc<JobEntry>>> {
        self.inner
            .jobs
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn jobs_write(&self) -> RwLockWriteGuard<'_, Vec<Arc<JobEntry>>> {
        self.inner
            .jobs
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Drops the oldest settled jobs once the registry exceeds its limit.
    fn prune_finished(&self) {
        let Some(limit) = self.inner.config.finished_job_limit else {
            return;
        };
        let removed: Vec<JobId> = {
            let mut jobs = self.jobs_write();
            let mut excess = jobs.len().saturating_sub(limit);
            if excess == 0 {
                return;
            }
            let mut keep = Vec::with_capacity(jobs.len());
            let mut removed = Vec::new();
            for entry in jobs.drain(..) {
                if excess > 0 && entry.outcome_tx.borrow().is_some() {
                    removed.push(entry.id.clone());
                    excess -= 1;
                } else {
                    keep.push(entry);
                }
            }
            *jobs = keep;
            removed
        };
        for id in removed {
            if let Some(entry) = self.entry(&id) {
                let _ = entry.events.send(JobEvent::Removed { id });
            }
        }
    }
}

impl Default for JobRegistry {
    fn default() -> Self {
        Self::new()
    }
}

async fn summary_of(entry: &Arc<JobEntry>) -> JobSummary {
    let state = entry.state.lock().await;
    JobSummary {
        id: entry.id.clone(),
        command: entry.command.clone(),
        pid: state.pid,
        status: state.status,
        started_at_ms: state.started_at_ms,
        finished_at_ms: state.finished_at_ms,
        exit_code: state.exit_code,
        output_bytes: state.output.total_bytes(),
        truncated: state.output.truncated(),
    }
}

/// Issues a registry-unique job id.
fn new_job_id() -> JobId {
    let raw = uuid::Uuid::new_v4().simple().to_string();
    JobId::new(format!("job-{}", &raw[..16]))
}

/// Current Unix epoch time in milliseconds.
fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as u64)
        .unwrap_or(0)
}

/// Extracts the valid UTF-8 prefix of `buffer`, keeping an incomplete tail.
fn take_utf8(buffer: &mut Vec<u8>) -> String {
    let mut out = String::new();
    loop {
        match std::str::from_utf8(buffer) {
            Ok(text) => {
                out.push_str(text);
                buffer.clear();
                break;
            }
            Err(err) => {
                let valid = err.valid_up_to();
                let error_len = err.error_len();
                out.push_str(&String::from_utf8_lossy(&buffer[..valid]));
                match error_len {
                    Some(len) => {
                        out.push('\u{fffd}');
                        buffer.drain(..valid + len);
                    }
                    None => {
                        buffer.drain(..valid);
                        break;
                    }
                }
            }
        }
    }
    out
}

/// Reads one stream of the child process into the job's output ring.
async fn pump_stream<R>(entry: Arc<JobEntry>, mut reader: R)
where
    R: AsyncRead + Unpin,
{
    let mut buffer = vec![0_u8; 8192];
    let mut pending: Vec<u8> = Vec::new();
    loop {
        let read = match reader.read(&mut buffer).await {
            Ok(0) => break,
            Ok(count) => count,
            Err(err) => {
                tracing::debug!(job = %entry.id, %err, "background job stream read failed");
                break;
            }
        };
        pending.extend_from_slice(&buffer[..read]);
        let text = take_utf8(&mut pending);
        append_output(&entry, &text).await;
    }
    let text = take_utf8(&mut pending);
    append_output(&entry, &text).await;
}

/// Appends text to the job's ring and announces the new sequence number.
async fn append_output(entry: &Arc<JobEntry>, text: &str) {
    if text.is_empty() {
        return;
    }
    let seq = {
        let mut state = entry.state.lock().await;
        state.output.append(text)
    };
    if let Some(seq) = seq {
        let _ = entry.events.send(JobEvent::Output {
            id: entry.id.clone(),
            seq,
        });
    }
}

/// Watches the child process until it exits, then settles the job.
async fn monitor(
    entry: Arc<JobEntry>,
    stdout: Option<ChildStdout>,
    stderr: Option<ChildStderr>,
    poll_interval: Duration,
    timeout: Option<Duration>,
) {
    let stdout_task = stdout.map(|stream| tokio::spawn(pump_stream(entry.clone(), stream)));
    let stderr_task = stderr.map(|stream| tokio::spawn(pump_stream(entry.clone(), stream)));

    let deadline = timeout.map(|limit| Instant::now() + limit);
    let mut timed_out = false;

    let exit = loop {
        let mut finished = None;
        {
            let mut state = entry.state.lock().await;
            if let Some(child) = state.child.as_mut() {
                match child.try_wait() {
                    Ok(Some(status)) => {
                        finished = Some(status);
                        state.child = None;
                    }
                    Ok(None) => {}
                    Err(err) => {
                        tracing::warn!(job = %entry.id, %err, "failed to poll background job");
                    }
                }
            }
        }
        if let Some(status) = finished {
            break status;
        }

        if !timed_out {
            if let Some(deadline) = deadline {
                if Instant::now() >= deadline {
                    timed_out = true;
                    let mut state = entry.state.lock().await;
                    if let Some(child) = state.child.as_mut() {
                        match child.try_wait() {
                            Ok(Some(_)) => {}
                            Ok(None) => {
                                if let Err(err) = child.start_kill() {
                                    tracing::warn!(job = %entry.id, %err, "failed to kill timed out job");
                                }
                            }
                            Err(err) => {
                                tracing::warn!(job = %entry.id, %err, "failed to poll timed out job");
                            }
                        }
                    }
                    state.status = JobStatus::Stopping;
                    drop(state);
                    let _ = entry.events.send(JobEvent::Status {
                        id: entry.id.clone(),
                        status: JobStatus::Stopping,
                    });
                }
            }
        }

        sleep(poll_interval).await;
    };

    if let Some(task) = stdout_task {
        let _ = task.await;
    }
    if let Some(task) = stderr_task {
        let _ = task.await;
    }

    settle(entry, exit, timed_out, timeout).await;
}

/// Commits the terminal record of a job exactly once.
async fn settle(
    entry: Arc<JobEntry>,
    exit: std::process::ExitStatus,
    timed_out: bool,
    timeout: Option<Duration>,
) {
    let kill_requested = {
        let state = entry.state.lock().await;
        state.kill_requested
    };

    let (status, detail) = if timed_out {
        let limit = timeout.unwrap_or_default();
        (
            JobStatus::Failed,
            Some(format!("timed out after {limit:?}")),
        )
    } else if kill_requested {
        (JobStatus::Killed, Some("cancelled by request".to_owned()))
    } else if exit.success() {
        (JobStatus::Completed, None)
    } else {
        let reason = match exit.code() {
            Some(code) => format!("exited with code {code}"),
            None => "terminated by signal".to_owned(),
        };
        (JobStatus::Failed, Some(reason))
    };

    let outcome = {
        let mut state = entry.state.lock().await;
        if state.status.is_terminal() {
            return;
        }
        state.status = status;
        state.finished_at_ms = Some(now_ms());
        state.exit_code = exit.code();
        state.detail = detail.clone();
        JobOutcome {
            status,
            exit_code: exit.code(),
            finished_at_ms: state.finished_at_ms.unwrap_or_default(),
            detail: detail.clone(),
        }
    };

    entry.outcome_tx.send_replace(Some(outcome.clone()));
    let _ = entry.events.send(JobEvent::Finished {
        id: entry.id.clone(),
        outcome,
    });
}
