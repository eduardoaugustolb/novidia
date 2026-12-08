use std::path::PathBuf;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

/// Lifecycle state of a session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionState {
    /// The session accepts new work.
    Active,
    /// The session is open but idle.
    Idle,
    /// The session is waiting for a tool approval.
    AwaitingApproval,
    /// The session ended because of an error.
    Error,
    /// The session was explicitly terminated.
    Terminated,
}

impl SessionState {
    /// Stable textual representation used in the database and in events.
    pub fn as_str(self) -> &'static str {
        match self {
            SessionState::Active => "active",
            SessionState::Idle => "idle",
            SessionState::AwaitingApproval => "awaiting_approval",
            SessionState::Error => "error",
            SessionState::Terminated => "terminated",
        }
    }

    /// Parses a value produced by [`SessionState::as_str`].
    pub fn from_str_lossy(value: &str) -> Option<Self> {
        match value {
            "active" => Some(SessionState::Active),
            "idle" => Some(SessionState::Idle),
            "awaiting_approval" => Some(SessionState::AwaitingApproval),
            "error" => Some(SessionState::Error),
            "terminated" => Some(SessionState::Terminated),
            _ => None,
        }
    }
}

/// Author of a message.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MessageRole {
    User,
    Assistant,
    System,
    Tool,
}

impl MessageRole {
    /// Stable textual representation used in the database.
    pub fn as_str(self) -> &'static str {
        match self {
            MessageRole::User => "user",
            MessageRole::Assistant => "assistant",
            MessageRole::System => "system",
            MessageRole::Tool => "tool",
        }
    }

    /// Parses a value produced by [`MessageRole::as_str`].
    pub fn from_str_lossy(value: &str) -> Option<Self> {
        match value {
            "user" => Some(MessageRole::User),
            "assistant" => Some(MessageRole::Assistant),
            "system" => Some(MessageRole::System),
            "tool" => Some(MessageRole::Tool),
            _ => None,
        }
    }
}

/// Token accounting reported for one message.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TokenUsage {
    pub input_tokens: u64,
    pub output_tokens: u64,
}

impl TokenUsage {
    /// Total number of tokens accounted for the message.
    pub fn total(&self) -> u64 {
        self.input_tokens.saturating_add(self.output_tokens)
    }
}

/// Content of a message, split into typed blocks.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum MessageBlock {
    Text {
        text: String,
    },
    ToolCall {
        call_id: String,
        name: String,
        arguments: serde_json::Value,
    },
    ToolResult {
        call_id: String,
        content: String,
        #[serde(default)]
        is_error: bool,
    },
    Reasoning {
        text: String,
    },
}

impl MessageBlock {
    /// Plain text carried by the block, when it has any.
    pub fn text(&self) -> Option<&str> {
        match self {
            MessageBlock::Text { text } | MessageBlock::Reasoning { text } => Some(text),
            MessageBlock::ToolResult { content, .. } => Some(content),
            MessageBlock::ToolCall { .. } => None,
        }
    }
}

/// One message stored in a session.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Message {
    pub id: String,
    pub role: MessageRole,
    pub blocks: Vec<MessageBlock>,
    pub created_at: DateTime<Utc>,
    #[serde(default)]
    pub usage: Option<TokenUsage>,
}

impl Message {
    /// Creates a message with the given identifier, role and blocks.
    pub fn new(id: impl Into<String>, role: MessageRole, blocks: Vec<MessageBlock>) -> Self {
        Self {
            id: id.into(),
            role,
            blocks,
            created_at: Utc::now(),
            usage: None,
        }
    }
}

/// Payload of a session event.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum SessionEventKind {
    MessageCreated {
        message_id: String,
        role: MessageRole,
    },
    TextDelta {
        message_id: String,
        delta: String,
    },
    ToolCalled {
        call_id: String,
        name: String,
        arguments: serde_json::Value,
    },
    ApprovalRequested {
        call_id: String,
        tool_name: String,
        #[serde(default)]
        reason: Option<String>,
    },
    StateChanged {
        from: SessionState,
        to: SessionState,
    },
    Error {
        message: String,
    },
    Terminated {
        #[serde(default)]
        reason: Option<String>,
    },
}

/// One entry of the append-only session log.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SessionEvent {
    /// Monotonic sequence number inside the session, starting at zero.
    pub seq: i64,
    pub kind: SessionEventKind,
    pub created_at: DateTime<Utc>,
}

impl SessionEvent {
    /// Creates an event with the given sequence number and payload.
    pub fn new(seq: i64, kind: SessionEventKind) -> Self {
        Self {
            seq,
            kind,
            created_at: Utc::now(),
        }
    }
}

/// A complete session: metadata, ordered messages and ordered events.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Session {
    pub id: String,
    pub title: Option<String>,
    pub working_directory: Option<PathBuf>,
    pub model: Option<String>,
    pub state: SessionState,
    #[serde(default)]
    pub pinned: bool,
    #[serde(default)]
    pub archived: bool,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub messages: Vec<Message>,
    pub events: Vec<SessionEvent>,
}

/// Options accepted when creating a session.
#[derive(Debug, Clone, Default)]
pub struct CreateSessionOptions {
    pub title: Option<String>,
    pub working_directory: Option<PathBuf>,
    pub model: Option<String>,
    pub state: Option<SessionState>,
    pub id: Option<String>,
}

/// Options accepted when updating session metadata.
#[derive(Debug, Clone, Default)]
pub struct UpdateSessionOptions {
    pub title: Option<String>,
    pub working_directory: Option<Option<PathBuf>>,
    pub pinned: Option<bool>,
    pub archived: Option<bool>,
}
