//! Bridge between the workspace tools and the agent loop.
//!
//! The harness exposes one tool surface to the model: the tools of
//! `ivvo-tools` (filesystem, search and shell) adapted to the `Tool`
//! contract of `ivvo-agent`. The adapter carries the per-session
//! [`ivvo_tools::ToolContext`], so approvals requested by a tool reach the
//! same resolver the agent loop uses.

use std::sync::Arc;

use async_trait::async_trait;
use ivvo_agent::approval::{
    ApprovalMode, SharedApprovalMode, read_approval_mode, shared_approval_mode,
    tool_auto_approved_in_mode,
};
use ivvo_agent::tool::{Tool, ToolContext, ToolError, ToolOutput};
use ivvo_tools::{ToolContext as WorkspaceContext, ToolOutput as WorkspaceOutput};
use serde_json::{Map, Value};

tokio::task_local! {
    static CURRENT_TOOL_CALL: (String, Value);
}

/// One workspace tool exposed to the model.
pub struct WorkspaceTool {
    tool: Arc<dyn ivvo_tools::Tool>,
    context: WorkspaceContext,
}

impl WorkspaceTool {
    /// Wrap a workspace tool with the context it must run in.
    pub fn new(tool: Arc<dyn ivvo_tools::Tool>, context: WorkspaceContext) -> Self {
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
        context: ToolContext,
    ) -> Result<ToolOutput, ToolError> {
        let output: WorkspaceOutput = CURRENT_TOOL_CALL
            .scope(
                (context.call_id, arguments.clone()),
                self.tool.call(arguments, &self.context),
            )
            .await
            .map_err(|error| ToolError::new(error.to_string()))?;
        let mut metadata = serde_json::Map::new();
        metadata.insert("data".to_string(), output.data);
        Ok(ToolOutput::text(output.content).with_metadata(metadata))
    }
}

/// Alias de migração e nome canônico correspondente.
///
/// Os aliases continuam registrados no registry do workspace, mas não são
/// expostos ao modelo quando a forma canônica existe: duas entradas com a
/// mesma função só confundem modelos menores.
const WORKSPACE_ALIASES: [(&str, &str); 6] = [
    ("read", "read_file"),
    ("write", "write_file"),
    ("edit", "edit_file"),
    ("list", "list_directory"),
    ("grep", "search"),
    ("bash", "run_command"),
];

/// Register every workspace tool into an agent tool registry.
pub fn register_workspace_tools(
    registry: &ivvo_agent::ToolRegistry,
    workspace: &ivvo_tools::ToolRegistry,
    context: WorkspaceContext,
) -> Result<Vec<String>, ToolError> {
    let available: std::collections::HashSet<String> = workspace
        .list()
        .iter()
        .map(|tool| tool.name().to_string())
        .collect();
    let mut names = Vec::new();
    for tool in workspace.list() {
        let canonical = WORKSPACE_ALIASES
            .iter()
            .find(|(alias, _)| *alias == tool.name())
            .map(|(_, canonical)| *canonical);
        if canonical.is_some_and(|canonical| available.contains(canonical)) {
            continue;
        }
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
/// resolver of the session that called them, respecting dynamic [`ApprovalMode`].
pub struct WorkspaceApprovalHandler {
    resolver: Arc<dyn ivvo_agent::approval::ApprovalResolver>,
    mode: SharedApprovalMode,
}

impl WorkspaceApprovalHandler {
    /// Creates a handler bound to `resolver` and dynamic `mode`.
    pub fn new(
        resolver: Arc<dyn ivvo_agent::approval::ApprovalResolver>,
        mode: SharedApprovalMode,
    ) -> Self {
        Self { resolver, mode }
    }
}

fn should_auto_approve_workspace_op(mode: ApprovalMode, tool_name: &str, operation: &str) -> bool {
    match mode {
        ApprovalMode::Yolo => true,
        ApprovalMode::AcceptEdits => {
            if matches!(operation, "command" | "delete") || tool_name == "delete_file" {
                return false;
            }
            tool_auto_approved_in_mode(mode, tool_name)
                || matches!(
                    operation,
                    "read" | "write" | "edit" | "create_directory" | "move"
                )
        }
        ApprovalMode::Normal => {
            operation == "read" || ivvo_agent::approval::is_pure_read_tool(tool_name)
        }
    }
}

fn merge_approval_arguments(
    task_args: Option<Value>,
    request: &ivvo_tools::ApprovalRequest,
) -> Value {
    let mut map = Map::new();
    if let Some(Value::Object(obj)) = task_args {
        for (k, v) in obj {
            map.insert(k, v);
        }
    }
    if let Some(Value::Object(obj)) = &request.arguments {
        for (k, v) in obj {
            map.insert(k.clone(), v.clone());
        }
    }
    map.insert(
        "operation".to_owned(),
        Value::String(request.operation.clone()),
    );
    if let Some(path) = &request.path {
        map.entry("path".to_owned())
            .or_insert_with(|| Value::String(path.display().to_string()));
    }
    map.insert("destructive".to_owned(), Value::Bool(request.destructive));
    Value::Object(map)
}

#[async_trait]
impl ivvo_tools::ApprovalHandler for WorkspaceApprovalHandler {
    async fn request_approval(
        &self,
        request: ivvo_tools::ApprovalRequest,
    ) -> Result<ivvo_tools::ApprovalDecision, ivvo_tools::ApprovalHandlerError> {
        let mode = read_approval_mode(&self.mode);
        if should_auto_approve_workspace_op(mode, &request.tool_name, &request.operation) {
            return Ok(ivvo_tools::ApprovalDecision::AllowOnce);
        }

        let (call_id, task_args) = CURRENT_TOOL_CALL
            .try_with(|(id, args)| (Some(id.clone()), Some(args.clone())))
            .unwrap_or((None, None));
        let full_arguments = merge_approval_arguments(task_args, &request);

        let agent_request = ivvo_agent::types::ApprovalRequest {
            id: uuid::Uuid::new_v4().to_string(),
            tool_name: request.tool_name.clone(),
            call_id,
            reason: Some(request.reason.clone()),
            arguments: Some(full_arguments),
        };
        match self.resolver.resolve(agent_request).await {
            Ok(ivvo_agent::types::ApprovalDecision::Approved) => {
                Ok(ivvo_tools::ApprovalDecision::AllowOnce)
            }
            Ok(ivvo_agent::types::ApprovalDecision::Denied { reason }) => {
                let detail = reason.unwrap_or_else(|| "execução recusada pelo usuário".to_string());
                Err(ivvo_tools::ApprovalHandlerError(detail))
            }
            Err(error) => Err(ivvo_tools::ApprovalHandlerError(error.to_string())),
        }
    }
}

/// Resolver that approves every request; used by the harness prototype loop,
/// which is not bound to a session.
pub struct AutoApprove;

#[async_trait]
impl ivvo_agent::approval::ApprovalResolver for AutoApprove {
    async fn resolve(
        &self,
        _request: ivvo_agent::types::ApprovalRequest,
    ) -> Result<ivvo_agent::types::ApprovalDecision, ivvo_agent::approval::ApprovalError>
    {
        Ok(ivvo_agent::types::ApprovalDecision::approved())
    }
}

/// Build the tool registry of one session: every workspace tool, bound to a
/// context rooted at the workspace, with approvals routed to the session.
pub async fn build_session_tools(
    workspace: &ivvo_tools::ToolRegistry,
    root: &std::path::Path,
    resolver: Arc<dyn ivvo_agent::approval::ApprovalResolver>,
) -> Result<ivvo_agent::ToolRegistry, String> {
    build_session_tools_with_rtk(
        workspace,
        root,
        resolver,
        Arc::new(ivvo_tools::RtkTracker::default()),
    )
    .await
}

/// Build the tool registry of one session with a shared RTK tracker.
pub async fn build_session_tools_with_rtk(
    workspace: &ivvo_tools::ToolRegistry,
    root: &std::path::Path,
    resolver: Arc<dyn ivvo_agent::approval::ApprovalResolver>,
    rtk: Arc<ivvo_tools::RtkTracker>,
) -> Result<ivvo_agent::ToolRegistry, String> {
    build_session_tools_with_mode(
        workspace,
        root,
        resolver,
        rtk,
        shared_approval_mode(ApprovalMode::Normal),
    )
    .await
}

/// Build the tool registry of one session with a shared RTK tracker and dynamic [`ApprovalMode`].
pub async fn build_session_tools_with_mode(
    workspace: &ivvo_tools::ToolRegistry,
    root: &std::path::Path,
    resolver: Arc<dyn ivvo_agent::approval::ApprovalResolver>,
    rtk: Arc<ivvo_tools::RtkTracker>,
    approval_mode: SharedApprovalMode,
) -> Result<ivvo_agent::ToolRegistry, String> {
    let context = ivvo_tools::ToolContext::new(root)
        .await
        .map_err(|error| error.to_string())?
        .with_approval_policy(ivvo_tools::ApprovalPolicy::OnRequest)
        .with_approval_handler(Arc::new(WorkspaceApprovalHandler::new(
            resolver,
            approval_mode,
        )))
        .with_rtk(rtk);
    let registry = ivvo_agent::ToolRegistry::new();
    register_workspace_tools(&registry, workspace, context).map_err(|error| error.to_string())?;
    Ok(registry)
}
