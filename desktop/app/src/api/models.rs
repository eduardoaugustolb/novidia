#[allow(unused_imports)]
pub use novidia_host::{
    ApprovalDecisionInput, ApprovalMode, ApprovalModeResponse, BtwRequest, BtwResponse,
    FileDiffEntry, MessageBlock, PendingApproval, SessionDiffsResponse, ToolSummary,
    UpdateSessionRequest,
};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

/// Lê uma lista que pode chegar como `null` no contrato do planner.
fn nullable_vec<'de, D, T>(deserializer: D) -> Result<Vec<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    Ok(Option::<Vec<T>>::deserialize(deserializer)?.unwrap_or_default())
}

/// Desserializa `choices` de configurações aceitando mapa `{ "k": "label" }`,
/// lista de pares `[["k", "label"]]` ou `null`.
fn deserialize_choices<'de, D>(deserializer: D) -> Result<Option<Vec<(String, String)>>, D::Error>
where
    D: Deserializer<'de>,
{
    let raw = Option::<Value>::deserialize(deserializer)?;
    let Some(value) = raw else {
        return Ok(None);
    };
    match value {
        Value::Null => Ok(None),
        Value::Object(map) => {
            let pairs = map
                .into_iter()
                .map(|(k, v)| {
                    let label = match v {
                        Value::String(s) => s,
                        other => other.to_string(),
                    };
                    (k, label)
                })
                .collect();
            Ok(Some(pairs))
        }
        Value::Array(items) => {
            let mut pairs = Vec::with_capacity(items.len());
            for item in items {
                match item {
                    Value::Array(pair) if pair.len() >= 2 => {
                        let key = value_to_string(&pair[0]);
                        let label = value_to_string(&pair[1]);
                        pairs.push((key, label));
                    }
                    Value::Object(map) => {
                        let key = map
                            .get("key")
                            .or_else(|| map.get("value"))
                            .or_else(|| map.get("id"))
                            .map(value_to_string)
                            .unwrap_or_default();
                        let label = map
                            .get("label")
                            .or_else(|| map.get("name"))
                            .map(value_to_string)
                            .unwrap_or_else(|| key.clone());
                        if !key.is_empty() {
                            pairs.push((key, label));
                        }
                    }
                    Value::String(s) => {
                        pairs.push((s.clone(), s));
                    }
                    _ => {}
                }
            }
            Ok(Some(pairs))
        }
        _ => Ok(None),
    }
}

/// Desserializa um campo de identificador que pode chegar como string ou inteiro.
fn deserialize_string_or_int<'de, D>(deserializer: D) -> Result<String, D::Error>
where
    D: Deserializer<'de>,
{
    let raw = Option::<Value>::deserialize(deserializer)?;
    Ok(match raw {
        None | Some(Value::Null) => String::new(),
        Some(other) => value_to_string(&other),
    })
}

fn value_to_string(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        Value::Bool(b) => b.to_string(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct State {
    pub queued: i64,
    pub cooldown_ms: i64,
    pub accounts: Vec<Account>,
    pub flights: i64,
    pub configuration: Vec<Vec<String>>,
    pub settings: Vec<Setting>,
    #[serde(default, alias = "browserEngine")]
    pub browser_engine: String,
    pub profiles: Vec<String>,
    pub usage: Vec<Usage>,
    pub mascots: Vec<Mascot>,
    pub system: System,
}

pub type DashboardState = State;

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Account {
    pub id: String,
    pub browser: Option<String>,
    pub transport: Option<String>,
    pub in_flight: i64,
    pub latency_ms: Option<i64>,
    pub available: Option<bool>,
    pub enabled: Option<bool>,
}

impl Account {
    pub fn is_api(&self) -> bool {
        self.transport.as_deref() == Some("nvidia-api")
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Setting {
    pub id: String,
    pub label: String,
    pub value: Value,
    pub text: bool,
    pub min: Option<f64>,
    pub max: Option<f64>,
    #[serde(default, deserialize_with = "deserialize_choices")]
    pub choices: Option<Vec<(String, String)>>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Usage {
    pub day: String,
    pub model: String,
    pub account: Option<String>,
    pub calls: i64,
    pub tokens: i64,
    pub measured: i64,
    pub longest: i64,
}

pub type UsageEntry = Usage;

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Mascot {
    pub id: String,
    pub name: String,
    pub shape: String,
    pub color: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct System {
    pub restart: Restart,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Restart {
    pub status: String,
    pub scope: Option<String>,
    pub generation: i64,
    pub in_flight_old: i64,
    pub held_requests: i64,
    pub last_error: Option<String>,
    pub dashboard_version: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Telemetry {
    pub totals: TelemetryTotals,
    pub models: Vec<TelemetryModel>,
    pub daily: Vec<TelemetryDaily>,
    pub items: Vec<TelemetryItem>,
    pub runs: Vec<TelemetryRun>,
    pub events: Vec<TelemetryEvent>,
}

pub type TelemetrySnapshot = Telemetry;

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct TelemetryTotals {
    pub events: i64,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub total_tokens: i64,
    pub prompt_tokens: i64,
    pub tool_tokens: i64,
    pub skill_tokens: i64,
    pub mcp_tokens: i64,
    pub tool_calls: i64,
    pub mcp_calls: i64,
    pub skill_calls: i64,
    pub duration_ms: i64,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct TelemetryModel {
    pub model: String,
    pub events: i64,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub total_tokens: i64,
    pub tool_tokens: i64,
    pub skill_tokens: i64,
    pub mcp_tokens: i64,
    pub tool_calls: i64,
    pub mcp_calls: i64,
    pub skill_calls: i64,
    pub duration_ms: i64,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct TelemetryDaily {
    pub day: String,
    pub model: String,
    pub input_tokens: i64,
    pub output_tokens: i64,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct TelemetryItem {
    pub kind: String,
    pub name: String,
    pub model: String,
    pub calls: i64,
    pub tokens: i64,
    pub duration_ms: i64,
    pub days: i64,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct TelemetryRun {
    pub at: String,
    pub model: String,
    pub account: String,
    pub kind: String,
    pub name: String,
    pub duration_ms: i64,
    pub tokens: i64,
    pub source: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct TelemetryEvent {
    pub at: String,
    pub model: String,
    pub account: String,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub tool_calls: i64,
    pub skill_calls: i64,
    pub mcp_calls: i64,
    pub duration_ms: i64,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Resources {
    pub host: Host,
    pub summary: Summary,
    pub components: Vec<Component>,
    pub processes: Vec<Process>,
    pub pool: Pool,
    pub peaks: Peaks,
    pub history: Vec<HistorySample>,
}

pub type ResourcesSnapshot = Resources;

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Host {
    pub cpu_pct: f64,
    pub cores: i64,
    pub loadavg: Vec<f64>,
    pub ram: HostRam,
    pub per_core: Vec<CoreUsage>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct HostRam {
    pub total_bytes: i64,
    pub used_bytes: i64,
    pub available_bytes: i64,
    pub used_pct: f64,
    pub swap_used_bytes: i64,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct CoreUsage {
    #[serde(default, deserialize_with = "deserialize_string_or_int")]
    pub id: String,
    pub used_pct: f64,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Summary {
    pub pss_bytes: i64,
    pub rss_bytes: i64,
    pub private_bytes: i64,
    pub shared_bytes: i64,
    pub swap_bytes: i64,
    pub host_ram_pct: f64,
    pub cpu_pct: f64,
    pub host_cpu_pct: f64,
    pub process_count: i64,
    pub thread_count: i64,
    pub uptime_s: i64,
    pub event_loop_lag_ms: f64,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Component {
    pub id: String,
    pub label: String,
    pub processes: i64,
    pub threads: i64,
    pub cpu_pct: f64,
    pub pss_bytes: i64,
    pub rss_bytes: i64,
    pub private_bytes: i64,
    pub ram_share_pct: f64,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Process {
    pub pid: i64,
    pub component: String,
    pub role: String,
    pub comm: String,
    pub state: String,
    pub threads: i64,
    pub cpu_pct: f64,
    pub pss_bytes: i64,
    pub rss_bytes: i64,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Pool {
    pub accounts: Vec<PoolAccount>,
    pub contexts_open: i64,
    pub contexts_total: i64,
    pub warm_pages: i64,
    pub warm_pool_limit: i64,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct PoolAccount {
    pub id: String,
    pub transport: String,
    pub browser: String,
    pub open_pages: i64,
    pub warm_pages: i64,
    pub in_flight: i64,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Peaks {
    pub max_pss_bytes: i64,
    pub max_cpu_pct: f64,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct HistorySample {
    pub at: i64,
    pub proxy_pss_bytes: i64,
    pub proxy_host_cpu_pct: f64,
    pub host_cpu_pct: f64,
    pub host_ram_pct: f64,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct LogEntry {
    pub at: i64,
    pub level: String,
    pub message: String,
    pub account: Option<String>,
    pub model: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Logs {
    pub logs: Vec<LogEntry>,
}

pub type LogsSnapshot = Logs;

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct ModelCatalog {
    pub data: Vec<ModelInfo>,
}

/// Skill disponível no harness.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct Skill {
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub path: String,
}

/// Resposta de `GET /skills`.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct SkillCatalog {
    #[serde(default)]
    pub skills: Vec<Skill>,
}

/// Servidor MCP registrado no harness.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct McpServer {
    pub name: String,
    #[serde(default)]
    pub transport: String,
    #[serde(default)]
    pub command: String,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub tools: Vec<String>,
}

/// Resposta de `GET /mcp/servers`.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct McpServerCatalog {
    #[serde(default)]
    pub servers: Vec<McpServer>,
}

/// Tool exposta pelo harness.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct HarnessTool {
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub source: String,
}

/// Resposta de `GET /tools`.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct ToolCatalog {
    #[serde(default)]
    pub tools: Vec<HarnessTool>,
}

/// Snapshot do planner (`GET /planner/state`).
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlannerState {
    #[serde(default)]
    pub todos: Vec<PlannerTodo>,
    #[serde(default)]
    pub plan: PlannerPlan,
    #[serde(default)]
    pub goals: Vec<PlannerGoal>,
    #[serde(default)]
    pub current_goal_id: Option<String>,
}

/// Tarefa do planner.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlannerTodo {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub priority: String,
    #[serde(default, deserialize_with = "nullable_vec")]
    pub dependencies: Vec<String>,
    #[serde(default, deserialize_with = "nullable_vec")]
    pub tags: Vec<String>,
    #[serde(default)]
    pub created_at: Option<String>,
    #[serde(default)]
    pub updated_at: Option<String>,
}

/// Plano do planner e seus passos ordenados.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlannerPlan {
    pub id: String,
    pub title: String,
    #[serde(default, deserialize_with = "nullable_vec")]
    pub steps: Vec<PlannerStep>,
    #[serde(default, deserialize_with = "nullable_vec")]
    pub notes: Vec<String>,
    #[serde(default, deserialize_with = "nullable_vec")]
    pub revisions: Vec<Value>,
    #[serde(default)]
    pub created_at: Option<String>,
    #[serde(default)]
    pub updated_at: Option<String>,
}

/// Passo do plano.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlannerStep {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub status: String,
    #[serde(default, deserialize_with = "nullable_vec")]
    pub notes: Vec<String>,
}

/// Objetivo do planner.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlannerGoal {
    pub id: String,
    pub objective: String,
    #[serde(default, deserialize_with = "nullable_vec")]
    pub criteria: Vec<String>,
    #[serde(default, deserialize_with = "nullable_vec")]
    pub metrics: Vec<PlannerMetric>,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub progress: f64,
    #[serde(default)]
    pub deadline: Option<String>,
    #[serde(default)]
    pub parent_id: Option<String>,
    #[serde(default)]
    pub created_at: Option<String>,
    #[serde(default)]
    pub updated_at: Option<String>,
}

/// Métrica de acompanhamento de um objetivo.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlannerMetric {
    pub name: String,
    #[serde(default)]
    pub target: f64,
    #[serde(default)]
    pub current: f64,
    #[serde(default)]
    pub unit: Option<String>,
}

/// Aprovação de tool pendente (`GET /approvals`).
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Approval {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub tool: String,
    /// Sessão que pediu a aprovação, quando publicada pelo host.
    #[serde(default, alias = "session_id")]
    pub session_id: Option<String>,
    /// Argumentos da chamada aguardando decisão.
    #[serde(default)]
    pub arguments: Value,
    /// Instante de criação publicado pelo host.
    #[serde(default, alias = "created_at")]
    pub created_at: Option<String>,
    #[serde(default, alias = "human_title")]
    pub human_title: Option<String>,
    #[serde(default, alias = "human_description")]
    pub human_description: Option<String>,
    #[serde(default)]
    pub target: Option<String>,
    #[serde(default, alias = "risk_level")]
    pub risk_level: Option<String>,
    #[serde(default, alias = "diff_stats")]
    pub diff_stats: Option<(usize, usize)>,
}

/// Diff consolidado de um turno de execução na sessão.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TurnDiff {
    #[serde(default, alias = "turn_id")]
    pub turn_id: String,
    #[serde(default)]
    pub files: Vec<FileDiffEntry>,
    #[serde(default, alias = "total_added")]
    pub total_added: usize,
    #[serde(default, alias = "total_removed")]
    pub total_removed: usize,
}

/// Projeto persistido no backend unificado (`GET /api/projects`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectItem {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub path: String,
    #[serde(default, alias = "last_opened_at")]
    pub last_opened_at: String,
    #[serde(default, alias = "created_at")]
    pub created_at: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct ProjectsResponse {
    pub projects: Vec<ProjectItem>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct ProjectMutationResponse {
    pub project: Option<ProjectItem>,
    pub projects: Vec<ProjectItem>,
    pub ok: bool,
}

/// Resposta de `GET /approvals`.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct Approvals {
    #[serde(default)]
    pub approvals: Vec<Approval>,
}

/// Pergunta individual publicada pelo agente.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentQuestion {
    pub id: String,
    #[serde(default)]
    pub question: String,
    /// Cabeçalho curto exibido acima da pergunta.
    #[serde(default)]
    pub header: Option<String>,
    #[serde(default)]
    pub options: Vec<String>,
    #[serde(default)]
    pub multi_select: bool,
}

/// Conjunto de perguntas aguardando resposta.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuestionSet {
    pub id: String,
    #[serde(default)]
    pub session_id: String,
    #[serde(default)]
    pub questions: Vec<AgentQuestion>,
}

/// Resposta de `GET /questions`.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct Questions {
    #[serde(default)]
    pub questions: Vec<QuestionSet>,
}

/// Resposta enviada para uma pergunta (`POST /questions/:id/answer`).
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AnswerItem {
    pub id: String,
    pub selected: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub custom: Option<String>,
}

/// Resposta de `GET /schedules`.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct Schedules {
    #[serde(default)]
    pub schedules: Vec<Schedule>,
    /// Total publicado pelo host (pode divergir do vetor truncado).
    #[serde(default)]
    pub total: Option<i64>,
}

/// Tarefa agendada publicada pelo host.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Schedule {
    pub id: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub prompt: String,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub rule: ScheduleRule,
    /// Próxima ocorrência publicada pelo host.
    #[serde(default)]
    pub scheduled_at: Option<String>,
    #[serde(default)]
    pub created_at: Option<String>,
    /// Sessão que criou a tarefa.
    #[serde(default)]
    pub session_id: Option<String>,
}

/// Regra de recorrência de um agendamento.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScheduleRule {
    #[serde(default)]
    pub kind: String,
    /// Horário do dia (regra `at`).
    #[serde(default)]
    pub at: Option<String>,
    /// Atraso em segundos (regra `after`).
    #[serde(default)]
    pub after_seconds: Option<i64>,
    /// Intervalo em segundos (regra `every`).
    #[serde(default)]
    pub every_seconds: Option<i64>,
    /// Expressão cron (regra `cron`).
    #[serde(default)]
    pub expression: Option<String>,
}

/// Resposta de `GET /deliverables`.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct Deliverables {
    #[serde(default)]
    pub deliverables: Vec<Deliverable>,
}

/// Arquivo entregue ao usuário.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct Deliverable {
    #[serde(default)]
    pub path: String,
    #[serde(default)]
    pub description: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct ModelInfo {
    pub id: String,
    pub context_length: Option<i64>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct AccountAction {
    pub action: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shape: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Orchestrator {
    pub config: OrchestratorConfig,
    pub benchmark_running: bool,
    pub summary: OrchestratorSummary,
    pub models: Vec<OrchestratorModel>,
    pub recent: Vec<OrchestratorRecent>,
    pub history: Vec<OrchestratorHistory>,
}

pub type OrchestratorSnapshot = Orchestrator;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct WaiterRouting {
    pub planning: Vec<String>,
    pub coding: Vec<String>,
    pub extreme: Vec<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct OrchestratorConfig {
    pub models: Vec<String>,
    #[serde(default, alias = "responseTimeoutMs")]
    pub response_timeout_ms: i64,
    #[serde(default, alias = "stallTimeoutMs")]
    pub stall_timeout_ms: i64,
    #[serde(default, alias = "maxFailovers")]
    pub max_failovers: i64,
    #[serde(default, alias = "benchStaleMs")]
    pub bench_stale_ms: i64,
    #[serde(default, alias = "exploreEvery")]
    pub explore_every: i64,
    pub strategy: String,
    #[serde(default, alias = "circuitBreakerFailures")]
    pub circuit_breaker_failures: i64,
    #[serde(default, alias = "circuitBreakerCooldownMs")]
    pub circuit_breaker_cooldown_ms: i64,
    #[serde(default, alias = "waiterEnabled")]
    pub waiter_enabled: bool,
    #[serde(default, alias = "waiterRouting")]
    pub waiter_routing: WaiterRouting,
    #[serde(default, alias = "extremeContextChars")]
    pub extreme_context_chars: i64,
    #[serde(default, alias = "autoEscalateOnError")]
    pub auto_escalate_on_error: bool,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct OrchestratorSummary {
    pub leader: Option<String>,
    pub enabled_count: i64,
    pub available_count: i64,
    pub total_requests: i64,
    pub resolved_requests: i64,
    pub failover_saves: i64,
    pub effective_accuracy_pct: Option<f64>,
    pub avg_ttft_ms: Option<f64>,
    pub total_outcomes: i64,
    pub total_timeouts: i64,
    pub total_failures: i64,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct OrchestratorModel {
    pub model: String,
    pub enabled: bool,
    pub available: bool,
    pub has_slot: bool,
    pub leader: bool,
    pub circuit: String,
    pub cooldown_remaining_ms: i64,
    pub score: f64,
    pub reliability_score: f64,
    pub speed_score: f64,
    pub success_rate: Option<f64>,
    pub samples: i64,
    pub successes: i64,
    pub failures: i64,
    pub timeouts: i64,
    pub consecutive_failures: i64,
    pub ttft_ewma_ms: Option<f64>,
    pub ttft_p50_ms: Option<f64>,
    pub ttft_p95_ms: Option<f64>,
    pub duration_ewma_ms: Option<f64>,
    pub tokens_per_sec_ewma: Option<f64>,
    pub last_measured_at: Option<String>,
    pub needs_bench: bool,
    pub bench_reason: Option<String>,
    pub failure_breakdown: Value,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct OrchestratorRecent {
    pub id: Option<i64>,
    pub at: String,
    pub model: String,
    pub account: Option<String>,
    pub transport: Option<String>,
    pub source: Option<String>,
    pub decision_reason: Option<String>,
    #[serde(default, alias = "taskKind")]
    pub task_kind: Option<String>,
    pub ok: bool,
    pub timed_out: bool,
    pub failure_kind: Option<String>,
    pub ttft_ms: Option<f64>,
    pub duration_ms: Option<f64>,
    pub output_tokens: Option<i64>,
    pub tokens_per_sec: Option<f64>,
    pub failover_from: Option<String>,
}

pub type OrchestratorRecentEntry = OrchestratorRecent;

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct OrchestratorHistory {
    pub at: String,
    pub model: String,
    pub ok: bool,
    pub timed_out: bool,
    pub ttft_ms: Option<f64>,
    pub duration_ms: Option<f64>,
    pub tokens_per_sec: Option<f64>,
    pub source: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Benchmarks {
    #[serde(default)]
    pub summary: BenchmarksSummary,
    #[serde(default)]
    pub stages: Vec<BenchmarkStage>,
    #[serde(default)]
    pub by_page_mode: Vec<BenchmarkPageMode>,
    #[serde(default)]
    pub by_transport: Vec<BenchmarkGroup>,
    #[serde(default)]
    pub by_model: Vec<BenchmarkGroup>,
    #[serde(default)]
    pub by_account: Vec<BenchmarkGroup>,
    #[serde(default)]
    pub recent: Vec<BenchmarkRecent>,
    #[serde(default)]
    pub filters: BenchmarkFilters,
    #[serde(default)]
    pub benchmark_running: bool,
}

pub type BenchmarksSnapshot = Benchmarks;

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct BenchmarksSummary {
    #[serde(default)]
    pub samples: i64,
    #[serde(default)]
    pub ok_count: i64,
    #[serde(default)]
    pub error_count: i64,
    #[serde(default)]
    pub success_rate: Option<f64>,
    #[serde(default)]
    pub avg_total_ms: Option<f64>,
    #[serde(default)]
    pub p50_total_ms: Option<f64>,
    #[serde(default)]
    pub p95_total_ms: Option<f64>,
    #[serde(default)]
    pub avg_ttft_ms: Option<f64>,
    #[serde(default)]
    pub avg_tokens_per_sec: Option<f64>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct BenchmarkStage {
    #[serde(default)]
    pub key: String,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub count: i64,
    #[serde(default)]
    pub avg_ms: Option<f64>,
    #[serde(default)]
    pub p50_ms: Option<f64>,
    #[serde(default)]
    pub p95_ms: Option<f64>,
    #[serde(default)]
    pub min_ms: Option<f64>,
    #[serde(default)]
    pub max_ms: Option<f64>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct BenchmarkPageMode {
    #[serde(default)]
    pub key: String,
    #[serde(default)]
    pub samples: i64,
    #[serde(default)]
    pub ok: i64,
    #[serde(default)]
    pub errors: i64,
    #[serde(default)]
    pub success_rate: Option<f64>,
    #[serde(default)]
    pub avg_queue_ms: Option<f64>,
    #[serde(default)]
    pub avg_page_prep_ms: Option<f64>,
    #[serde(default)]
    pub avg_submit_ms: Option<f64>,
    #[serde(default)]
    pub avg_dispatch_ms: Option<f64>,
    #[serde(default)]
    pub avg_upstream_wait_ms: Option<f64>,
    #[serde(default)]
    pub avg_stream_ms: Option<f64>,
    #[serde(default)]
    pub avg_first_byte_ms: Option<f64>,
    #[serde(default)]
    pub avg_total_ms: Option<f64>,
    #[serde(default)]
    pub p50_total_ms: Option<f64>,
    #[serde(default)]
    pub p95_total_ms: Option<f64>,
    #[serde(default)]
    pub avg_tokens_per_sec: Option<f64>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct BenchmarkGroup {
    #[serde(default)]
    pub key: String,
    #[serde(default)]
    pub samples: i64,
    #[serde(default)]
    pub ok: i64,
    #[serde(default)]
    pub errors: i64,
    #[serde(default)]
    pub success_rate: Option<f64>,
    #[serde(default)]
    pub avg_queue_ms: Option<f64>,
    #[serde(default)]
    pub avg_page_prep_ms: Option<f64>,
    #[serde(default)]
    pub avg_submit_ms: Option<f64>,
    #[serde(default)]
    pub avg_dispatch_ms: Option<f64>,
    #[serde(default)]
    pub avg_upstream_wait_ms: Option<f64>,
    #[serde(default)]
    pub avg_stream_ms: Option<f64>,
    #[serde(default)]
    pub avg_first_byte_ms: Option<f64>,
    #[serde(default)]
    pub avg_total_ms: Option<f64>,
    #[serde(default)]
    pub p50_total_ms: Option<f64>,
    #[serde(default)]
    pub p95_total_ms: Option<f64>,
    #[serde(default)]
    pub avg_tokens_per_sec: Option<f64>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct BenchmarkRecent {
    #[serde(default)]
    pub id: Option<i64>,
    #[serde(default)]
    pub at: String,
    #[serde(default)]
    pub source: Option<String>,
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub account: Option<String>,
    #[serde(default)]
    pub transport: Option<String>,
    #[serde(default)]
    pub page_mode: Option<String>,
    #[serde(default)]
    pub ok: bool,
    #[serde(default)]
    pub failure_kind: Option<String>,
    #[serde(default)]
    pub http_status: Option<i64>,
    #[serde(default)]
    pub queue_ms: Option<f64>,
    #[serde(default)]
    pub page_prep_ms: Option<f64>,
    #[serde(default)]
    pub submit_ms: Option<f64>,
    #[serde(default)]
    pub dispatch_ms: Option<f64>,
    #[serde(default)]
    pub upstream_wait_ms: Option<f64>,
    #[serde(default)]
    pub stream_ms: Option<f64>,
    #[serde(default)]
    pub first_byte_ms: Option<f64>,
    #[serde(default)]
    pub total_ms: Option<f64>,
    #[serde(default)]
    pub output_tokens: Option<i64>,
    #[serde(default)]
    pub tokens_per_sec: Option<f64>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct BenchmarkFilters {
    #[serde(default)]
    pub models: Vec<String>,
    #[serde(default)]
    pub transports: Vec<String>,
    #[serde(default)]
    pub accounts: Vec<String>,
    #[serde(default)]
    pub sources: Vec<String>,
    #[serde(default)]
    pub page_modes: Vec<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_the_skills_contract() {
        let catalog: SkillCatalog = serde_json::from_str(
            r#"{"skills":[{"name":"pdf","description":"Extrai texto de PDFs","source":"builtin","enabled":true,"path":"/skills/pdf"}]}"#,
        )
        .expect("catálogo de skills válido");

        assert_eq!(catalog.skills.len(), 1);
        let skill = &catalog.skills[0];
        assert_eq!(skill.name, "pdf");
        assert_eq!(skill.description, "Extrai texto de PDFs");
        assert_eq!(skill.source, "builtin");
        assert!(skill.enabled);
        assert_eq!(skill.path, "/skills/pdf");
    }

    #[test]
    fn parses_the_mcp_servers_contract() {
        let catalog: McpServerCatalog = serde_json::from_str(
            r#"{"servers":[{"name":"files","transport":"stdio","command":"mcp-files","url":"","status":"connected","tools":["read","write"]}]}"#,
        )
        .expect("catálogo de servidores MCP válido");

        assert_eq!(catalog.servers.len(), 1);
        let server = &catalog.servers[0];
        assert_eq!(server.name, "files");
        assert_eq!(server.transport, "stdio");
        assert_eq!(server.command, "mcp-files");
        assert!(server.url.is_empty());
        assert_eq!(server.status, "connected");
        assert_eq!(server.tools, vec!["read".to_string(), "write".to_string()]);
    }

    #[test]
    fn parses_the_tools_contract() {
        let catalog: ToolCatalog = serde_json::from_str(
            r#"{"tools":[{"name":"shell","description":"Executa comandos","source":"builtin"}]}"#,
        )
        .expect("catálogo de tools válido");

        assert_eq!(catalog.tools.len(), 1);
        let tool = &catalog.tools[0];
        assert_eq!(tool.name, "shell");
        assert_eq!(tool.description, "Executa comandos");
        assert_eq!(tool.source, "builtin");
    }

    #[test]
    fn missing_optional_fields_use_defaults() {
        let catalog: SkillCatalog =
            serde_json::from_str(r#"{"skills":[{"name":"min"}]}"#).expect("skill parcial válido");
        let skill = &catalog.skills[0];
        assert!(skill.description.is_empty());
        assert!(skill.source.is_empty());
        assert!(!skill.enabled);
        assert!(skill.path.is_empty());

        let servers: McpServerCatalog = serde_json::from_str(r#"{"servers":[{"name":"local"}]}"#)
            .expect("servidor parcial válido");
        let server = &servers.servers[0];
        assert!(server.transport.is_empty());
        assert!(server.status.is_empty());
        assert!(server.tools.is_empty());
    }

    #[test]
    fn empty_catalogs_are_valid() {
        let skills: SkillCatalog = serde_json::from_str(r#"{"skills":[]}"#).expect("skills vazias");
        let servers: McpServerCatalog =
            serde_json::from_str(r#"{"servers":[]}"#).expect("servidores vazios");
        let tools: ToolCatalog = serde_json::from_str(r#"{"tools":[]}"#).expect("tools vazias");

        assert!(skills.skills.is_empty());
        assert!(servers.servers.is_empty());
        assert!(tools.tools.is_empty());
    }

    const PLANNER_PAYLOAD: &str = r#"{
        "todos": [{
            "id": "t1",
            "title": "Escrever o parser",
            "description": null,
            "status": "in_progress",
            "priority": "high",
            "dependencies": ["t0"],
            "tags": ["parser"],
            "createdAt": "2026-01-01T10:00:00Z",
            "updatedAt": null
        }],
        "plan": {
            "id": "p1",
            "title": "Entregar o planner",
            "steps": [
                {"id": "s1", "title": "Mapear o contrato", "status": "done", "notes": ["ok"]},
                {"id": "s2", "title": "Implementar a view", "status": "pending", "notes": []}
            ],
            "notes": ["nota do plano"],
            "revisions": [],
            "createdAt": "2026-01-01T09:00:00Z",
            "updatedAt": "2026-01-01T11:00:00Z"
        },
        "goals": [{
            "id": "g1",
            "objective": "Mostrar o estado do planner",
            "criteria": ["A view existe"],
            "metrics": [{"name": "Tarefas", "target": 10, "current": 4, "unit": null}],
            "status": "in_progress",
            "progress": 0.4,
            "deadline": null,
            "parentId": null,
            "createdAt": "2026-01-01T08:00:00Z",
            "updatedAt": "2026-01-01T12:00:00Z"
        }],
        "currentGoalId": "g1"
    }"#;

    #[test]
    fn parses_the_planner_state_contract() {
        let state: PlannerState =
            serde_json::from_str(PLANNER_PAYLOAD).expect("estado do planner válido");

        assert_eq!(state.current_goal_id.as_deref(), Some("g1"));
        assert_eq!(state.todos.len(), 1);
        let todo = &state.todos[0];
        assert_eq!(todo.id, "t1");
        assert_eq!(todo.title, "Escrever o parser");
        assert!(todo.description.is_none());
        assert_eq!(todo.status, "in_progress");
        assert_eq!(todo.priority, "high");
        assert_eq!(todo.dependencies, vec!["t0".to_string()]);
        assert_eq!(todo.tags, vec!["parser".to_string()]);
        assert_eq!(todo.created_at.as_deref(), Some("2026-01-01T10:00:00Z"));
        assert!(todo.updated_at.is_none());

        assert_eq!(state.plan.id, "p1");
        assert_eq!(state.plan.title, "Entregar o planner");
        assert_eq!(state.plan.steps.len(), 2);
        assert_eq!(state.plan.steps[0].status, "done");
        assert_eq!(state.plan.steps[1].notes.len(), 0);
        assert_eq!(state.plan.notes, vec!["nota do plano".to_string()]);

        assert_eq!(state.goals.len(), 1);
        let goal = &state.goals[0];
        assert_eq!(goal.objective, "Mostrar o estado do planner");
        assert_eq!(goal.criteria, vec!["A view existe".to_string()]);
        assert_eq!(goal.metrics.len(), 1);
        assert_eq!(goal.metrics[0].name, "Tarefas");
        assert_eq!(goal.metrics[0].target, 10.0);
        assert_eq!(goal.metrics[0].current, 4.0);
        assert!(goal.metrics[0].unit.is_none());
        assert_eq!(goal.progress, 0.4);
        assert!(goal.deadline.is_none());
        assert!(goal.parent_id.is_none());
    }

    #[test]
    fn planner_state_accepts_null_optional_fields() {
        let state: PlannerState = serde_json::from_str(
            r#"{
                "todos": [{"id": "t1", "title": "Tarefa", "description": null, "status": "pending", "priority": "low", "dependencies": null, "tags": null, "createdAt": null, "updatedAt": null}],
                "plan": {"id": "p1", "title": "Plano", "steps": null, "notes": null, "revisions": null, "createdAt": null, "updatedAt": null},
                "goals": [{"id": "g1", "objective": "Objetivo", "criteria": null, "metrics": null, "status": "pending", "progress": 0, "deadline": null, "parentId": null, "createdAt": null, "updatedAt": null}],
                "currentGoalId": null
            }"#,
        )
        .expect("estado do planner com nulos válido");

        assert!(state.current_goal_id.is_none());
        assert!(state.todos[0].dependencies.is_empty());
        assert!(state.todos[0].tags.is_empty());
        assert!(state.plan.steps.is_empty());
        assert!(state.plan.notes.is_empty());
        assert!(state.goals[0].metrics.is_empty());
    }

    #[test]
    fn empty_planner_state_is_valid() {
        let state: PlannerState = serde_json::from_str(
            r#"{"todos":[],"plan":{"id":"p","title":"","steps":[],"notes":[],"revisions":[]},"goals":[],"currentGoalId":null}"#,
        )
        .expect("estado do planner vazio válido");

        assert!(state.todos.is_empty());
        assert!(state.plan.steps.is_empty());
        assert!(state.goals.is_empty());
        assert!(state.current_goal_id.is_none());
    }

    #[test]
    fn parses_the_approvals_contract() {
        let catalog: Approvals = serde_json::from_str(
            r#"{"approvals":[{"id":"ap1","tool":"shell","sessionId":"s1","arguments":{"cmd":"ls"},"createdAt":"2026-01-01T10:00:00Z"}]}"#,
        )
        .expect("catálogo de aprovações válido");

        assert_eq!(catalog.approvals.len(), 1);
        let approval = &catalog.approvals[0];
        assert_eq!(approval.id, "ap1");
        assert_eq!(approval.tool, "shell");
        assert_eq!(approval.session_id.as_deref(), Some("s1"));
        assert_eq!(approval.arguments["cmd"], "ls");
        assert_eq!(approval.created_at.as_deref(), Some("2026-01-01T10:00:00Z"));
    }

    #[test]
    fn parses_the_questions_contract() {
        let catalog: Questions = serde_json::from_str(
            r#"{"questions":[{"id":"q1","sessionId":"s1","questions":[{"id":"q1a","question":"Como seguir?","header":"Continuação","options":["Sim","Não"],"multiSelect":true}]}]}"#,
        )
        .expect("catálogo de perguntas válido");

        assert_eq!(catalog.questions.len(), 1);
        let set = &catalog.questions[0];
        assert_eq!(set.id, "q1");
        assert_eq!(set.session_id, "s1");
        assert_eq!(set.questions.len(), 1);
        let question = &set.questions[0];
        assert_eq!(question.id, "q1a");
        assert_eq!(question.question, "Como seguir?");
        assert_eq!(question.header.as_deref(), Some("Continuação"));
        assert_eq!(question.options, vec!["Sim".to_string(), "Não".to_string()]);
        assert!(question.multi_select);
    }

    #[test]
    fn parses_the_schedules_contract() {
        let catalog: Schedules = serde_json::from_str(
            r#"{"schedules":[{"id":"s1","title":"Enviar relatório","prompt":"Resume o dia","status":"active","rule":{"kind":"after","at":null,"afterSeconds":10,"everySeconds":null,"expression":null},"scheduledAt":"2026-12-04T12:00:00Z","createdAt":"2026-12-04T11:59:00Z","sessionId":"sess-1"}],"total":1}"#,
        )
        .expect("catálogo de agendamentos válido");

        assert_eq!(catalog.total, Some(1));
        assert_eq!(catalog.schedules.len(), 1);
        let schedule = &catalog.schedules[0];
        assert_eq!(schedule.id, "s1");
        assert_eq!(schedule.title, "Enviar relatório");
        assert_eq!(schedule.prompt, "Resume o dia");
        assert_eq!(schedule.status, "active");
        assert_eq!(schedule.rule.kind, "after");
        assert_eq!(schedule.rule.after_seconds, Some(10));
        assert!(schedule.rule.at.is_none());
        assert!(schedule.rule.every_seconds.is_none());
        assert!(schedule.rule.expression.is_none());
        assert_eq!(
            schedule.scheduled_at.as_deref(),
            Some("2026-12-04T12:00:00Z")
        );
        assert_eq!(schedule.created_at.as_deref(), Some("2026-12-04T11:59:00Z"));
        assert_eq!(schedule.session_id.as_deref(), Some("sess-1"));
    }

    #[test]
    fn schedules_accept_null_optional_fields() {
        let catalog: Schedules = serde_json::from_str(
            r#"{"schedules":[{"id":"s1","title":"Tarefa","prompt":"","status":"paused","rule":{"kind":"cron","at":null,"afterSeconds":null,"everySeconds":null,"expression":null},"scheduledAt":null,"createdAt":null,"sessionId":null}],"total":null}"#,
        )
        .expect("agendamentos com nulos válido");

        assert!(catalog.total.is_none());
        let schedule = &catalog.schedules[0];
        assert!(schedule.scheduled_at.is_none());
        assert!(schedule.created_at.is_none());
        assert!(schedule.session_id.is_none());
        assert!(schedule.rule.expression.is_none());
    }

    #[test]
    fn parses_the_deliverables_contract() {
        let catalog: Deliverables = serde_json::from_str(
            r#"{"deliverables":[{"path":"/tmp/relatorio.pdf","description":"Relatório final"},{"path":"/tmp/dados.csv","description":null}]}"#,
        )
        .expect("catálogo de entregáveis válido");

        assert_eq!(catalog.deliverables.len(), 2);
        assert_eq!(catalog.deliverables[0].path, "/tmp/relatorio.pdf");
        assert_eq!(
            catalog.deliverables[0].description.as_deref(),
            Some("Relatório final")
        );
        assert_eq!(catalog.deliverables[1].path, "/tmp/dados.csv");
        assert!(catalog.deliverables[1].description.is_none());
    }

    #[test]
    fn empty_schedules_and_deliverables_are_valid() {
        let schedules: Schedules =
            serde_json::from_str(r#"{"schedules":[]}"#).expect("agenda vazia");
        let deliverables: Deliverables =
            serde_json::from_str(r#"{"deliverables":[]}"#).expect("entregáveis vazios");

        assert!(schedules.schedules.is_empty());
        assert!(deliverables.deliverables.is_empty());
    }

    #[test]
    fn empty_approvals_and_questions_are_valid() {
        let approvals: Approvals =
            serde_json::from_str(r#"{"approvals":[]}"#).expect("aprovações vazias");
        let questions: Questions =
            serde_json::from_str(r#"{"questions":[]}"#).expect("perguntas vazias");

        assert!(approvals.approvals.is_empty());
        assert!(questions.questions.is_empty());
    }

    #[test]
    fn answers_serialize_the_question_contract() {
        let answers = vec![AnswerItem {
            id: "q1a".to_string(),
            selected: vec!["Sim".to_string()],
            custom: Some("amanhã".to_string()),
        }];

        let payload = serde_json::to_value(&answers).expect("respostas serializáveis");

        assert_eq!(payload[0]["id"], "q1a");
        assert_eq!(payload[0]["selected"][0], "Sim");
        assert_eq!(payload[0]["custom"], "amanhã");
    }

    #[test]
    fn setting_choices_accepts_map_and_pair_arrays() {
        let map_json = r#"{"id":"transportMode","label":"Origens","value":"both","choices":{"both":"Ambos","api":"Somente API"}}"#;
        let from_map: Setting = serde_json::from_str(map_json).expect("choices como objeto");
        let choices = from_map.choices.expect("choices presentes");
        assert_eq!(choices.len(), 2);
        assert!(choices.contains(&("both".to_string(), "Ambos".to_string())));

        let array_json = r#"{"id":"transportMode","label":"Origens","value":"both","choices":[["both","Ambos"],["playground","Playground"]]}"#;
        let from_array: Setting = serde_json::from_str(array_json).expect("choices como pares");
        assert_eq!(
            from_array.choices.expect("choices presentes"),
            vec![
                ("both".to_string(), "Ambos".to_string()),
                ("playground".to_string(), "Playground".to_string()),
            ]
        );
    }

    #[test]
    fn core_usage_id_accepts_string_and_integer() {
        let str_core: CoreUsage =
            serde_json::from_str(r#"{"id":"cpu0","used_pct":42.5}"#).expect("id string");
        assert_eq!(str_core.id, "cpu0");
        assert_eq!(str_core.used_pct, 42.5);

        let int_core: CoreUsage =
            serde_json::from_str(r#"{"id":3,"used_pct":12.0}"#).expect("id inteiro");
        assert_eq!(int_core.id, "3");
    }

    #[test]
    fn dashboard_state_and_orchestrator_handle_camel_case_and_waiter_fields() {
        let state_json = r#"{
            "browserEngine": "chromium",
            "usage": [{"day":"2026-12-07","model":"m1","account":"acc1","calls":5,"tokens":1000,"measured":4,"longest":320}],
            "settings": [{"id":"priority","label":"Prioridade","value":"api","choices":{"api":"API primeiro"}}]
        }"#;
        let state: DashboardState = serde_json::from_str(state_json).expect("DashboardState");
        assert_eq!(state.browser_engine, "chromium");
        assert_eq!(state.usage.len(), 1);
        assert_eq!(state.usage[0].calls, 5);
        assert_eq!(state.settings[0].choices.as_ref().map(Vec::len), Some(1));

        let orch_json = r#"{
            "config": {
                "models": ["m1"],
                "responseTimeoutMs": 120000,
                "waiterEnabled": true,
                "waiterRouting": {"planning": ["p1"], "coding": ["c1"], "extreme": ["e1"]},
                "extremeContextChars": 48000,
                "autoEscalateOnError": true
            },
            "recent": [{"model":"m1","task_kind":"coding","ok":true}]
        }"#;
        let orch: OrchestratorSnapshot = serde_json::from_str(orch_json).expect("Orchestrator");
        assert_eq!(orch.config.response_timeout_ms, 120000);
        assert!(orch.config.waiter_enabled);
        assert_eq!(orch.config.waiter_routing.coding, vec!["c1".to_string()]);
        assert_eq!(orch.config.extreme_context_chars, 48000);
        assert!(orch.config.auto_escalate_on_error);
        assert_eq!(orch.recent[0].task_kind.as_deref(), Some("coding"));
    }

    #[test]
    fn approval_mode_turn_diff_and_projects_deserialize() {
        let mode: ApprovalMode = serde_json::from_str(r#""accept_edits""#).expect("ApprovalMode");
        assert_eq!(mode, ApprovalMode::AcceptEdits);

        let diff: TurnDiff = serde_json::from_str(
            r#"{"turnId":"t1","files":[{"path":"src/main.rs","operation":"edit","added":3,"removed":1,"patch":"@@","createdAt":"2026-12-07T00:00:00Z"}],"totalAdded":3,"totalRemoved":1}"#,
        )
        .expect("TurnDiff");
        assert_eq!(diff.turn_id, "t1");
        assert_eq!(diff.files.len(), 1);
        assert_eq!(diff.total_added, 3);

        let proj: ProjectItem = serde_json::from_str(
            r#"{"id":"p1","name":"demo","path":"/tmp/demo","lastOpenedAt":"2026-12-07T00:00:00Z","createdAt":"2026-12-07T00:00:00Z"}"#,
        )
        .expect("ProjectItem");
        assert_eq!(proj.name, "demo");
        assert_eq!(proj.path, "/tmp/demo");

        let approval: Approval = serde_json::from_str(
            r#"{"id":"a1","tool":"edit_file","humanTitle":"Edit main.rs","humanDescription":"Modify src/main.rs","target":"src/main.rs","riskLevel":"edit","diffStats":[4,1]}"#,
        )
        .expect("Approval enriquecida");
        assert_eq!(approval.human_title.as_deref(), Some("Edit main.rs"));
        assert_eq!(approval.diff_stats, Some((4, 1)));
    }
}
