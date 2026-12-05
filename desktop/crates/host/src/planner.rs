use serde::{Deserialize, Serialize};

/// Status de um todo ou de um passo de plano.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PlannerStatus {
    /// Ainda não iniciado.
    Pending,
    /// Em execução.
    InProgress,
    /// Impedido por uma dependência externa.
    Blocked,
    /// Concluído.
    Done,
    /// Cancelado.
    Cancelled,
}

/// Prioridade de um todo.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum PlannerPriority {
    /// Prioridade baixa.
    Low,
    /// Prioridade normal.
    Normal,
    /// Prioridade alta.
    High,
    /// Prioridade crítica.
    Critical,
}

/// Um todo do planner.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlannerTodo {
    /// Identificador do todo.
    pub id: String,
    /// Título curto do todo.
    pub title: String,
    /// Descrição opcional do todo.
    pub description: Option<String>,
    /// Status atual do todo.
    pub status: PlannerStatus,
    /// Prioridade do todo.
    pub priority: PlannerPriority,
    /// Identificadores dos todos dos quais este depende.
    pub dependencies: Vec<String>,
    /// Etiquetas do todo.
    pub tags: Vec<String>,
    /// Momento de criação do todo.
    pub created_at: String,
    /// Momento da última atualização do todo.
    pub updated_at: String,
}

/// Um passo do plano.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlannerPlanStep {
    /// Identificador do passo.
    pub id: String,
    /// Título do passo.
    pub title: String,
    /// Status atual do passo.
    pub status: PlannerStatus,
    /// Observações anexadas ao passo.
    pub notes: Vec<String>,
}

/// O plano vigente do planner.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlannerPlan {
    /// Identificador do plano.
    pub id: String,
    /// Título do plano.
    pub title: String,
    /// Passos do plano.
    pub steps: Vec<PlannerPlanStep>,
    /// Observações do plano.
    pub notes: Vec<String>,
    /// Revisions registradas do plano.
    pub revisions: Vec<String>,
    /// Momento de criação do plano.
    pub created_at: String,
    /// Momento da última atualização do plano.
    pub updated_at: String,
}

/// Uma métrica de um objetivo.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlannerGoalMetric {
    /// Nome da métrica.
    pub name: String,
    /// Valor alvo da métrica.
    pub target: f64,
    /// Valor atual da métrica.
    pub current: f64,
    /// Unidade da métrica, quando conhecida.
    pub unit: Option<String>,
}

/// Um objetivo do planner.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlannerGoal {
    /// Identificador do objetivo.
    pub id: String,
    /// Objetivo como texto.
    pub objective: String,
    /// Critérios de aceite do objetivo.
    pub criteria: Vec<String>,
    /// Métricas acompanhadas no objetivo.
    pub metrics: Vec<PlannerGoalMetric>,
    /// Status atual do objetivo.
    pub status: String,
    /// Progresso do objetivo, de `0` a `1`.
    pub progress: f64,
    /// Prazo do objetivo, quando definido.
    pub deadline: Option<String>,
    /// Objetivo pai, quando o objetivo é subsidiary.
    pub parent_id: Option<String>,
    /// Momento de criação do objetivo.
    pub created_at: String,
    /// Momento da última atualização do objetivo.
    pub updated_at: String,
}

/// Resposta de `GET /planner/state`.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlannerStateResponse {
    /// Todos conhecidos pelo planner.
    pub todos: Vec<PlannerTodo>,
    /// Plano vigente, quando existe.
    pub plan: Option<PlannerPlan>,
    /// Objetivos conhecidos pelo planner.
    pub goals: Vec<PlannerGoal>,
    /// Identificador do objetivo atual, quando existe.
    pub current_goal_id: Option<String>,
}

/// Fornece o estado do planner conhecido pelo harness.
pub trait PlannerProvider: Send + Sync + 'static {
    /// Estado atual do planner.
    fn state(&self) -> PlannerStateResponse;
}

/// Provider de planner vazio, usado como implementação default.
#[derive(Clone, Copy, Debug, Default)]
pub struct InMemoryPlannerProvider;

impl PlannerProvider for InMemoryPlannerProvider {
    fn state(&self) -> PlannerStateResponse {
        PlannerStateResponse::default()
    }
}
