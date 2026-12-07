mod command;
mod context;
mod error;
mod fs_tools;
mod path;
mod registry;
pub mod rtk;
mod search;
mod tool;

use std::sync::Arc;

use async_trait::async_trait;
use serde_json::Value;

pub use command::RunCommandTool;
pub use context::{
    ApprovalDecision, ApprovalHandler, ApprovalHandlerError, ApprovalPolicy, ApprovalRequest,
    ToolContext, ToolLimits, ToolTraceEntry,
};
pub use error::{Result, ToolError};
pub use fs_tools::{
    CreateDirectoryTool, DeleteFileTool, EditFileTool, ListDirectoryTool, MoveFileTool,
    ReadFileTool, WriteFileTool,
};
pub use registry::ToolRegistry;
pub use rtk::{
    RtkCategoryMetrics, RtkCompression, RtkMetricsSnapshot, RtkTracker, classify_command,
    compress_command_output,
};
pub use search::{GlobTool, SearchTool};
pub use tool::{Tool, ToolOutput, ToolSchema};

/// Register the complete filesystem and command suite under the canonical names.
pub fn register_standard_tools(registry: &mut ToolRegistry) -> Result<()> {
    registry.insert(Arc::new(ReadFileTool::new()))?;
    registry.insert(Arc::new(WriteFileTool::new()))?;
    registry.insert(Arc::new(EditFileTool::new()))?;
    registry.insert(Arc::new(ListDirectoryTool::new()))?;
    registry.insert(Arc::new(CreateDirectoryTool::new()))?;
    registry.insert(Arc::new(MoveFileTool::new()))?;
    registry.insert(Arc::new(DeleteFileTool::new()))?;
    registry.insert(Arc::new(SearchTool::new()))?;
    registry.insert(Arc::new(GlobTool::new()))?;
    registry.insert(Arc::new(RunCommandTool::new()))?;
    Ok(())
}

struct AliasTool {
    name: &'static str,
    description: &'static str,
    delegate: Arc<dyn Tool>,
}

#[async_trait]
impl Tool for AliasTool {
    fn name(&self) -> &str {
        self.name
    }

    fn description(&self) -> &str {
        self.description
    }

    fn input_schema(&self) -> Value {
        self.delegate.input_schema()
    }

    async fn call(&self, args: Value, ctx: &ToolContext) -> Result<ToolOutput> {
        self.delegate.call(args, ctx).await
    }
}

/// Register canonical tools plus the reference harness aliases (`read`, `write`, `edit`, `bash`).
/// Aliases are useful while migrating agents that already emit the original names.
pub fn register_standard_tools_with_aliases(registry: &mut ToolRegistry) -> Result<()> {
    register_standard_tools(registry)?;
    let aliases = [
        (
            "read",
            "Read a text file (alias for read_file).",
            Arc::new(ReadFileTool::new()) as Arc<dyn Tool>,
        ),
        (
            "write",
            "Create or replace a text file (alias for write_file).",
            Arc::new(WriteFileTool::new()),
        ),
        (
            "edit",
            "Edit literal text in a file (alias for edit_file).",
            Arc::new(EditFileTool::new()),
        ),
        (
            "list",
            "List directory entries (alias for list_directory).",
            Arc::new(ListDirectoryTool::new()),
        ),
        (
            "grep",
            "Search file contents (alias for search).",
            Arc::new(SearchTool::new()),
        ),
        (
            "bash",
            "Execute a bash command (alias for run_command).",
            Arc::new(RunCommandTool::new()),
        ),
    ];
    for (name, description, delegate) in aliases {
        registry.insert(Arc::new(AliasTool {
            name,
            description,
            delegate,
        }))?;
    }
    Ok(())
}
