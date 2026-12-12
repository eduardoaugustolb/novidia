//! Providers de capacidades do harness plugged no host local.
//!
//! O host expõe as skills, os servidores MCP e o catálogo de tools do harness
//! nas rotas `/skills`, `/mcp/servers` e `/tools`. Este módulo implementa os
//! traits do host com os dados reais do runtime.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use novidia_host::{
    HostCapabilities, McpProvider, McpServerInfo, McpStatus, McpTransport, PlannerGoal,
    PlannerGoalMetric, PlannerPlan, PlannerPlanStep, PlannerPriority, PlannerProvider,
    PlannerStateResponse, PlannerStatus, PlannerTodo,
};
use novidia_host::{SkillInfo, SkillProvider, ToolCatalogProvider, ToolInfo};
use novidia_planner::{GoalStatus, Priority, TodoStatus};
use novidia_skill::SkillCatalog;
use novidia_tools::ToolRegistry as WorkspaceToolRegistry;

use crate::mcp::McpRuntime;
use crate::planner::PlannerRuntime;

/// Provider das skills descobertas na home e no workspace.
pub struct RuntimeSkillProvider {
    catalog: Arc<SkillCatalog>,
    home: Option<PathBuf>,
}

impl RuntimeSkillProvider {
    pub fn new(catalog: Arc<SkillCatalog>) -> Self {
        Self {
            catalog,
            home: None,
        }
    }

    pub(crate) fn scoped(catalog: Arc<SkillCatalog>, home: PathBuf) -> Self {
        Self {
            catalog,
            home: Some(home),
        }
    }

    fn summaries(catalog: &SkillCatalog) -> Vec<SkillInfo> {
        catalog
            .list()
            .into_iter()
            .map(|skill| SkillInfo {
                name: skill.name.clone(),
                description: skill.description.clone(),
                source: skill.scope.as_str().to_owned(),
                enabled: skill.invocation.model_invocable,
                user_invocable: skill.invocation.user_invocable,
                path: skill.path.to_string_lossy().into_owned(),
            })
            .collect()
    }
}

#[async_trait::async_trait]
impl SkillProvider for RuntimeSkillProvider {
    fn skills(&self) -> Vec<SkillInfo> {
        Self::summaries(&self.catalog)
    }

    async fn skills_for(&self, workspace: &Path) -> Vec<SkillInfo> {
        let Some(home) = &self.home else {
            return self.skills();
        };
        match crate::config_scope::skills(home, workspace).await {
            Ok(catalog) => Self::summaries(&catalog),
            Err(error) => {
                tracing::warn!(%error, "não foi possível carregar as skills do workspace");
                Vec::new()
            }
        }
    }
}

/// Provider das tools do workspace, das tools de sessão e dos servidores MCP.
pub struct RuntimeToolProvider {
    workspace_tools: Arc<WorkspaceToolRegistry>,
    snapshot: McpSnapshot,
    planner: Arc<PlannerRuntime>,
}

impl RuntimeToolProvider {
    pub fn new(
        workspace_tools: Arc<WorkspaceToolRegistry>,
        snapshot: McpSnapshot,
        planner: Arc<PlannerRuntime>,
    ) -> Self {
        Self {
            workspace_tools,
            snapshot,
            planner,
        }
    }
}

impl ToolCatalogProvider for RuntimeToolProvider {
    fn tools(&self) -> Vec<ToolInfo> {
        let mut tools: Vec<ToolInfo> = self
            .workspace_tools
            .list()
            .iter()
            .map(|tool| ToolInfo {
                name: tool.name().to_owned(),
                description: tool.description().to_owned(),
                source: "builtin".to_owned(),
            })
            .collect();
        tools.extend(session_tools());
        tools.extend(planner_tools(&self.planner));
        let servers = self
            .snapshot
            .lock()
            .map(|servers| servers.clone())
            .unwrap_or_default();
        for server in servers {
            for tool in server_tools(&server.name, &server.tools) {
                tools.push(tool);
            }
        }
        tools
    }
}

/// Tools registradas em toda sessão do agente, além das tools do workspace.
fn session_tools() -> Vec<ToolInfo> {
    [
        ("skill", "Carrega ou lista as skills disponíveis."),
        ("run_code", "Executa um programa e devolve a saída."),
        ("job_start", "Inicia um job em segundo plano."),
        ("job_inspect", "Consulta o estado de um job."),
        ("job_kill", "Cancela um job em execução."),
        ("delegate", "Delega uma tarefa a um subagente."),
        ("subagent_list", "Lista os subagentes da sessão."),
        ("subagent_message", "Envia uma mensagem a um subagente."),
        ("subagent_interrupt", "Interrompe um subagente."),
        ("ask_user", "Faz uma pergunta ao usuário."),
        ("present", "Entrega um arquivo ao usuário."),
        ("workspace_changes", "Lista as mudanças do workspace."),
        ("workflow", "Executa um workflow de etapas e tools."),
        ("list_workspace", "Lista as sessões do workspace."),
        ("list_session", "Lista as mensagens de uma sessão."),
        ("schedule_create", "Cria uma tarefa agendada."),
        ("schedule_list", "Lista as tarefas agendadas."),
        ("schedule_view", "Mostra uma tarefa agendada."),
        ("schedule_edit", "Edita uma tarefa agendada."),
        ("schedule_cancel", "Cancela uma tarefa agendada."),
        ("schedule_run_now", "Executa uma tarefa agendada agora."),
        (
            "schedule_history",
            "Mostra o histórico de execuções agendadas.",
        ),
    ]
    .into_iter()
    .map(|(name, description)| ToolInfo {
        name: name.to_owned(),
        description: description.to_owned(),
        source: "session".to_owned(),
    })
    .collect()
}

/// Tools do planner, compartilhadas entre o agente e a UI nativa.
fn planner_tools(planner: &PlannerRuntime) -> Vec<ToolInfo> {
    novidia_planner::tools::tool_schemas()
        .into_iter()
        .map(|schema| ToolInfo {
            name: schema.name,
            description: schema.description,
            source: format!("planner:{}", planner.source()),
        })
        .collect()
}

/// Provider dos servidores MCP, servido a partir do último retrato known.
pub struct RuntimeMcpProvider {
    snapshot: Arc<Mutex<Vec<McpServerInfo>>>,
    scope: Option<(PathBuf, PathBuf)>,
}

impl RuntimeMcpProvider {
    pub fn new(snapshot: Arc<Mutex<Vec<McpServerInfo>>>) -> Self {
        Self {
            snapshot,
            scope: None,
        }
    }

    pub(crate) fn scoped(snapshot: McpSnapshot, home: PathBuf, workspace: PathBuf) -> Self {
        Self {
            snapshot,
            scope: Some((home, workspace)),
        }
    }
}

impl McpProvider for RuntimeMcpProvider {
    fn mcp_servers(&self) -> Vec<McpServerInfo> {
        self.snapshot
            .lock()
            .map(|servers| servers.clone())
            .unwrap_or_default()
    }

    fn mcp_servers_for(&self, workspace: &Path) -> Vec<McpServerInfo> {
        let Some((home, primary)) = &self.scope else {
            return self.mcp_servers();
        };
        if primary.canonicalize().ok().as_deref() == Some(workspace) {
            return self.mcp_servers();
        }
        crate::mcp::configured_servers(home, workspace)
            .into_iter()
            .map(|server| McpServerInfo {
                name: server.name,
                transport: transport_of(&server.transport),
                command: server.command.unwrap_or_default(),
                url: server.url.unwrap_or_default(),
                status: McpStatus::Unknown,
                tools: Vec::new(),
            })
            .collect()
    }
}

/// Snapshot compartilhado do estado dos servidores MCP.
pub type McpSnapshot = Arc<Mutex<Vec<McpServerInfo>>>;

/// Atualiza o retrato dos servidores MCP.
pub async fn refresh_mcp_snapshot(mcp: &McpRuntime, snapshot: &McpSnapshot) {
    let statuses = mcp.statuses().await;
    let servers = statuses
        .into_iter()
        .map(|status| McpServerInfo {
            name: status.name,
            transport: transport_of(&status.transport),
            command: status.command.unwrap_or_default(),
            url: status.url.unwrap_or_default(),
            status: mcp_status_of(&status.status),
            tools: status.tools,
        })
        .collect();
    if let Ok(mut guard) = snapshot.lock() {
        *guard = servers;
    }
}

/// Monta as capabilities do host com os providers reais do runtime.
pub fn host_capabilities(
    catalog: Arc<SkillCatalog>,
    workspace_tools: Arc<WorkspaceToolRegistry>,
    snapshot: McpSnapshot,
    planner: Arc<PlannerRuntime>,
) -> HostCapabilities {
    HostCapabilities::new_with_planner(
        Arc::new(RuntimeSkillProvider::new(catalog)),
        Arc::new(RuntimeMcpProvider::new(Arc::clone(&snapshot))),
        Arc::new(RuntimeToolProvider::new(
            workspace_tools,
            snapshot,
            Arc::clone(&planner),
        )),
        Arc::new(RuntimePlannerProvider::new(planner)),
    )
}

fn server_tools(server: &str, tools: &[String]) -> Vec<ToolInfo> {
    tools
        .iter()
        .map(|tool| ToolInfo {
            name: novidia_mcp::hash::public_tool_name(server, tool),
            description: String::new(),
            source: format!("mcp:{server}"),
        })
        .collect()
}

fn transport_of(transport: &str) -> McpTransport {
    match transport {
        "stdio" => McpTransport::Stdio,
        "http" => McpTransport::Http,
        "sse" => McpTransport::Sse,
        _ => McpTransport::Stdio,
    }
}

fn mcp_status_of(status: &str) -> McpStatus {
    match status {
        "connected" => McpStatus::Connected,
        "disconnected" => McpStatus::Disconnected,
        "error" => McpStatus::Error,
        _ => McpStatus::Unknown,
    }
}

/// Provider do estado do planner para a rota `/planner/state` do host.
pub struct RuntimePlannerProvider {
    planner: Arc<PlannerRuntime>,
}

impl RuntimePlannerProvider {
    pub fn new(planner: Arc<PlannerRuntime>) -> Self {
        Self { planner }
    }
}

impl PlannerProvider for RuntimePlannerProvider {
    fn state(&self) -> PlannerStateResponse {
        let state = self.planner.state();
        PlannerStateResponse {
            todos: state
                .todos
                .items()
                .iter()
                .map(|todo| PlannerTodo {
                    id: todo.id.to_string(),
                    title: todo.title.clone(),
                    description: todo.description.clone(),
                    status: planner_status_of(&todo.status),
                    priority: priority_of(&todo.priority),
                    dependencies: todo.dependencies.iter().map(|id| id.to_string()).collect(),
                    tags: todo.tags.clone(),
                    created_at: todo.created_at.to_rfc3339(),
                    updated_at: todo.updated_at.to_rfc3339(),
                })
                .collect(),
            plan: state.plan.as_ref().map(|plan| PlannerPlan {
                id: plan.id.to_string(),
                title: plan.title.clone(),
                steps: plan
                    .steps
                    .iter()
                    .map(|step| PlannerPlanStep {
                        id: step.id.to_string(),
                        title: step.title.clone(),
                        status: planner_status_of(&step.status),
                        notes: step.notes.clone(),
                    })
                    .collect(),
                notes: plan.notes.clone(),
                revisions: plan
                    .revisions
                    .iter()
                    .map(|revision| revision.note.clone())
                    .collect(),
                created_at: plan.created_at.to_rfc3339(),
                updated_at: plan.updated_at.to_rfc3339(),
            }),
            goals: state
                .goals
                .iter()
                .map(|goal| PlannerGoal {
                    id: goal.id.to_string(),
                    objective: goal.objective.clone(),
                    criteria: goal
                        .criteria
                        .iter()
                        .map(|criterion| criterion.description.clone())
                        .collect(),
                    metrics: goal
                        .metrics
                        .iter()
                        .map(|metric| PlannerGoalMetric {
                            name: metric.name.clone(),
                            target: metric.target,
                            current: metric.current,
                            unit: metric.unit.clone(),
                        })
                        .collect(),
                    status: goal_status_of(&goal.status).to_owned(),
                    progress: goal.progress,
                    deadline: goal.deadline.map(|deadline| deadline.to_rfc3339()),
                    parent_id: goal.parent_id.map(|id| id.to_string()),
                    created_at: goal.created_at.to_rfc3339(),
                    updated_at: goal.updated_at.to_rfc3339(),
                })
                .collect(),
            current_goal_id: state.current_goal_id.map(|id| id.to_string()),
        }
    }
}

fn planner_status_of(status: &TodoStatus) -> PlannerStatus {
    match status {
        TodoStatus::Pending => PlannerStatus::Pending,
        TodoStatus::InProgress => PlannerStatus::InProgress,
        TodoStatus::Blocked => PlannerStatus::Blocked,
        TodoStatus::Done => PlannerStatus::Done,
        TodoStatus::Cancelled => PlannerStatus::Cancelled,
    }
}

fn priority_of(priority: &Priority) -> PlannerPriority {
    match priority {
        Priority::Low => PlannerPriority::Low,
        Priority::Normal => PlannerPriority::Normal,
        Priority::High => PlannerPriority::High,
        Priority::Critical => PlannerPriority::Critical,
    }
}

fn goal_status_of(status: &GoalStatus) -> &'static str {
    match status {
        GoalStatus::Active => "active",
        GoalStatus::Paused => "paused",
        GoalStatus::Blocked => "blocked",
        GoalStatus::Complete => "complete",
    }
}
