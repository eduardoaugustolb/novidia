//! Integration runtime for the Ivvo Harness.
//!
//! This crate wires the plugin runtime, LLM adapter, persistent session store,
//! tools, skills and the local HTTP host into one reusable harness.

pub mod adapters;
pub mod approvals;
pub mod capabilities;
pub mod compaction;
mod config_scope;
pub mod context;
pub mod deliverables;
pub mod harness;
pub mod harness_features;
pub mod jobs;
pub mod mcp;
pub mod planner;
pub mod plugins;
pub mod questions;
pub mod remote;
pub mod schedule;
pub mod session;
pub mod session_extras;
pub mod skills;
mod subagents;
pub mod timeout;
pub mod toolbridge;
pub mod workflow;

pub use adapters::{LlmChatProvider, ModelProviderImpl};
pub use approvals::{
    Approvals, PendingApprovalRegistry, SessionAllowRules, SessionApprovalResolver,
};
pub use compaction::{
    COMPACTED_EVENT, CompactCommandHandler, CompactCommandRunner, CompactionRuntimeError,
    ContextCompactionSink, DEFAULT_MAX_CONTEXT_TOKENS, PRUNED_EVENT, SessionCompactionService,
    build_command_registry, build_compactor, build_session_command_registry, command_context,
    context_budget_for_model, default_pruner, prune_history, prune_history_owned,
    replace_persisted_history, session_compactor,
};
pub use context::{ContextSessionSink, context_runtime};
pub use deliverables::RuntimeDeliverablesProvider;
pub use harness::{EndpointFile, Harness, HarnessBuilder, HarnessError, RuntimeAgentLauncher};
pub use harness_features::{
    DEFAULT_COAUTHOR_EMAIL, DEFAULT_COAUTHOR_NAME, DiffRecorder, HarnessToolMiddleware, HookSpec,
    HooksConfig, SPILL_THRESHOLD_BYTES, apply_spill_policy, build_compact_unified_diff,
    ensure_coauthor_trailer, install_harness_middleware,
};
pub use jobs::{JobInspectTool, JobKillTool, JobStartTool, register_job_tools};
pub use mcp::{MAX_MCP_TOOLS_PER_SESSION, McpRuntime, ServerDescriptor, ServerStatus};
pub use plugins::{LlmPlugin, PluginResolverImpl, SessionPlugin, SkillPlugin, ToolsPlugin};
pub use questions::{QuestionBus, SessionQuestionSink, answer_from_payload};
pub use schedule::{
    DEFAULT_SCHEDULE_TICK, RuntimeScheduleProvider, ScheduleDeliveryTarget, ScheduleRuntime,
    ScheduleSessionRegistry, append_scheduled_message, register_schedule_tools,
};
pub use session::{
    CancellationRegistry, SessionEventPublisher, StoreSessionProvider, StoreSessionSink,
};
pub use skills::SkillTool;
