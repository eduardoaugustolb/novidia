//! Typed failures of the planning domain.

use uuid::Uuid;

use crate::todo::TodoStatus;

/// Failure raised by any planning operation.
#[derive(Debug, thiserror::Error)]
pub enum PlannerError {
    /// A todo item does not exist.
    #[error("tarefa não encontrada: {0}")]
    TodoNotFound(Uuid),

    /// A plan step does not exist.
    #[error("passo de plano não encontrado: {0}")]
    PlanStepNotFound(Uuid),

    /// A goal does not exist.
    #[error("meta não encontrada: {0}")]
    GoalNotFound(Uuid),

    /// A dependency refers to an item that is not part of the list.
    #[error("dependência inexistente {dependency} para o item {item}")]
    UnknownDependency { item: Uuid, dependency: Uuid },

    /// A plan step depends on a key that is not part of the plan.
    #[error("dependência de passo inexistente: {0}")]
    MissingStepDependency(String),

    /// The dependency graph would contain a cycle.
    #[error("dependência cíclica envolve o item {0}")]
    CyclicDependency(Uuid),

    /// The title of a todo or plan is empty.
    #[error("título não pode ser vazio")]
    EmptyTitle,

    /// The objective of a goal is empty.
    #[error("objetivo da meta não pode ser vazio")]
    EmptyObjective,

    /// A todo state transition is not allowed.
    #[error("transição de estado inválida: {from} -> {to}")]
    InvalidTransition { from: TodoStatus, to: TodoStatus },

    /// A goal state transition is not allowed.
    #[error("transição de meta inválida: {from} -> {to}")]
    InvalidGoalTransition {
        from: crate::goal::GoalStatus,
        to: crate::goal::GoalStatus,
    },

    /// A percentage outside the `0..=100` range was supplied.
    #[error("progresso inválido: {0} (esperado entre 0 e 100)")]
    InvalidProgress(f64),

    /// The same item was referenced twice in a single operation.
    #[error("item duplicado: {0}")]
    DuplicateItem(Uuid),

    /// The reordering did not cover exactly the current items.
    #[error("a reordenação deve listar exatamente todas as tarefas")]
    IncompleteReorder,

    /// A goal hierarchy change would create a cycle.
    #[error("hierarquia de metas cíclica envolvendo {0}")]
    CyclicGoalHierarchy(Uuid),

    /// The tool name is not known by the planner.
    #[error("ferramenta desconhecida: {0}")]
    UnknownTool(String),

    /// The tool arguments do not match the tool schema.
    #[error("argumentos inválidos para {tool}: {reason}")]
    InvalidArguments { tool: String, reason: String },

    /// A persisted document could not be read or written.
    #[error("falha de I/O: {0}")]
    Io(#[from] std::io::Error),

    /// A JSON document could not be parsed or encoded.
    #[error("falha de JSON: {0}")]
    Json(#[from] serde_json::Error),

    /// A YAML document could not be parsed or encoded.
    #[error("falha de YAML: {0}")]
    Yaml(#[from] serde_yaml::Error),
}
