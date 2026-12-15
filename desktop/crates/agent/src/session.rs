//! Minimal session contract consumed by the agent loop.

use std::ops::Range;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use thiserror::Error;

use crate::types::{ChatMessage, SessionEvent};

/// Errors produced by the session boundary.
#[derive(Debug, Error)]
pub enum SessionError {
    #[error("session read failed: {0}")]
    Read(String),
    #[error("session write failed: {0}")]
    Write(String),
}

/// Sink the agent loop writes to.
///
/// Expected `ivvo-session` counterpart: a session store exposing the
/// history, an append/replace operation and an event emitter.
#[async_trait]
pub trait SessionSink: Send + Sync {
    /// Current conversation history, oldest first.
    ///
    /// Shared ownership: sinks with a cache hand out the same allocation, so
    /// a cache hit costs an `Arc` clone instead of a deep clone of every
    /// message on every agent round.
    async fn history(&self) -> Result<Arc<Vec<ChatMessage>>, SessionError>;

    /// Appends one message to the history.
    async fn append(&self, message: ChatMessage) -> Result<(), SessionError>;

    /// Replaces `range` of the history with `messages`.
    async fn replace_range(
        &self,
        range: Range<usize>,
        messages: Vec<ChatMessage>,
    ) -> Result<(), SessionError>;

    /// Emits one session event to the UI/host.
    async fn emit(&self, event: SessionEvent) -> Result<(), SessionError>;
}

/// In-memory session sink, useful for tests and headless runs.
#[derive(Debug, Clone, Default)]
pub struct MemorySession {
    inner: Arc<Mutex<MemorySessionState>>,
}

#[derive(Debug, Default)]
struct MemorySessionState {
    messages: Arc<Vec<ChatMessage>>,
    events: Vec<SessionEvent>,
}

impl MemorySession {
    pub fn new() -> Self {
        Self::default()
    }

    /// Events emitted so far, in order.
    pub fn events(&self) -> Vec<SessionEvent> {
        self.inner
            .lock()
            .expect("session mutex poisoned")
            .events
            .clone()
    }

    /// Messages recorded so far, in order.
    pub fn messages(&self) -> Vec<ChatMessage> {
        self.inner
            .lock()
            .expect("session mutex poisoned")
            .messages
            .as_ref()
            .clone()
    }
}

#[async_trait]
impl SessionSink for MemorySession {
    async fn history(&self) -> Result<Arc<Vec<ChatMessage>>, SessionError> {
        Ok(Arc::clone(
            &self
                .inner
                .lock()
                .expect("session mutex poisoned")
                .messages,
        ))
    }

    async fn append(&self, message: ChatMessage) -> Result<(), SessionError> {
        let mut state = self.inner.lock().expect("session mutex poisoned");
        Arc::make_mut(&mut state.messages).push(message);
        Ok(())
    }

    async fn replace_range(
        &self,
        range: Range<usize>,
        messages: Vec<ChatMessage>,
    ) -> Result<(), SessionError> {
        let mut state = self.inner.lock().expect("session mutex poisoned");
        if range.start > range.end || range.end > state.messages.len() {
            return Err(SessionError::Write(format!(
                "invalid replacement range {range:?} for {} messages",
                state.messages.len()
            )));
        }
        Arc::make_mut(&mut state.messages).splice(range, messages);
        Ok(())
    }

    async fn emit(&self, event: SessionEvent) -> Result<(), SessionError> {
        self.inner
            .lock()
            .expect("session mutex poisoned")
            .events
            .push(event);
        Ok(())
    }
}
