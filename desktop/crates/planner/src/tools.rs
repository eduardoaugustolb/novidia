//! Tool surface: the serializable commands the agent calls to manipulate the
//! planning state, and the JSON Schemas that describe them.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::error::PlannerError;
use crate::goal::{Goal, GoalStatus};
use crate::plan::{Plan, PlanStep};
use crate::state::Planner;
use crate::todo::{Priority, TodoItem, TodoPatch, TodoStatus};

/// Model-facing name of the `create_todo` tool.
pub const CREATE_TODO: &str = "create_todo";
/// Model-facing name of the `update_todo` tool.
pub const UPDATE_TODO: &str = "update_todo";
/// Model-facing name of the `list_todos` tool.
pub const LIST_TODOS: &str = "list_todos";
/// Model-facing name of the `set_plan` tool.
pub const SET_PLAN: &str = "set_plan";
/// Model-facing name of the `set_goal` tool.
pub const SET_GOAL: &str = "set_goal";
/// Model-facing name of the `progress` tool.
pub const PROGRESS: &str = "progress";

/// Description of a tool, as exposed to the model.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolSchema {
    /// Unique name exposed to the model.
    pub name: String,
    /// Description shown to the model.
    pub description: String,
    /// JSON Schema of the arguments object.
    pub parameters_schema: Value,
}

/// Arguments of `create_todo`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CreateTodoArgs {
    /// Short imperative line describing the task.
    pub title: String,
    /// Optional longer description.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Relative importance of the task.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub priority: Option<Priority>,
    /// Identities of the tasks that must be finished first.
    #[serde(default)]
    pub dependencies: Vec<Uuid>,
    /// Free-form labels.
    #[serde(default)]
    pub tags: Vec<String>,
}

/// Arguments of `update_todo`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UpdateTodoArgs {
    /// Identity of the task to update.
    pub id: Uuid,
    /// New lifecycle state.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<TodoStatus>,
    /// New title.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// New description.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// New priority.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub priority: Option<Priority>,
    /// Replacement tag list.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tags: Option<Vec<String>>,
    /// Recorded outcome of the task.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<String>,
}

/// Arguments of `list_todos`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ListTodosArgs {
    /// When present, only items in this state are returned.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<TodoStatus>,
}

/// One step of the `set_plan` arguments.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlanStepInput {
    /// Key used by the other steps to reference this one; defaults to the title.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    /// Short imperative line describing the step.
    pub title: String,
    /// Optional longer description.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Keys of the steps this one depends on.
    #[serde(default)]
    pub depends_on: Vec<String>,
}

/// Arguments of `set_plan`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SetPlanArgs {
    /// Title of the plan.
    pub title: String,
    /// Ordered steps of the plan.
    #[serde(default)]
    pub steps: Vec<PlanStepInput>,
}

/// One metric of the `set_goal` arguments.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GoalMetricInput {
    /// Name of the metric.
    pub name: String,
    /// Value that means the metric was reached.
    pub target: f64,
    /// Current value of the metric.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current: Option<f64>,
    /// Optional unit shown to the user.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
}

/// Arguments of `set_goal`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SetGoalArgs {
    /// Identity of the goal to update; a new goal is created when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<Uuid>,
    /// Objective the agent pursues.
    pub objective: String,
    /// Conditions that define completion; replacing the list of the goal.
    #[serde(default)]
    pub criteria: Vec<String>,
    /// Verification evidence keyed by the ID of each satisfied criterion.
    #[serde(default)]
    pub criterion_evidence: std::collections::BTreeMap<Uuid, String>,
    /// Measurable indicators; replacing the list of the goal.
    #[serde(default)]
    pub metrics: Vec<GoalMetricInput>,
    /// Optional deadline.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deadline: Option<DateTime<Utc>>,
    /// New lifecycle state of the goal.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<GoalStatus>,
    /// Reason of the blocked state.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blocked_reason: Option<String>,
    /// Parent goal, when this goal is a sub-goal.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_id: Option<Uuid>,
    /// Explicit progress, in the `0..=100` range.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub progress: Option<f64>,
}

/// Document whose progress is requested.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProgressTarget {
    /// The todo list.
    Todos,
    /// The current plan.
    Plan,
    /// A goal, the current one when no identity is given.
    Goal,
}

/// Arguments of `progress`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProgressArgs {
    /// Document to report.
    pub target: ProgressTarget,
    /// Identity of the goal, when the target is a goal.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<Uuid>,
}

/// A command the agent can send to the planner.
///
/// The wire form is `{"tool": "<name>", "args": { ... }}`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "tool", content = "args", rename_all = "snake_case")]
pub enum ToolCommand {
    /// Creates a task.
    CreateTodo(CreateTodoArgs),
    /// Updates a task.
    UpdateTodo(UpdateTodoArgs),
    /// Lists the tasks.
    ListTodos(ListTodosArgs),
    /// Replaces the current plan.
    SetPlan(SetPlanArgs),
    /// Creates or updates the current goal.
    SetGoal(SetGoalArgs),
    /// Reports the progress of a document.
    Progress(ProgressArgs),
}

impl ToolCommand {
    /// Model-facing name of the command.
    pub fn tool_name(&self) -> &'static str {
        match self {
            Self::CreateTodo(_) => CREATE_TODO,
            Self::UpdateTodo(_) => UPDATE_TODO,
            Self::ListTodos(_) => LIST_TODOS,
            Self::SetPlan(_) => SET_PLAN,
            Self::SetGoal(_) => SET_GOAL,
            Self::Progress(_) => PROGRESS,
        }
    }

    /// Builds a command from the tool name and the raw arguments.
    pub fn from_tool_call(name: &str, args: Value) -> Result<Self, PlannerError> {
        match name {
            CREATE_TODO | UPDATE_TODO | LIST_TODOS | SET_PLAN | SET_GOAL | PROGRESS => {}
            other => return Err(PlannerError::UnknownTool(other.to_owned())),
        }
        let wrapper = json!({ "tool": name, "args": args });
        serde_json::from_value(wrapper).map_err(|error: serde_json::Error| {
            PlannerError::InvalidArguments {
                tool: name.to_owned(),
                reason: error.to_string(),
            }
        })
    }
}

/// Schemas of every tool exposed by the planner.
pub fn tool_schemas() -> Vec<ToolSchema> {
    vec![
        ToolSchema {
            name: CREATE_TODO.to_owned(),
            description: "Cria uma tarefa na lista de pendências do agente.".to_owned(),
            parameters_schema: json!({
                "type": "object",
                "additionalProperties": false,
                "required": ["title"],
                "properties": {
                    "title": { "type": "string", "minLength": 1 },
                    "description": { "type": "string" },
                    "priority": { "type": "string", "enum": ["low", "normal", "high", "critical"] },
                    "dependencies": { "type": "array", "items": { "type": "string" } },
                    "tags": { "type": "array", "items": { "type": "string" } }
                }
            }),
        },
        ToolSchema {
            name: UPDATE_TODO.to_owned(),
            description: "Atualiza o estado ou o conteúdo de uma tarefa existente.".to_owned(),
            parameters_schema: json!({
                "type": "object",
                "additionalProperties": false,
                "required": ["id"],
                "properties": {
                    "id": { "type": "string", "minLength": 1 },
                    "status": {
                        "type": "string",
                        "enum": ["pending", "in_progress", "blocked", "done", "cancelled"]
                    },
                    "title": { "type": "string", "minLength": 1 },
                    "description": { "type": "string" },
                    "priority": { "type": "string", "enum": ["low", "normal", "high", "critical"] },
                    "tags": { "type": "array", "items": { "type": "string" } },
                    "result": { "type": "string" }
                }
            }),
        },
        ToolSchema {
            name: LIST_TODOS.to_owned(),
            description: "Lista as tarefas pendentes com seus estados e dependências.".to_owned(),
            parameters_schema: json!({
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "status": {
                        "type": "string",
                        "enum": ["pending", "in_progress", "blocked", "done", "cancelled"]
                    }
                }
            }),
        },
        ToolSchema {
            name: SET_PLAN.to_owned(),
            description: "Substitui o plano atual por uma sequência ordenada de passos.".to_owned(),
            parameters_schema: json!({
                "type": "object",
                "additionalProperties": false,
                "required": ["title"],
                "properties": {
                    "title": { "type": "string", "minLength": 1 },
                    "steps": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "additionalProperties": false,
                            "required": ["title"],
                            "properties": {
                                "key": { "type": "string" },
                                "title": { "type": "string", "minLength": 1 },
                                "description": { "type": "string" },
                                "depends_on": { "type": "array", "items": { "type": "string" } }
                            }
                        }
                    }
                }
            }),
        },
        ToolSchema {
            name: SET_GOAL.to_owned(),
            description: "Cria ou atualiza a meta de longo prazo do agente.".to_owned(),
            parameters_schema: json!({
                "type": "object",
                "additionalProperties": false,
                "required": ["objective"],
                "properties": {
                    "id": { "type": "string" },
                    "objective": { "type": "string", "minLength": 1 },
                    "criterion_evidence": { "type": "object", "additionalProperties": { "type": "string" }, "description": "Map of criterion IDs to verification evidence" },
                    "criteria": { "type": "array", "items": { "type": "string" } },
                    "metrics": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "additionalProperties": false,
                            "required": ["name", "target"],
                            "properties": {
                                "name": { "type": "string", "minLength": 1 },
                                "target": { "type": "number" },
                                "current": { "type": "number" },
                                "unit": { "type": "string" }
                            }
                        }
                    },
                    "deadline": { "type": "string" },
                    "status": { "type": "string", "enum": ["active", "paused", "blocked", "complete"] },
                    "blocked_reason": { "type": "string" },
                    "parent_id": { "type": "string" },
                    "progress": { "type": "number", "minimum": 0, "maximum": 100 }
                }
            }),
        },
        ToolSchema {
            name: PROGRESS.to_owned(),
            description: "Reporta o progresso das tarefas, do plano ou da meta atual.".to_owned(),
            parameters_schema: json!({
                "type": "object",
                "additionalProperties": false,
                "required": ["target"],
                "properties": {
                    "target": { "type": "string", "enum": ["todos", "plan", "goal"] },
                    "id": { "type": "string" }
                }
            }),
        },
    ]
}

impl Planner {
    /// Executes a planner command and returns the JSON result.
    pub fn execute(&mut self, command: &ToolCommand) -> Result<Value, PlannerError> {
        match command {
            ToolCommand::CreateTodo(args) => {
                let item = self.todos_mut().create(
                    args.title.clone(),
                    args.description.clone(),
                    args.priority.unwrap_or_default(),
                    args.dependencies.clone(),
                    args.tags.clone(),
                )?;
                Ok(json!({
                    "todo": item,
                    "counts": counts(self.todos()),
                    "progress": self.todos().percentage(),
                }))
            }
            ToolCommand::UpdateTodo(args) => {
                let patch = TodoPatch {
                    title: args.title.clone(),
                    description: args.description.clone(),
                    status: args.status,
                    priority: args.priority,
                    tags: args.tags.clone(),
                    result: args.result.clone(),
                };
                let item = self.todos_mut().update(args.id, patch)?;
                Ok(json!({
                    "todo": item,
                    "counts": counts(self.todos()),
                    "progress": self.todos().percentage(),
                }))
            }
            ToolCommand::ListTodos(args) => {
                let items: Vec<&TodoItem> = match args.status {
                    Some(status) => self
                        .todos()
                        .items()
                        .iter()
                        .filter(|item| item.status == status)
                        .collect(),
                    None => self.todos().items().iter().collect(),
                };
                Ok(json!({
                    "todos": items,
                    "counts": counts(self.todos()),
                    "progress": self.todos().percentage(),
                }))
            }
            ToolCommand::SetPlan(args) => {
                let plan = build_plan(args)?;
                self.set_plan(plan.clone());
                Ok(json!({
                    "plan": plan,
                    "progress": plan.percentage(),
                }))
            }
            ToolCommand::SetGoal(args) => {
                let goal = self.apply_goal(args)?;
                Ok(json!({ "goal": goal }))
            }
            ToolCommand::Progress(args) => match args.target {
                ProgressTarget::Todos => Ok(json!({
                    "target": "todos",
                    "counts": counts(self.todos()),
                    "progress": self.todos().percentage(),
                })),
                ProgressTarget::Plan => {
                    let plan = self.plan().ok_or_else(|| PlannerError::InvalidArguments {
                        tool: PROGRESS.to_owned(),
                        reason: "não há plano definido".to_owned(),
                    })?;
                    Ok(json!({
                        "target": "plan",
                        "plan_id": plan.id,
                        "progress": plan.percentage(),
                        "steps": plan.steps.len(),
                    }))
                }
                ProgressTarget::Goal => {
                    let goal = match args.id {
                        Some(id) => self.goal(id)?,
                        None => {
                            self.current_goal()
                                .ok_or_else(|| PlannerError::InvalidArguments {
                                    tool: PROGRESS.to_owned(),
                                    reason: "não há meta definida".to_owned(),
                                })?
                        }
                    };
                    Ok(json!({
                        "target": "goal",
                        "goal": goal,
                        "progress": goal.progress,
                    }))
                }
            },
        }
    }

    /// Executes a tool call by name and returns the JSON result.
    ///
    /// The call is asynchronous so it can be awaited directly from the agent
    /// tool dispatcher.
    pub async fn execute_tool(&mut self, name: &str, args: Value) -> Result<Value, PlannerError> {
        let command = ToolCommand::from_tool_call(name, args)?;
        self.execute(&command)
    }

    fn apply_goal(&mut self, args: &SetGoalArgs) -> Result<Goal, PlannerError> {
        match args.id {
            Some(id) => {
                if let Some(parent_id) = args.parent_id {
                    crate::goal::validate_goal_hierarchy(self.goals(), id, Some(parent_id))?;
                }
                let mut goal = self.goal(id)?.clone();
                if !args.objective.trim().is_empty() {
                    goal.objective = args.objective.clone();
                }
                if !args.criteria.is_empty() {
                    goal.criteria.clear();
                    for criterion in &args.criteria {
                        if criterion.trim().is_empty() {
                            return Err(PlannerError::EmptyObjective);
                        }
                        goal.criteria
                            .push(crate::goal::CompletionCriterion::new(criterion.clone()));
                    }
                }
                if !args.metrics.is_empty() {
                    goal.metrics.clear();
                    for metric in &args.metrics {
                        if metric.name.trim().is_empty() {
                            return Err(PlannerError::EmptyObjective);
                        }
                        goal.metrics.push(crate::goal::GoalMetric {
                            name: metric.name.clone(),
                            target: metric.target,
                            current: metric.current.unwrap_or(0.0),
                            unit: metric.unit.clone(),
                        });
                    }
                }
                if args.deadline.is_some() {
                    goal.deadline = args.deadline;
                }
                if let Some(parent_id) = args.parent_id {
                    goal.parent_id = Some(parent_id);
                }
                if let Some(progress) = args.progress {
                    goal.set_progress(progress)?;
                }
                for (id, evidence) in &args.criterion_evidence {
                    if evidence.trim().is_empty() {
                        return Err(PlannerError::InvalidArguments {
                            tool: "set_goal".to_owned(),
                            reason: "registre a evidência de verificação do critério".to_owned(),
                        });
                    }
                    goal.meet_criterion(*id)?;
                    if let Some(criterion) = goal.criteria.iter_mut().find(|criterion| criterion.id == *id) {
                        criterion.evidence = Some(evidence.clone());
                    }
                }
                if let Some(status) = args.status {
                    goal.set_status(status, args.blocked_reason.clone())?;
                }
                goal.revision += 1;
                goal.updated_at = Utc::now();
                *self.goal_mut(id)? = goal.clone();
                Ok(goal)
            }
            None => {
                let mut goal = Goal::new(args.objective.clone())?;
                goal.deadline = args.deadline;
                for criterion in &args.criteria {
                    goal.add_criterion(criterion.clone())?;
                }
                for metric in &args.metrics {
                    goal.add_metric(
                        metric.name.clone(),
                        metric.target,
                        metric.current.unwrap_or(0.0),
                        metric.unit.clone(),
                    )?;
                }
                if let Some(parent_id) = args.parent_id {
                    crate::goal::validate_goal_hierarchy(self.goals(), goal.id, Some(parent_id))?;
                    goal.parent_id = Some(parent_id);
                }
                if let Some(progress) = args.progress {
                    goal.set_progress(progress)?;
                }
                if let Some(status) = args.status {
                    goal.set_status(status, args.blocked_reason.clone())?;
                }
                self.set_goal(goal.clone())?;
                if let Some(parent_id) = goal.parent_id {
                    if let Ok(parent) = self.goal_mut(parent_id) {
                        parent.subgoal_ids.push(goal.id);
                        parent.updated_at = Utc::now();
                    }
                }
                Ok(goal)
            }
        }
    }
}

/// Builds a plan from the arguments of `set_plan`.
fn build_plan(args: &SetPlanArgs) -> Result<Plan, PlannerError> {
    if args.title.trim().is_empty() {
        return Err(PlannerError::EmptyTitle);
    }
    let mut plan = Plan::new(args.title.clone());
    let mut keys: Vec<(String, Uuid)> = Vec::new();

    for input in &args.steps {
        let key = input
            .key
            .clone()
            .filter(|key| !key.trim().is_empty())
            .unwrap_or_else(|| input.title.clone());
        let dependencies = Vec::new();
        let step: PlanStep =
            plan.add_step(input.title.clone(), input.description.clone(), dependencies)?;
        if keys.iter().any(|(known, _)| known == &key) {
            return Err(PlannerError::InvalidArguments {
                tool: SET_PLAN.to_owned(),
                reason: format!("chave de passo duplicada: {key}"),
            });
        }
        keys.push((key, step.id));
    }

    for (index, input) in args.steps.iter().enumerate() {
        let step_id = keys[index].1;
        for dependency_key in &input.depends_on {
            let dependency = keys
                .iter()
                .find(|(known, _)| known == dependency_key)
                .map(|(_, id)| *id)
                .ok_or_else(|| PlannerError::MissingStepDependency(dependency_key.clone()))?;
            if dependency == step_id {
                return Err(PlannerError::CyclicDependency(step_id));
            }
            plan.add_step_dependency(step_id, dependency)?;
        }
    }

    Ok(plan)
}

/// Counts per state of a todo list.
fn counts(todos: &crate::todo::TodoList) -> Value {
    let progress = todos.progress();
    json!({
        "pending": progress.pending,
        "in_progress": progress.in_progress,
        "blocked": progress.blocked,
        "done": progress.done,
        "cancelled": progress.cancelled,
        "total": progress.total,
    })
}
