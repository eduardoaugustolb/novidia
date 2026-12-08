//! Adaptador do runtime para a tool de workflow.
//!
//! O crate `novidia-workflow-tools` define a tool `workflow` que executa um
//! documento de fases (agentes e tools). Este módulo conecta o executor de
//! workflow ao registro de subagentes real do harness, traduzindo cada etapa
//! de agente para uma delegação ao [`novidia_subagent::SubagentManager`].

use std::sync::Arc;

use async_trait::async_trait;
use novidia_agent::ToolRegistry;
use novidia_subagent::SubagentManager;
use novidia_team::workflow::WorkflowExecutor as TeamStepExecutor;
use novidia_team::{
    CancelToken, ContextItem, SubagentOutput, SubagentRequest, SubagentRunner, TeamError,
};
use novidia_workflow_tools::{
    SubagentWorkflowExecutor, TeamWorkflowExecutor, WorkflowTool, WorkflowToolConfig,
};

/// Adaptador que executa as etapas de workflow com o manager de subagentes.
pub struct ManagerSubagentRunner {
    manager: SubagentManager,
    parent_id: String,
}

impl ManagerSubagentRunner {
    pub fn new(manager: SubagentManager, parent_id: impl Into<String>) -> Self {
        Self {
            manager,
            parent_id: parent_id.into(),
        }
    }
}

#[async_trait]
impl SubagentRunner for ManagerSubagentRunner {
    async fn run(&self, request: SubagentRequest) -> Result<SubagentOutput, TeamError> {
        let options = novidia_subagent::SubagentOptions {
            label: Some(request.name.clone()),
            model: request.model.clone(),
            provider: None,
            parent_depth: request.max_depth.map(|depth| depth as usize),
            task: Some(request.task.clone()),
        };
        let result = self
            .manager
            .run_task(&self.parent_id, &request.task, options)
            .await
            .map_err(|error| TeamError::Execution(error.to_string()))?;
        if let Some(error) = result.error {
            return Err(TeamError::Execution(error));
        }
        Ok(SubagentOutput {
            text: result.output,
            structured: None,
            tool_calls: Vec::new(),
        })
    }
}

/// Registra a tool `workflow` na sessão, ligada ao manager de subagentes.
pub fn register_workflow_tool(
    tools: &ToolRegistry,
    manager: SubagentManager,
    parent_id: &str,
) -> Result<usize, String> {
    let runner = Arc::new(ManagerSubagentRunner::new(manager, parent_id));
    let steps: Arc<dyn TeamStepExecutor> =
        Arc::new(SubagentWorkflowExecutor::with_tools(runner, tools.clone()));
    let executor = Arc::new(TeamWorkflowExecutor::new(steps));
    let tool = WorkflowTool::with_config(executor, WorkflowToolConfig::default());
    tool.register_tools(tools)
        .map_err(|error| error.to_string())
}

/// Contexto isolado usado pelas etapas de workflow.
pub fn empty_context() -> Vec<ContextItem> {
    Vec::new()
}

/// Token de cancelamento cooperative de uma etapa.
pub fn cancel_token() -> CancelToken {
    CancelToken::new()
}
