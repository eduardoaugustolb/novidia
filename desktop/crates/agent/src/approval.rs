//! Approval policies and asynchronous approval callbacks.

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use thiserror::Error;

use crate::types::{ApprovalDecision, ApprovalRequest};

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
}

impl std::fmt::Debug for ApprovalPolicy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ApprovalPolicy::Auto => f.write_str("Auto"),
            ApprovalPolicy::AlwaysAsk => f.write_str("AlwaysAsk"),
            ApprovalPolicy::Callback(_) => f.write_str("Callback(..)"),
        }
    }
}

impl ApprovalPolicy {
    /// Whether a tool requiring approval runs without asking.
    pub fn auto_approves(&self) -> bool {
        matches!(self, ApprovalPolicy::Auto)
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
