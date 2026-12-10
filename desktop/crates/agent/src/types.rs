//! Core message, tool-call and session-event vocabulary used by the agent loop.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// Author of a chat message.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    System,
    User,
    Assistant,
    Tool,
}

/// A tool call requested by the model.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    /// Parsed arguments. Providers usually deliver a JSON string; the agent
    /// parses and validates it before the tool runs.
    pub arguments: Value,
}

impl ToolCall {
    pub fn new(id: impl Into<String>, name: impl Into<String>, arguments: Value) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            arguments,
        }
    }
}

/// Structured result of one tool execution.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolCallResult {
    pub call_id: String,
    /// Model-facing content produced by the tool.
    pub content: Vec<ContentBlock>,
    /// Whether the execution failed.
    pub is_error: bool,
    /// Free-form metadata (durations, exit codes, structured payloads).
    #[serde(default)]
    pub metadata: Map<String, Value>,
}

impl ToolCallResult {
    pub fn success(call_id: impl Into<String>, content: Vec<ContentBlock>) -> Self {
        Self {
            call_id: call_id.into(),
            content,
            is_error: false,
            metadata: Map::new(),
        }
    }

    pub fn failure(call_id: impl Into<String>, content: Vec<ContentBlock>) -> Self {
        Self {
            call_id: call_id.into(),
            content,
            is_error: true,
            metadata: Map::new(),
        }
    }

    /// Text rendering of the result content, useful for logs and summaries.
    pub fn text(&self) -> String {
        self.content
            .iter()
            .filter_map(|block| match block {
                ContentBlock::Text { text } => Some(text.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n")
    }
}

/// One piece of message content.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ContentBlock {
    Text { text: String },
    ToolCall { call: ToolCall },
    ToolResult { result: ToolCallResult },
}

impl ContentBlock {
    pub fn text(text: impl Into<String>) -> Self {
        ContentBlock::Text { text: text.into() }
    }
}

/// One entry of the conversation history.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChatMessage {
    pub role: Role,
    pub content: Vec<ContentBlock>,
}

impl ChatMessage {
    pub fn new(role: Role, content: Vec<ContentBlock>) -> Self {
        Self { role, content }
    }

    pub fn system(text: impl Into<String>) -> Self {
        Self::new(Role::System, vec![ContentBlock::text(text)])
    }

    pub fn user(text: impl Into<String>) -> Self {
        Self::new(Role::User, vec![ContentBlock::text(text)])
    }

    pub fn assistant(text: impl Into<String>) -> Self {
        Self::new(Role::Assistant, vec![ContentBlock::text(text)])
    }

    pub fn tool_result(result: ToolCallResult) -> Self {
        Self::new(Role::Tool, vec![ContentBlock::ToolResult { result }])
    }

    /// Concatenated text of every text block in the message.
    pub fn text(&self) -> String {
        let mut parts: Vec<String> = Vec::new();
        for block in &self.content {
            match block {
                ContentBlock::Text { text } => parts.push(text.clone()),
                ContentBlock::ToolResult { result } => parts.push(result.text()),
                ContentBlock::ToolCall { .. } => {}
            }
        }
        parts.join("\n")
    }

    /// Tool calls carried by an assistant message.
    pub fn tool_calls(&self) -> Vec<&ToolCall> {
        self.content
            .iter()
            .filter_map(|block| match block {
                ContentBlock::ToolCall { call } => Some(call),
                _ => None,
            })
            .collect()
    }
}

/// Why the agent loop stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FinishReason {
    /// The model produced a final answer without requesting tools.
    Completed,
    /// The iteration budget was exhausted.
    MaxIterations,
    /// The model persisted in requesting tools blocked for repetition.
    ToolLoop,
    /// The run was cancelled through the cancellation token.
    Cancelled,
}

/// A pending approval question shown to a human.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ApprovalRequest {
    pub id: String,
    pub tool_name: String,
    pub call_id: Option<String>,
    /// Human-readable explanation of why approval is required.
    pub reason: Option<String>,
    /// Arguments of the call, shown to the human that approves it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub arguments: Option<Value>,
}

/// Outcome of an approval question.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum ApprovalDecision {
    Approved,
    Denied { reason: Option<String> },
}

impl ApprovalDecision {
    pub fn approved() -> Self {
        ApprovalDecision::Approved
    }

    pub fn denied(reason: impl Into<String>) -> Self {
        ApprovalDecision::Denied {
            reason: Some(reason.into()),
        }
    }

    pub fn is_approved(&self) -> bool {
        matches!(self, ApprovalDecision::Approved)
    }
}

/// Events emitted by the agent loop into the session.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum SessionEvent {
    TextDelta {
        text: String,
    },
    ToolCall {
        call: ToolCall,
    },
    ToolResult {
        result: ToolCallResult,
    },
    ApprovalRequested {
        request: ApprovalRequest,
    },
    ApprovalResolved {
        request_id: String,
        decision: ApprovalDecision,
    },
    Finished {
        reason: FinishReason,
    },
    Error {
        message: String,
    },
}
