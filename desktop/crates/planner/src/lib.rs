//! Planning domain of the Novidia harness: todo lists, ordered plans and
//! long-term goals, plus the tool surface the agent uses to manipulate them.
//!
//! The crate owns three independent documents:
//!
//! * [`TodoList`] — a task checklist with states, priorities and dependencies.
//! * [`Plan`] — an ordered set of steps with dependencies, notes and revisions.
//! * [`Goal`] — a long-term objective with completion criteria and metrics.
//!
//! [`Planner`] keeps the live state and exposes the serializable
//! [`ToolCommand`] surface (`create_todo`, `update_todo`, `list_todos`,
//! `set_plan`, `set_goal`, `progress`) consumed by the agent crate.

pub mod error;
pub mod goal;
pub mod plan;
pub mod state;
pub mod todo;
pub mod tools;

pub use error::PlannerError;
pub use goal::{CompletionCriterion, Goal, GoalMetric, GoalStatus};
pub use plan::{Plan, PlanRevision, PlanStep};
pub use state::{Planner, PlannerState};
pub use todo::{Priority, TodoItem, TodoList, TodoProgress, TodoStatus};
pub use tools::{
    CreateTodoArgs, GoalMetricInput, ListTodosArgs, PlanStepInput, ProgressArgs, ProgressTarget,
    SetGoalArgs, SetPlanArgs, ToolCommand, ToolSchema, UpdateTodoArgs,
};

use std::path::Path;

/// Default file name of the persisted planner state inside a workspace.
pub const PLANNER_STATE_FILE: &str = "planner.yaml";

/// Loads the planner state of a workspace, creating an empty planner when the
/// file does not exist yet.
///
/// The workspace directory is created when missing. Failures are reported with
/// context so the caller can show them to the user.
pub async fn load_workspace(root: &Path) -> anyhow::Result<Planner> {
    tokio::fs::create_dir_all(root).await?;
    let path = root.join(PLANNER_STATE_FILE);
    if !path.exists() {
        tracing::info!(path = %path.display(), "nenhum estado de planejamento encontrado; iniciando vazio");
        return Ok(Planner::new());
    }
    let planner = Planner::load_yaml(&path)?;
    tracing::info!(path = %path.display(), "estado de planejamento carregado");
    Ok(planner)
}
