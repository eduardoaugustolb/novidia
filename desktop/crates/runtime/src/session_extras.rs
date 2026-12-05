//! Tools extras registradas em toda sessão do agente.
//!
//! Além das tools do workspace, cada sessão recebe as tools de jobs, de
//! delegação (subagentes), a tool de skills e a tool de execução de programas
//! (`run_code`), além das tools dos servidores MCP conectados.

use std::sync::Arc;

use novidia_agent::ToolRegistry;
use novidia_deliverables::DeliverablesRuntime;
use novidia_guard_tools::{RepeatToolReminder, install_on_registry, shared};
use novidia_interaction_tools::{AskUserTool, QuestionSink};
use novidia_jobs::JobRegistry;
use novidia_ptc::PtcRuntime;
use novidia_sessionquery::{SessionQueryProvider, SessionQueryRuntime};
use novidia_skill::SkillCatalog;
use novidia_subagent::register_subagent_tools;

use crate::mcp::McpRuntime;
use crate::schedule::ScheduleRuntime;
use crate::skills::SkillTool;

/// Registra as tools de jobs na sessão.
pub fn register_job_tools(
    tools: &ToolRegistry,
    jobs: Arc<JobRegistry>,
) -> Result<(), novidia_agent::ToolRegistryError> {
    crate::jobs::register_job_tools(tools, jobs).map(|_| ())
}

/// Registra as tools de delegação na sessão e devolve o manager de subagentes.
pub fn register_delegation_tools(
    tools: &ToolRegistry,
    provider: Arc<dyn novidia_agent::ChatProvider>,
    model: &str,
    session_id: &str,
) -> Result<novidia_subagent::SubagentManager, String> {
    let manager = novidia_subagent::SubagentManager::new();
    let child_provider = novidia_subagent::InProcessProvider::new(provider)
        .with_tools(tools.clone())
        .with_model(model.to_owned());
    manager
        .register_provider(Arc::new(child_provider))
        .map_err(|error| error.to_string())?;
    register_subagent_tools(tools, manager.clone(), session_id)
        .map(|_| ())
        .map_err(|error| error.to_string())?;
    Ok(manager)
}

/// Registra a tool de skills na sessão.
pub fn register_skill_tools(tools: &ToolRegistry, skills: Arc<SkillCatalog>) -> Result<(), String> {
    SkillTool::register(skills, tools)
}

/// Registra a tool de execução de programas na sessão.
pub fn register_code_tools(
    tools: &ToolRegistry,
    runtime: Arc<dyn PtcRuntime>,
    session_id: &str,
) -> Result<(), novidia_agent::ToolRegistryError> {
    let tool = novidia_ptc::RunCodeTool::new(runtime).with_state_owner(Some(session_id.to_owned()));
    novidia_ptc::register_ptc_tool_with(tools, tool).map(|_| ())
}

/// Registra as tools dos servidores MCP conectados na sessão.
pub async fn register_mcp_tools(tools: &ToolRegistry, mcp: &McpRuntime) -> usize {
    mcp.register_tools(tools).await
}

/// Registra as tools de entregáveis (`present` e `workspace_changes`).
///
/// O runtime é compartilhado com o host, de modo que as entregas feitas pela
/// tool `present` fiquem disponíveis em `GET /deliverables`.
pub fn register_deliverable_tools(
    tools: &ToolRegistry,
    deliverables: &DeliverablesRuntime,
) -> Result<usize, String> {
    deliverables
        .register_tools(tools)
        .map_err(|error| error.to_string())
}

/// Registra as tools de agendamento (`schedule_*`) na sessão.
pub fn register_schedule_tools(
    tools: &ToolRegistry,
    schedule: &ScheduleRuntime,
    session_id: &str,
) -> Result<usize, String> {
    crate::schedule::register_schedule_tools(tools, schedule, session_id)
        .map_err(|error| error.to_string())
}

/// Registra a tool de perguntas ao usuário (`ask_user`).
pub fn register_question_tools(
    tools: &ToolRegistry,
    sink: Arc<dyn QuestionSink>,
) -> Result<usize, String> {
    AskUserTool::new(sink)
        .register_tools(tools)
        .map_err(|error| error.to_string())
}

/// Registra as tools de consulta de sessões (`list_workspace`, `list_session`).
pub fn register_session_query_tools(
    tools: &ToolRegistry,
    provider: Arc<dyn SessionQueryProvider>,
) -> Result<usize, String> {
    let runtime = SessionQueryRuntime::new(provider);
    runtime
        .register_tools(tools)
        .map_err(|error| error.to_string())
}

/// Instala o lembrete de tool repetida em todas as tools da sessão.
pub fn install_repeat_reminder(tools: &ToolRegistry) -> Result<usize, String> {
    let state = shared(RepeatToolReminder::with_defaults());
    install_on_registry(tools, state).map_err(|error| error.to_string())
}
