//! Planner do harness: estado compartilhado e tools do agente.
//!
//! O planner guarda os objetivos, o plano e a lista de tarefas do agente.
//! O agente manipula esse estado pelas tools `create_todo`, `update_todo`,
//! `list_todos`, `set_plan`, `set_goal` e `progress`; a UI nativa lê o
//! mesmo estado pela rota `/planner/state` do host.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use ivvo_agent::{Tool, ToolContext, ToolError, ToolOutput, ToolRegistry};
use ivvo_planner::tools::tool_schemas;
use ivvo_planner::{Planner, PlannerState, ToolCommand};
use serde_json::Value;

/// Estado do planner compartilhado entre o agente e a UI.
#[derive(Clone)]
pub struct PlannerRuntime {
    planner: Arc<Mutex<Planner>>,
    path: Option<PathBuf>,
}

impl PlannerRuntime {
    /// Carrega o planner do workspace, criando um estado vazio quando não há
    /// arquivo salvo.
    pub fn load(workspace: &Path) -> Self {
        let path = workspace.join(ivvo_planner::PLANNER_STATE_FILE);
        let planner = Planner::load_yaml(&path).unwrap_or_else(|_| Planner::new());
        Self {
            planner: Arc::new(Mutex::new(planner)),
            path: Some(path),
        }
    }

    /// Cria um planner sem persistência.
    pub fn ephemeral() -> Self {
        Self {
            planner: Arc::new(Mutex::new(Planner::new())),
            path: None,
        }
    }

    /// Snapshot serializável do estado atual.
    pub fn state(&self) -> PlannerState {
        self.planner
            .lock()
            .map(|planner| planner.state())
            .unwrap_or_else(|poisoned| poisoned.into_inner().state())
    }

    /// Origem do estado: `workspace` quando persistido, `memória` quando
    /// efêmero.
    pub fn source(&self) -> &'static str {
        if self.path.is_some() {
            "workspace"
        } else {
            "memória"
        }
    }

    /// Registra as tools do planner no registro da sessão.
    pub fn register_tools(&self, registry: &ToolRegistry) -> Result<usize, String> {
        let mut registered = 0;
        for schema in tool_schemas() {
            let tool = PlannerTool {
                runtime: self.clone(),
                name: schema.name.clone(),
                description: schema.description,
                schema: schema.parameters_schema,
            };
            registry
                .register(Arc::new(tool))
                .map_err(|error| error.to_string())?;
            registered += 1;
        }
        Ok(registered)
    }

    fn execute(&self, command: &ToolCommand) -> Result<Value, ivvo_planner::PlannerError> {
        let result = {
            let mut planner = self.planner.lock().map_err(|_| {
                ivvo_planner::PlannerError::InvalidArguments {
                    tool: command.tool_name().to_owned(),
                    reason: "o estado do planner está ocupado".to_owned(),
                }
            })?;
            planner.execute(command)?
        };
        if let Some(path) = &self.path {
            let planner = self.planner.lock().map_err(|_| {
                ivvo_planner::PlannerError::InvalidArguments {
                    tool: command.tool_name().to_owned(),
                    reason: "o estado do planner está ocupado".to_owned(),
                }
            })?;
            planner.save_yaml(path)?;
        }
        Ok(result)
    }
}

/// Uma tool do planner exposta ao agente.
struct PlannerTool {
    runtime: PlannerRuntime,
    name: String,
    description: String,
    schema: Value,
}

#[async_trait::async_trait]
impl Tool for PlannerTool {
    fn name(&self) -> &str {
        &self.name
    }

    fn description(&self) -> &str {
        &self.description
    }

    fn parameters_schema(&self) -> Value {
        self.schema.clone()
    }

    async fn execute(
        &self,
        arguments: Value,
        _context: ToolContext,
    ) -> Result<ToolOutput, ToolError> {
        let command = ToolCommand::from_tool_call(&self.name, arguments)
            .map_err(|error| ToolError::new(error.to_string()))?;
        let result = self
            .runtime
            .execute(&command)
            .map_err(|error| ToolError::new(error.to_string()))?;
        Ok(ToolOutput::text(result.to_string()))
    }
}

/// Estado inicial do turno. O planner pode mudar durante a execução.
pub(crate) fn goal_context(goal: &ivvo_planner::Goal) -> String {
    let mut context = goal.objective.clone();
    if !goal.criteria.is_empty() || !goal.metrics.is_empty() {
        context.push_str("\nDados atuais do planner (confirme com evidências):");
        for criterion in &goal.criteria {
            let status = if criterion.met {
                "atendido"
            } else {
                "pendente"
            };
            context.push_str(&format!(
                "\n- [{status}] {} (ID: {})",
                criterion.description, criterion.id
            ));
        }
        for metric in &goal.metrics {
            context.push_str(&format!(
                "\n- {}: atual {}, alvo {} {}",
                metric.name,
                metric.current,
                metric.target,
                metric.unit.as_deref().unwrap_or("")
            ));
        }
    }
    context
}

#[test]
fn goal_context_includes_completion_conditions() {
    let mut goal = ivvo_planner::Goal::new("Validar").expect("goal");
    assert_eq!(goal_context(&goal), "Validar");
    goal.add_criterion("Testar importação").expect("criterion");
    goal.metrics
        .push(ivvo_planner::GoalMetric::new("Casos", 8.0));
    let context = goal_context(&goal);
    assert!(context.contains("[pendente] Testar importação"));
    assert!(context.contains("Casos: atual 0, alvo 8"));
}
