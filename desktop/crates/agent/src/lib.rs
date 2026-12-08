//! `novidia-agent`: tool registry, agent loop, approvals and compaction.
//!
//! The crate owns the minimal contracts it consumes (`ChatProvider` and
//! `SessionSink`) because `novidia-llm`, `novidia-session` and
//! `novidia-cordis` are still being implemented in parallel. The expected
//! integration surface is described in the crate report.

pub mod agent_loop;
pub mod approval;
pub mod cancel;
pub mod compaction;
pub mod plugin;
pub mod provider;
pub mod registry;
pub mod schema;
pub mod session;
pub mod tool;
pub mod types;

pub use agent_loop::{AgentError, AgentLoop, AgentLoopConfig, RetryConfig, RunOutcome};
pub use approval::{
    ApprovalError, ApprovalMode, ApprovalPolicy, ApprovalResolver, DEFAULT_APPROVAL_TIMEOUT,
    SharedApprovalMode, is_pure_read_tool, read_approval_mode, set_approval_mode,
    shared_approval_mode, tool_auto_approved_in_mode,
};
pub use cancel::CancellationToken;
pub use compaction::{
    CompactionConfig, CompactionError, CompactionOutcome, Compactor, ProviderSummarizer, Summarizer,
};
pub use plugin::{
    ToolPlugin, ToolPluginError, ToolPluginHandle, ToolSetupContext, install_tool_plugin,
};
pub use provider::{ChatProvider, ChatRequest, ProviderError, ProviderEvent, ToolSchema, Usage};
pub use registry::{FunctionTool, Registration, ToolRegistry, ToolRegistryError};
pub use schema::{
    ArgumentError, SchemaViolation, compact_schema_hint, parse_tool_arguments, repair_json_string,
    suggest_tool_name, validate_tool_arguments,
};
pub use session::{MemorySession, SessionError, SessionSink};
pub use tool::{Tool, ToolContext, ToolError, ToolMetadata, ToolOutput};
pub use types::{
    ApprovalDecision, ApprovalRequest, ChatMessage, ContentBlock, FinishReason, Role, SessionEvent,
    ToolCall, ToolCallResult,
};
