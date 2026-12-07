//! Bridge between the workspace tools and the agent loop.
//!
//! The harness exposes one tool surface to the model: the tools of
//! `novidia-tools` (filesystem, search and shell) adapted to the `Tool`
//! contract of `novidia-agent`. The adapter carries the per-session
//! [`novidia_tools::ToolContext`], so approvals requested by a tool reach the
//! same resolver the agent loop uses.

use std::sync::Arc;

use async_trait::async_trait;
use novidia_agent::tool::{Tool, ToolContext, ToolError, ToolOutput};
use novidia_tools::{ToolContext as WorkspaceContext, ToolOutput as WorkspaceOutput};
use serde_json::Value;

/// One workspace tool exposed to the model.
pub struct WorkspaceTool {
    tool: Arc<dyn novidia_tools::Tool>,
    context: WorkspaceContext,
}

impl WorkspaceTool {
    /// Wrap a workspace tool with the context it must run in.
    pub fn new(tool: Arc<dyn novidia_tools::Tool>, context: WorkspaceContext) -> Self {
        Self { tool, context }
    }
}

#[async_trait]
impl Tool for WorkspaceTool {
    fn name(&self) -> &str {
        self.tool.name()
    }

    fn description(&self) -> &str {
        self.tool.description()
    }

    fn parameters_schema(&self) -> Value {
        self.tool.input_schema()
    }

    async fn execute(
        &self,
        arguments: Value,
        _context: ToolContext,
    ) -> Result<ToolOutput, ToolError> {
        let output: WorkspaceOutput = self
            .tool
            .call(arguments, &self.context)
            .await
            .map_err(|error| ToolError::new(error.to_string()))?;
        let mut metadata = serde_json::Map::new();
        metadata.insert("data".to_string(), output.data);
        Ok(ToolOutput::text(output.content).with_metadata(metadata))
    }
}

/// Register every workspace tool into an agent tool registry.
pub fn register_workspace_tools(
    registry: &novidia_agent::ToolRegistry,
    workspace: &novidia_tools::ToolRegistry,
    context: WorkspaceContext,
) -> Result<Vec<String>, ToolError> {
    let mut names = Vec::new();
    for tool in workspace.list() {
        registry
            .register(Arc::new(WorkspaceTool::new(
                Arc::clone(tool),
                context.clone(),
            )))
            .map_err(|error| ToolError::new(error.to_string()))?;
        names.push(tool.name().to_string());
    }
    Ok(names)
}

/// Approval handler that forwards the questions of the workspace tools to the
/// resolver of the session that called them.
struct WorkspaceApprovalHandler {
    resolver: Arc<dyn novidia_agent::approval::ApprovalResolver>,
}

#[async_trait]
impl novidia_tools::ApprovalHandler for WorkspaceApprovalHandler {
    async fn request_approval(
        &self,
        request: novidia_tools::ApprovalRequest,
    ) -> Result<novidia_tools::ApprovalDecision, novidia_tools::ApprovalHandlerError> {
        let agent_request = novidia_agent::types::ApprovalRequest {
            id: uuid::Uuid::new_v4().to_string(),
            tool_name: request.tool_name.clone(),
            call_id: None,
            reason: Some(request.reason.clone()),
            arguments: Some(serde_json::json!({
                "operation": request.operation,
                "path": request.path.map(|path| path.display().to_string()),
                "destructive": request.destructive,
            })),
        };
        match self.resolver.resolve(agent_request).await {
            Ok(novidia_agent::types::ApprovalDecision::Approved) => {
                Ok(novidia_tools::ApprovalDecision::AllowOnce)
            }
            Ok(novidia_agent::types::ApprovalDecision::Denied { reason }) => {
                let detail = reason.unwrap_or_else(|| "execução recusada pelo usuário".to_string());
                Err(novidia_tools::ApprovalHandlerError(detail))
            }
            Err(error) => Err(novidia_tools::ApprovalHandlerError(error.to_string())),
        }
    }
}

/// Resolver that approves every request; used by the harness prototype loop,
/// which is not bound to a session.
pub struct AutoApprove;

#[async_trait]
impl novidia_agent::approval::ApprovalResolver for AutoApprove {
    async fn resolve(
        &self,
        _request: novidia_agent::types::ApprovalRequest,
    ) -> Result<novidia_agent::types::ApprovalDecision, novidia_agent::approval::ApprovalError>
    {
        Ok(novidia_agent::types::ApprovalDecision::approved())
    }
}

/// Build the tool registry of one session: every workspace tool, bound to a
/// context rooted at the workspace, with approvals routed to the session.
pub async fn build_session_tools(
    workspace: &novidia_tools::ToolRegistry,
    root: &std::path::Path,
    resolver: Arc<dyn novidia_agent::approval::ApprovalResolver>,
) -> Result<novidia_agent::ToolRegistry, String> {
    build_session_tools_with_rtk(
        workspace,
        root,
        resolver,
        Arc::new(novidia_tools::RtkTracker::default()),
    )
    .await
}

/// Build the tool registry of one session with a shared RTK tracker.
pub async fn build_session_tools_with_rtk(
    workspace: &novidia_tools::ToolRegistry,
    root: &std::path::Path,
    resolver: Arc<dyn novidia_agent::approval::ApprovalResolver>,
    rtk: Arc<novidia_tools::RtkTracker>,
) -> Result<novidia_agent::ToolRegistry, String> {
    let context = novidia_tools::ToolContext::new(root)
        .await
        .map_err(|error| error.to_string())?
        .with_approval_policy(novidia_tools::ApprovalPolicy::OnRequest)
        .with_approval_handler(Arc::new(WorkspaceApprovalHandler { resolver }))
        .with_rtk(rtk);
    let registry = novidia_agent::ToolRegistry::new();
    register_workspace_tools(&registry, workspace, context).map_err(|error| error.to_string())?;
    Ok(registry)
}
