use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use tracing::{debug, warn};

use crate::error::{Result, ToolError};
use crate::rtk::RtkTracker;

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalPolicy {
    /// Approve every protected operation without consulting an answerer.
    Always,
    /// Reject every protected operation without consulting an answerer.
    Never,
    /// Ask before filesystem mutations. Commands are only asked under `OnRequest`.
    OnWrite,
    /// Ask before every protected operation, including shell commands.
    #[default]
    OnRequest,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum ApprovalDecision {
    /// Allow this operation once. The grant is never persisted.
    AllowOnce,
    Reject,
    Cancel,
    #[default]
    Unavailable,
}

#[derive(Clone, Debug)]
pub struct ApprovalRequest {
    pub tool_name: String,
    pub operation: String,
    pub path: Option<PathBuf>,
    pub reason: String,
    pub destructive: bool,
    pub arguments: Option<serde_json::Value>,
}

#[derive(Debug, thiserror::Error)]
#[error("approval answerer failed: {0}")]
pub struct ApprovalHandlerError(pub String);

#[async_trait]
pub trait ApprovalHandler: Send + Sync {
    async fn request_approval(
        &self,
        request: ApprovalRequest,
    ) -> std::result::Result<ApprovalDecision, ApprovalHandlerError>;
}

#[derive(Clone, Debug, Serialize)]
pub struct ToolTraceEntry {
    pub tool_name: String,
    pub operation: String,
    pub approved: bool,
    pub detail: Option<String>,
}

#[derive(Clone, Debug)]
pub struct ToolLimits {
    pub max_read_bytes: u64,
    pub max_write_bytes: u64,
    pub max_output_bytes: usize,
    pub max_search_results: usize,
    pub default_command_timeout_ms: u64,
    pub max_command_timeout_ms: u64,
}

impl Default for ToolLimits {
    fn default() -> Self {
        Self {
            max_read_bytes: 1024 * 1024,
            max_write_bytes: 10 * 1024 * 1024,
            max_output_bytes: 64 * 1024,
            max_search_results: 250,
            default_command_timeout_ms: 120_000,
            max_command_timeout_ms: 600_000,
        }
    }
}

/// Execution context shared by all tools in one registry dispatch.
#[derive(Clone)]
pub struct ToolContext {
    root: PathBuf,
    approval_policy: ApprovalPolicy,
    approval_handler: Option<Arc<dyn ApprovalHandler>>,
    allow_outside_root: bool,
    limits: ToolLimits,
    trace: Arc<Mutex<Vec<ToolTraceEntry>>>,
    rtk: Arc<RtkTracker>,
}

impl ToolContext {
    pub async fn new(root: impl AsRef<Path>) -> Result<Self> {
        let root = root.as_ref();
        let canonical = tokio::fs::canonicalize(root)
            .await
            .map_err(|source| crate::error::io_error(root, source))?;
        Ok(Self {
            root: canonical,
            approval_policy: ApprovalPolicy::default(),
            approval_handler: None,
            allow_outside_root: false,
            limits: ToolLimits::default(),
            trace: Arc::new(Mutex::new(Vec::new())),
            rtk: Arc::new(RtkTracker::default()),
        })
    }

    pub fn with_root(root: impl Into<PathBuf>) -> Self {
        Self {
            root: root.into(),
            approval_policy: ApprovalPolicy::default(),
            approval_handler: None,
            allow_outside_root: false,
            limits: ToolLimits::default(),
            trace: Arc::new(Mutex::new(Vec::new())),
            rtk: Arc::new(RtkTracker::default()),
        }
    }

    pub fn with_approval_policy(mut self, policy: ApprovalPolicy) -> Self {
        self.approval_policy = policy;
        self
    }

    pub fn with_approval_handler(mut self, handler: Arc<dyn ApprovalHandler>) -> Self {
        self.approval_handler = Some(handler);
        self
    }

    /// Explicitly allow paths outside the root. This is opt-in and never implied by `cwd`.
    pub fn with_outside_root_allowed(mut self, allowed: bool) -> Self {
        self.allow_outside_root = allowed;
        self
    }

    pub fn with_limits(mut self, limits: ToolLimits) -> Self {
        self.limits = limits;
        self
    }

    /// Attaches a shared RTK tracker (on/off toggle + efficiency metrics).
    pub fn with_rtk(mut self, rtk: Arc<RtkTracker>) -> Self {
        self.rtk = rtk;
        self
    }

    /// Toggles RTK compression on or off for this context's tracker.
    pub fn with_rtk_enabled(self, enabled: bool) -> Self {
        self.rtk.set_enabled(enabled);
        self
    }

    /// Returns the RTK tracker for this context.
    pub fn rtk(&self) -> &Arc<RtkTracker> {
        &self.rtk
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn working_dir(&self) -> &Path {
        &self.root
    }

    pub fn approval_policy(&self) -> ApprovalPolicy {
        self.approval_policy
    }

    pub fn limits(&self) -> &ToolLimits {
        &self.limits
    }

    pub fn allows_outside_root(&self) -> bool {
        self.allow_outside_root
    }

    pub fn trace_entries(&self) -> Vec<ToolTraceEntry> {
        self.trace
            .lock()
            .map(|entries| entries.clone())
            .unwrap_or_else(|poisoned| poisoned.into_inner().clone())
    }

    pub(crate) fn record_trace(
        &self,
        tool_name: &str,
        operation: &str,
        approved: bool,
        detail: Option<String>,
    ) {
        let entry = ToolTraceEntry {
            tool_name: tool_name.to_owned(),
            operation: operation.to_owned(),
            approved,
            detail,
        };
        debug!(tool = tool_name, operation, approved, "tool execution");
        if let Ok(mut entries) = self.trace.lock() {
            entries.push(entry);
        } else {
            warn!("tool trace mutex was poisoned");
        }
    }

    /// Resolve and approve one protected operation before it can mutate state or execute a command.
    pub async fn approve(
        &self,
        tool_name: &str,
        operation: &str,
        path: Option<&Path>,
        reason: &str,
        destructive: bool,
    ) -> Result<()> {
        self.approve_with_args(tool_name, operation, path, reason, destructive, None)
            .await
    }

    /// Resolve and approve one protected operation with full structured tool arguments.
    pub async fn approve_with_args(
        &self,
        tool_name: &str,
        operation: &str,
        path: Option<&Path>,
        reason: &str,
        destructive: bool,
        arguments: Option<serde_json::Value>,
    ) -> Result<()> {
        let request = ApprovalRequest {
            tool_name: tool_name.to_owned(),
            operation: operation.to_owned(),
            path: path.map(Path::to_path_buf),
            reason: reason.to_owned(),
            destructive,
            arguments,
        };
        let decision = match self.approval_policy {
            ApprovalPolicy::Always => ApprovalDecision::AllowOnce,
            ApprovalPolicy::Never => ApprovalDecision::Reject,
            ApprovalPolicy::OnWrite if destructive => self.ask(request).await?,
            ApprovalPolicy::OnWrite => ApprovalDecision::AllowOnce,
            ApprovalPolicy::OnRequest => self.ask(request).await?,
        };
        let approved = decision == ApprovalDecision::AllowOnce;
        self.record_trace(tool_name, operation, approved, Some(reason.to_owned()));
        match decision {
            ApprovalDecision::AllowOnce => Ok(()),
            ApprovalDecision::Reject => Err(ToolError::ApprovalRejected {
                operation: operation.to_owned(),
            }),
            ApprovalDecision::Cancel => Err(ToolError::ApprovalCancelled {
                operation: operation.to_owned(),
            }),
            ApprovalDecision::Unavailable => Err(ToolError::ApprovalUnavailable {
                operation: operation.to_owned(),
            }),
        }
    }

    async fn ask(&self, request: ApprovalRequest) -> Result<ApprovalDecision> {
        let Some(handler) = &self.approval_handler else {
            return Ok(ApprovalDecision::Unavailable);
        };
        handler
            .request_approval(request.clone())
            .await
            .map_err(|error| ToolError::ApprovalHandler {
                operation: request.operation,
                message: error.0,
            })
    }
}
