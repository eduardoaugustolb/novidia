use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Estado ciclo de vida de uma sessão exposta para a UI nativa.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionState {
    Idle,
    Running,
    WaitingApproval,
    Cancelled,
    Completed,
    Failed,
}

/// Projeção resumida de uma sessão.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionSummary {
    pub id: String,
    pub title: String,
    pub model: Option<String>,
    pub workspace: Option<String>,
    pub state: SessionState,
    pub created_at: String,
    pub updated_at: String,
    pub message_count: usize,
}

/// Mensagem persistida na sessão.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Message {
    pub id: String,
    pub role: String,
    pub text: String,
    pub created_at: String,
}

/// Aprovação de tool pendente na sessão.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingApproval {
    pub id: String,
    pub tool: String,
    pub arguments: Value,
    pub created_at: String,
    /// Sessão que pediu a aprovação, quando conhecida.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
}

/// Projeção completa de uma sessão.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionDetail {
    #[serde(flatten)]
    pub summary: SessionSummary,
    pub messages: Vec<Message>,
    pub pending_approval: Option<PendingApproval>,
}

/// Evento de sessão transportado por SSE.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionEvent {
    /// Identificador monotônico por sessão; é o cursor de `Last-Event-ID`.
    pub id: u64,
    pub session_id: String,
    /// Tipo do evento (`agent.started`, `assistant.delta`, ...).
    #[serde(rename = "type")]
    pub kind: String,
    pub data: Value,
    pub created_at: String,
}

/// Codificação de conteúdo de um anexo enviado na mensagem.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AttachmentEncoding {
    #[default]
    Utf8,
    Base64,
}

/// Anexo enviado junto com uma mensagem do usuário.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AttachmentInput {
    pub name: String,
    #[serde(default)]
    pub content: Option<String>,
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default)]
    pub encoding: AttachmentEncoding,
}

/// Mensagem do usuário entregue ao agent loop.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UserMessage {
    pub id: String,
    pub text: String,
    pub model: Option<String>,
    #[serde(default)]
    pub attachments: Vec<AttachmentInput>,
}

/// Modelo disponível para as sessões.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelInfo {
    pub id: String,
    pub name: String,
    pub provider: String,
    pub default_model: bool,
}

/// Corpo aceito por `POST /sessions`.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateSessionRequest {
    pub title: Option<String>,
    pub model: Option<String>,
    pub workspace: Option<String>,
}

/// Corpo aceito por `POST /sessions/:id/messages`.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SendMessageRequest {
    pub text: String,
    pub model: Option<String>,
    #[serde(default)]
    pub attachments: Vec<AttachmentInput>,
}

/// Corpo aceito por `POST /tools/:name/approve`.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApproveToolRequest {
    pub session_id: Option<String>,
    pub approval_id: Option<String>,
    #[serde(default = "default_approved")]
    pub approved: bool,
}

fn default_approved() -> bool {
    true
}

/// Decisão de aprovação registrada.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApprovalOutcome {
    pub tool: String,
    pub approval_id: Option<String>,
    pub session_id: Option<String>,
    pub approved: bool,
}

/// Resposta de `GET /approvals`.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingApprovalsResponse {
    pub approvals: Vec<PendingApproval>,
}

/// Pergunta publicada pelo agente, aguardando resposta.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingQuestion {
    /// Identidade da pergunta, usada em `POST /questions/:id/answer`.
    pub id: String,
    /// Sessão que pediu a pergunta.
    pub session_id: String,
    /// Perguntas a responder.
    pub questions: Vec<QuestionSummary>,
}

/// Resumo de uma pergunta feita ao usuário.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuestionSummary {
    pub id: String,
    pub question: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub header: Option<String>,
    #[serde(default)]
    pub options: Vec<String>,
    #[serde(default)]
    pub multi_select: bool,
}

/// Resposta de `GET /questions`.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingQuestionsResponse {
    pub questions: Vec<PendingQuestion>,
}

/// Corpo aceito por `POST /questions/:id/answer`.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AnswerQuestionRequest {
    /// Uma resposta por pergunta, no formato `[{id, selected, custom}]`.
    #[serde(default)]
    pub answers: Vec<QuestionAnswer>,
}

/// Resposta de uma pergunta feita ao usuário.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuestionAnswer {
    pub id: String,
    #[serde(default)]
    pub selected: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom: Option<String>,
}

/// Resposta de `POST /sessions/:id/messages`.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SendMessageResponse {
    pub accepted: bool,
    pub message_id: String,
}

/// Situação de uma tarefa agendada exposta para a UI nativa.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ScheduleStatus {
    /// Habilitada, com próxima ocorrência conhecida.
    Active,
    /// Pausada pelo usuário.
    Paused,
    /// Encerrada, sem nova ocorrência.
    Ended,
}

/// Família da regra de recorrência exposta para a UI nativa.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScheduleRuleKind {
    /// Execução única em um instante absoluto (UTC).
    At,
    /// Execução única depois de um atraso, contado da criação.
    After,
    /// Execução recorrente de intervalo fixo.
    Every,
    /// Execução recorrente por cron simplificado (UTC).
    Cron,
}

/// Regra de recorrência de uma tarefa agendada.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScheduleRule {
    /// Família da regra.
    pub kind: ScheduleRuleKind,
    /// Instante da execução, para a regra `at`, em RFC 3339 (UTC).
    pub at: Option<String>,
    /// Atraso até a execução, para a regra `after`.
    pub after_seconds: Option<u64>,
    /// Intervalo entre execuções, para a regra `every`.
    pub every_seconds: Option<u64>,
    /// Expressão cron, para a regra `cron`.
    pub expression: Option<String>,
}

/// Tarefa agendada exposta para a UI nativa.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScheduleItem {
    /// Identificador da tarefa.
    pub id: String,
    /// Nome da tarefa.
    pub title: String,
    /// Instrução entregue ao agente a cada ocorrência.
    pub prompt: String,
    /// Situação da tarefa.
    pub status: ScheduleStatus,
    /// Regra de recorrência.
    pub rule: ScheduleRule,
    /// Próxima ocorrência, quando houver, em RFC 3339 (UTC).
    pub scheduled_at: Option<String>,
    /// Instante de criação, quando conhecido, em RFC 3339 (UTC).
    pub created_at: Option<String>,
    /// Sessão que criou a tarefa, quando conhecida.
    pub session_id: Option<String>,
}

/// Resposta de `GET /schedules`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SchedulesResponse {
    /// Tarefas agendadas.
    pub schedules: Vec<ScheduleItem>,
    /// Quantidade total de tarefas agendadas.
    pub total: usize,
}

/// Arquivo declarado como entregável final.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeliverableItem {
    /// Caminho absoluto do arquivo entregue.
    pub path: String,
    /// Descrição opcional fornecida pelo agente.
    pub description: Option<String>,
}

/// Resposta de `GET /deliverables`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeliverablesResponse {
    /// Arquivos entregues.
    pub deliverables: Vec<DeliverableItem>,
}

/// Resposta de `GET /models`.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelsResponse {
    pub models: Vec<ModelInfo>,
}

/// Versão do contrato HTTP/SSE exposto pelo host local.
pub const HOST_PROTOCOL_VERSION: u32 = 1;

/// Resposta de `GET /health`.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HealthResponse {
    pub status: String,
    pub version: String,
}

/// Identidade e versão do processo do host local (`GET /host/identity`).
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostIdentity {
    pub instance_id: String,
    pub protocol_version: u32,
    pub app_version: String,
    pub pid: u32,
    pub started_at: String,
}

/// Timestamp RFC 3339 em milissegundos, usado em todas as projeções.
pub(crate) fn now_timestamp() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}
