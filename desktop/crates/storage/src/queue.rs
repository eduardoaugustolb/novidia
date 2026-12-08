use std::fs::{self, OpenOptions};
use std::io;
use std::path::PathBuf;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use thiserror::Error;

use crate::kv::{atomic_write, now_ms};

#[derive(Debug, Error)]
pub enum QueueError {
    #[error("io error: {0}")]
    Io(#[from] io::Error),
    #[error("json error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("queue item not found: {0}")]
    ItemNotFound(String),
    #[error("queue item already exists: {0}")]
    DuplicateItem(String),
    #[error("invalid queue name: {0}")]
    InvalidName(String),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QueueItem {
    pub id: String,
    pub payload: Value,
    pub attempts: u32,
    pub available_at_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeadLetter {
    pub item: QueueItem,
    pub reason: String,
    pub failed_at_ms: u64,
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct QueueState {
    pub ready: Vec<QueueItem>,
    pub in_flight: Vec<QueueItem>,
    pub dead_letters: Vec<DeadLetter>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RetryOutcome {
    Requeued,
    DeadLettered,
}

pub struct Queue {
    path: PathBuf,
    lock_path: PathBuf,
    max_attempts: u32,
    base_backoff: Duration,
}

impl Queue {
    pub fn new(
        root: impl Into<PathBuf>,
        name: &str,
        max_attempts: u32,
        base_backoff: Duration,
    ) -> Result<Self, QueueError> {
        if name.is_empty()
            || !name
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-')
        {
            return Err(QueueError::InvalidName(name.to_owned()));
        }
        let root = root.into();
        fs::create_dir_all(&root)?;
        Ok(Self {
            path: root.join(format!("{name}.json")),
            lock_path: root.join(format!("{name}.lock")),
            max_attempts: max_attempts.max(1),
            base_backoff,
        })
    }

    pub fn push(&self, id: impl Into<String>, payload: Value) -> Result<(), QueueError> {
        let id = id.into();
        self.update(|state| {
            if state
                .ready
                .iter()
                .chain(state.in_flight.iter())
                .any(|item| item.id == id)
            {
                return Err(QueueError::DuplicateItem(id));
            }
            state.ready.push(QueueItem {
                id,
                payload,
                attempts: 0,
                available_at_ms: now_ms(),
            });
            Ok(())
        })
    }

    pub fn peek(&self) -> Result<Option<QueueItem>, QueueError> {
        Ok(self.read_state()?.ready.first().cloned())
    }

    pub fn pop(&self) -> Result<Option<QueueItem>, QueueError> {
        let mut popped = None;
        self.update(|state| {
            if let Some(index) = state
                .ready
                .iter()
                .position(|item| item.available_at_ms <= now_ms())
            {
                let item = state.ready.remove(index);
                state.in_flight.push(item.clone());
                popped = Some(item);
            }
            Ok(())
        })?;
        Ok(popped)
    }

    pub fn ack(&self, id: &str) -> Result<(), QueueError> {
        self.update(|state| {
            let index = state
                .in_flight
                .iter()
                .position(|item| item.id == id)
                .ok_or_else(|| QueueError::ItemNotFound(id.to_owned()))?;
            state.in_flight.remove(index);
            Ok(())
        })
    }

    pub fn retry(&self, id: &str) -> Result<RetryOutcome, QueueError> {
        let mut outcome = RetryOutcome::Requeued;
        self.update(|state| {
            let index = state
                .in_flight
                .iter()
                .position(|item| item.id == id)
                .ok_or_else(|| QueueError::ItemNotFound(id.to_owned()))?;
            let mut item = state.in_flight.remove(index);
            item.attempts += 1;
            if item.attempts >= self.max_attempts {
                state.dead_letters.push(DeadLetter {
                    item: item.clone(),
                    reason: "maximum retry attempts exceeded".to_owned(),
                    failed_at_ms: now_ms(),
                });
                outcome = RetryOutcome::DeadLettered;
            } else {
                let delay = self
                    .base_backoff
                    .saturating_mul(2u32.saturating_pow(item.attempts - 1));
                item.available_at_ms = now_ms().saturating_add(delay.as_millis() as u64);
                state.ready.push(item);
            }
            Ok(())
        })?;
        Ok(outcome)
    }

    pub fn dead_letter(&self, id: &str, reason: impl Into<String>) -> Result<(), QueueError> {
        let reason = reason.into();
        self.update(|state| {
            let index = state
                .in_flight
                .iter()
                .position(|item| item.id == id)
                .ok_or_else(|| QueueError::ItemNotFound(id.to_owned()))?;
            let item = state.in_flight.remove(index);
            state.dead_letters.push(DeadLetter {
                item,
                reason,
                failed_at_ms: now_ms(),
            });
            Ok(())
        })
    }

    pub fn dead_letters(&self) -> Result<Vec<DeadLetter>, QueueError> {
        Ok(self.read_state()?.dead_letters)
    }

    pub fn len(&self) -> Result<usize, QueueError> {
        let state = self.read_state()?;
        Ok(state.ready.len() + state.in_flight.len())
    }

    pub fn is_empty(&self) -> Result<bool, QueueError> {
        Ok(self.len()? == 0)
    }

    fn read_state(&self) -> Result<QueueState, QueueError> {
        let lock = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(&self.lock_path)?;
        fs2::FileExt::lock_shared(&lock)
            .map_err(|error| QueueError::Io(io::Error::other(error.to_string())))?;
        let result = self.read_state_unlocked();
        let _ = fs2::FileExt::unlock(&lock);
        result
    }

    fn read_state_unlocked(&self) -> Result<QueueState, QueueError> {
        if !self.path.exists() {
            return Ok(QueueState::default());
        }
        let bytes = fs::read(&self.path)?;
        if bytes.is_empty() {
            return Ok(QueueState::default());
        }
        Ok(serde_json::from_slice(&bytes)?)
    }

    fn update<T>(
        &self,
        mutate: impl FnOnce(&mut QueueState) -> Result<T, QueueError>,
    ) -> Result<T, QueueError> {
        let lock = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(&self.lock_path)?;
        fs2::FileExt::lock_exclusive(&lock)
            .map_err(|error| QueueError::Io(io::Error::other(error.to_string())))?;
        let result = (|| {
            let mut state = self.read_state_unlocked()?;
            let output = mutate(&mut state)?;
            atomic_write(&self.path, &serde_json::to_vec_pretty(&state)?)?;
            Ok(output)
        })();
        let _ = fs2::FileExt::unlock(&lock);
        result
    }
}
