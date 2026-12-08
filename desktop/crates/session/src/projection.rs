use std::path::PathBuf;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::model::{MessageBlock, Session, SessionEventKind, SessionState, TokenUsage};

/// Derived view of a session, intended for the UI.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SessionProjection {
    /// Status derived from the persisted state and the event log.
    pub status: SessionState,
    pub message_count: usize,
    pub event_count: usize,
    pub tool_call_count: usize,
    pub pending_approval_count: usize,
    pub token_usage: TokenUsage,
    pub last_activity_at: DateTime<Utc>,
}

/// Lightweight row of the sessions list.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SessionSummary {
    pub id: String,
    pub title: Option<String>,
    pub working_directory: Option<PathBuf>,
    pub model: Option<String>,
    /// Status shown in the list.
    pub status: SessionState,
    pub state: SessionState,
    #[serde(default)]
    pub pinned: bool,
    #[serde(default)]
    pub archived: bool,
    pub message_count: usize,
    pub event_count: usize,
    pub token_usage: TokenUsage,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    /// Latest event time, falling back to the session update time.
    pub last_activity_at: DateTime<Utc>,
}

/// Derives the UI projection of a session from its state, messages and events.
pub fn project(session: &Session) -> SessionProjection {
    let mut tool_call_count = 0usize;
    let mut token_usage = TokenUsage::default();
    for message in &session.messages {
        for block in &message.blocks {
            if matches!(block, MessageBlock::ToolCall { .. }) {
                tool_call_count += 1;
            }
        }
        if let Some(usage) = message.usage {
            token_usage.input_tokens = token_usage.input_tokens.saturating_add(usage.input_tokens);
            token_usage.output_tokens = token_usage
                .output_tokens
                .saturating_add(usage.output_tokens);
        }
    }

    let pending_approval_count = pending_approvals(&session.events);

    let status = match session.state {
        SessionState::Terminated => SessionState::Terminated,
        SessionState::Error => SessionState::Error,
        _ if pending_approval_count > 0 => SessionState::AwaitingApproval,
        _ => session.state,
    };

    let last_activity_at = session
        .events
        .last()
        .map(|event| event.created_at)
        .unwrap_or(session.updated_at);

    SessionProjection {
        status,
        message_count: session.messages.len(),
        event_count: session.events.len(),
        tool_call_count,
        pending_approval_count,
        token_usage,
        last_activity_at,
    }
}

/// Counts approvals that were requested and not followed by the tool call.
pub fn pending_approvals(events: &[crate::model::SessionEvent]) -> usize {
    let mut pending: Vec<String> = Vec::new();
    for event in events {
        match &event.kind {
            SessionEventKind::ApprovalRequested { call_id, .. } => {
                if !pending.iter().any(|id| id == call_id) {
                    pending.push(call_id.clone());
                }
            }
            SessionEventKind::ToolCalled { call_id, .. } => {
                pending.retain(|id| id != call_id);
            }
            _ => {}
        }
    }
    pending.len()
}
