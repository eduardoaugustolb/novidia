//! Approval policies and asynchronous approval callbacks.

use std::sync::{Arc, RwLock};
use std::time::Duration;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::types::{ApprovalDecision, ApprovalRequest};

/// Dynamic approval mode governing which tool categories require human confirmation.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalMode {
    /// Auto-allow pure read/search/list operations; ask on writes, edits, deletes, commands.
    #[default]
    Normal,
    /// Auto-approve workspace reads, writes, edits, and directory creation; ask on shell commands and deletes.
    AcceptEdits,
    /// Auto-approve all tool calls.
    Yolo,
}

/// Shared dynamically-updatable [`ApprovalMode`].
pub type SharedApprovalMode = Arc<RwLock<ApprovalMode>>;

/// Creates a new [`SharedApprovalMode`] initialized to `mode`.
pub fn shared_approval_mode(mode: ApprovalMode) -> SharedApprovalMode {
    Arc::new(RwLock::new(mode))
}

/// Reads the current [`ApprovalMode`].
pub fn read_approval_mode(mode: &SharedApprovalMode) -> ApprovalMode {
    *mode
        .read()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Updates the current [`ApprovalMode`].
pub fn set_approval_mode(mode: &SharedApprovalMode, next: ApprovalMode) {
    let mut guard = mode
        .write()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    *guard = next;
}

/// Returns whether `tool_name` is a pure read/search/list operation.
pub fn is_pure_read_tool(tool_name: &str) -> bool {
    matches!(
        tool_name,
        "read_file"
            | "read"
            | "list_directory"
            | "list"
            | "search"
            | "grep"
            | "glob"
            | "find_files"
            | "search_files"
    )
}

/// Returns whether `tool_name` is auto-approved under the given [`ApprovalMode`].
pub fn tool_auto_approved_in_mode(mode: ApprovalMode, tool_name: &str) -> bool {
    match mode {
        ApprovalMode::Yolo => true,
        ApprovalMode::AcceptEdits => {
            is_pure_read_tool(tool_name)
                || matches!(
                    tool_name,
                    "write_file"
                        | "write"
                        | "edit_file"
                        | "edit"
                        | "create_directory"
                        | "mkdir"
                        | "move_file"
                        | "move"
                )
        }
        ApprovalMode::Normal => is_pure_read_tool(tool_name),
    }
}

/// Errors raised by an approval callback.
#[derive(Debug, Error)]
pub enum ApprovalError {
    #[error("approval callback failed: {0}")]
    Failed(String),
}

/// Callback that resolves one approval request, possibly long after the
/// request was made (for example, when a UI answers it later).
#[async_trait]
pub trait ApprovalResolver: Send + Sync {
    async fn resolve(&self, request: ApprovalRequest) -> Result<ApprovalDecision, ApprovalError>;
}

/// Policy deciding whether a tool call needs human approval.
#[derive(Clone, Default)]
pub enum ApprovalPolicy {
    /// Approve automatically, without asking anybody.
    Auto,
    /// Always ask through the configured resolver.
    #[default]
    AlwaysAsk,
    /// Ask through a dedicated resolver.
    Callback(Arc<dyn ApprovalResolver>),
    /// Evaluate dynamically against a shared [`ApprovalMode`].
    Dynamic(SharedApprovalMode),
}

impl std::fmt::Debug for ApprovalPolicy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ApprovalPolicy::Auto => f.write_str("Auto"),
            ApprovalPolicy::AlwaysAsk => f.write_str("AlwaysAsk"),
            ApprovalPolicy::Callback(_) => f.write_str("Callback(..)"),
            ApprovalPolicy::Dynamic(mode) => f
                .debug_tuple("Dynamic")
                .field(&read_approval_mode(mode))
                .finish(),
        }
    }
}

impl ApprovalPolicy {
    /// Whether a tool requiring approval runs without asking.
    pub fn auto_approves(&self) -> bool {
        match self {
            ApprovalPolicy::Auto => true,
            ApprovalPolicy::Dynamic(mode) => read_approval_mode(mode) == ApprovalMode::Yolo,
            ApprovalPolicy::AlwaysAsk | ApprovalPolicy::Callback(_) => false,
        }
    }

    /// Whether the policy needs an interactive answer.
    pub fn requires_answer(&self) -> bool {
        !self.auto_approves()
    }
}

/// Default timeout applied to an approval question.
pub const DEFAULT_APPROVAL_TIMEOUT: Duration = Duration::from_secs(60);

/// Resolves one approval request with a timeout, failing closed.
pub(crate) async fn resolve_with_timeout(
    resolver: &dyn ApprovalResolver,
    request: ApprovalRequest,
    timeout: Duration,
) -> ApprovalDecision {
    match tokio::time::timeout(timeout, resolver.resolve(request)).await {
        Ok(Ok(decision)) => decision,
        Ok(Err(error)) => {
            ApprovalDecision::denied(format!("não foi possível obter a aprovação: {error}"))
        }
        Err(_) => ApprovalDecision::denied("tempo esgotado aguardando aprovação"),
    }
}
