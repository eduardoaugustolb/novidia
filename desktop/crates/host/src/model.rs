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
    #[serde(default)]
    pub pinned: bool,
    #[serde(default)]
    pub archived: bool,
    pub created_at: String,
    pub updated_at: String,
    pub message_count: usize,
}

/// Bloco estruturado de uma mensagem persistida na sessão.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum MessageBlock {
    Text {
        text: String,
    },
    Reasoning {
        text: String,
    },
    ToolCall {
        call_id: String,
        name: String,
        arguments: Value,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        summary: Option<ToolSummary>,
    },
    ToolResult {
        call_id: String,
        content: String,
        #[serde(default)]
        is_error: bool,
    },
}

/// Mensagem persistida na sessão.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Message {
    pub id: String,
    pub role: String,
    pub text: String,
    pub created_at: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub blocks: Vec<MessageBlock>,
}

/// Resumo em linguagem natural de uma chamada de ferramenta.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolSummary {
    pub human_title: String,
    pub human_description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
    /// `"read" | "edit" | "command" | "destructive"`
    pub risk_level: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diff_stats: Option<(usize, usize)>,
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub human_title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub human_description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub risk_level: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diff_stats: Option<(usize, usize)>,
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
    pub plan_mode: bool,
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

/// Corpo aceito por `PATCH /sessions/:id`.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateSessionRequest {
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub workspace: Option<String>,
    #[serde(default)]
    pub pinned: Option<bool>,
    #[serde(default)]
    pub archived: Option<bool>,
}

/// Modo global de aprovação de ferramentas.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalMode {
    #[default]
    Normal,
    AcceptEdits,
    Yolo,
}

/// Corpo aceito por `POST /approval-mode`.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SetApprovalModeRequest {
    pub mode: ApprovalMode,
}

/// Resposta de `GET /approval-mode` e `POST /approval-mode`.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApprovalModeResponse {
    pub mode: ApprovalMode,
}

/// Decisão explícita de aprovação enviada em `POST /approvals/{id}`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalDecisionInput {
    Approve,
    AllowSession,
    Deny,
}

/// Corpo aceito por `POST /sessions/:id/messages`.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SendMessageRequest {
    pub text: String,
    pub model: Option<String>,
    #[serde(default)]
    pub plan_mode: bool,
    #[serde(default)]
    pub attachments: Vec<AttachmentInput>,
}

/// Corpo aceito por `POST /tools/:name/approve` e `POST /approvals/:id`.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApproveToolRequest {
    pub session_id: Option<String>,
    pub approval_id: Option<String>,
    #[serde(default = "default_approved")]
    pub approved: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decision: Option<ApprovalDecisionInput>,
}

impl ApproveToolRequest {
    /// Whether the request approves execution (`Approve`, `AllowSession`, or legacy `approved: true`).
    pub fn effective_approved(&self) -> bool {
        match self.decision {
            Some(ApprovalDecisionInput::Approve | ApprovalDecisionInput::AllowSession) => true,
            Some(ApprovalDecisionInput::Deny) => false,
            None => self.approved,
        }
    }

    /// Whether the request grants a session-scoped allow rule.
    pub fn allows_session(&self) -> bool {
        matches!(self.decision, Some(ApprovalDecisionInput::AllowSession))
    }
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decision: Option<ApprovalDecisionInput>,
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

/// Corpo aceito por `POST /sessions/:id/continue` (reenvio de turno interrompido).
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContinueSessionRequest {
    pub model: Option<String>,
    #[serde(default)]
    pub plan_mode: bool,
}

/// Resposta de `POST /sessions/:id/continue`.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContinueSessionResponse {
    pub accepted: bool,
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

/// Corpo de `POST /schedules` para criar uma nova tarefa agendada.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateScheduleInput {
    /// Nome opcional da tarefa (derivado do prompt se omitido).
    pub title: Option<String>,
    /// Instrução entregue ao agente a cada ocorrência.
    pub prompt: String,
    /// Regra de recorrência.
    pub rule: ScheduleRule,
    /// Sessão de origem, quando conhecida.
    pub session_id: Option<String>,
}

/// Corpo de `POST /schedules/{id}/toggle` para pausar ou retomar uma tarefa.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToggleScheduleInput {
    /// `true` para pausar; `false` para retomar.
    pub paused: bool,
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

/// Diff de arquivo registrado durante um turno.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileDiffEntry {
    pub path: String,
    pub operation: String,
    pub added: usize,
    pub removed: usize,
    pub patch: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub call_id: Option<String>,
    pub created_at: String,
}

/// Resposta de `GET /sessions/{id}/diffs`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionDiffsResponse {
    pub session_id: String,
    pub diffs: Vec<FileDiffEntry>,
    pub total_added: usize,
    pub total_removed: usize,
}

/// Corpo aceito por `POST /sessions/{id}/btw`.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BtwRequest {
    pub question: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
}

/// Resposta de `POST /sessions/{id}/btw`.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BtwResponse {
    pub answer: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
}

/// Evento global do host transportado por `GET /events`.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostEvent {
    pub id: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    #[serde(rename = "type")]
    pub kind: String,
    pub data: Value,
    pub created_at: String,
}

/// Calcula uma contagem simples de linhas adicionadas e removidas entre dois textos.
pub fn compute_diff_stats(old_text: &str, new_text: &str) -> (usize, usize) {
    let old_lines: Vec<&str> = old_text.lines().collect();
    let new_lines: Vec<&str> = new_text.lines().collect();
    let mut prefix = 0usize;
    while prefix < old_lines.len()
        && prefix < new_lines.len()
        && old_lines[prefix] == new_lines[prefix]
    {
        prefix += 1;
    }
    let mut suffix = 0usize;
    while prefix + suffix < old_lines.len()
        && prefix + suffix < new_lines.len()
        && old_lines[old_lines.len() - 1 - suffix] == new_lines[new_lines.len() - 1 - suffix]
    {
        suffix += 1;
    }
    let removed = old_lines.len().saturating_sub(prefix + suffix);
    let added = new_lines.len().saturating_sub(prefix + suffix);
    (added, removed)
}

/// Formata um resumo legível em linguagem natural para qualquer chamada de ferramenta.
pub fn format_tool_natural_summary(tool_name: &str, args: &Value) -> ToolSummary {
    let target = extract_target(tool_name, args);
    let short_target = target.as_deref().map(compact_target).unwrap_or_default();

    match tool_name {
        "run_command" | "bash" | "shell" => {
            let cmd = args
                .get("command")
                .and_then(Value::as_str)
                .map(str::trim)
                .unwrap_or("");
            let desc = args
                .get("description")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|d| !d.is_empty());
            let human_title = if let Some(desc) = desc {
                truncate_str(desc, 60)
            } else if !cmd.is_empty() {
                format!("Run `{}`", truncate_str(first_line(cmd), 48))
            } else {
                "Run shell command".to_owned()
            };
            let human_description = if !cmd.is_empty() {
                format!(
                    "Execute shell command: {}",
                    truncate_str(first_line(cmd), 140)
                )
            } else {
                "Execute a shell command in the workspace".to_owned()
            };
            ToolSummary {
                human_title,
                human_description,
                target,
                risk_level: "command".to_owned(),
                diff_stats: None,
            }
        }
        "edit_file" | "edit" => {
            let old = args.get("old_string").and_then(Value::as_str).unwrap_or("");
            let new = args.get("new_string").and_then(Value::as_str).unwrap_or("");
            let stats = (!old.is_empty() || !new.is_empty()).then(|| compute_diff_stats(old, new));
            let human_title = if short_target.is_empty() {
                "Edit file".to_owned()
            } else {
                format!("Edit {short_target}")
            };
            let human_description = match (target.as_deref(), stats) {
                (Some(path), Some((added, removed))) => {
                    format!("Modify {path} (+{added} -{removed} lines)")
                }
                (Some(path), None) => format!("Modify {path}"),
                (None, _) => "Modify file contents".to_owned(),
            };
            ToolSummary {
                human_title,
                human_description,
                target,
                risk_level: "edit".to_owned(),
                diff_stats: stats,
            }
        }
        "write_file" | "write" => {
            let lines = args
                .get("content")
                .and_then(Value::as_str)
                .map(|c| c.lines().count())
                .unwrap_or(0);
            let stats = (lines > 0).then_some((lines, 0));
            let human_title = if short_target.is_empty() {
                "Write file".to_owned()
            } else {
                format!("Write {short_target}")
            };
            let human_description = match target.as_deref() {
                Some(path) if lines > 0 => format!("Write {lines} lines to {path}"),
                Some(path) => format!("Write file {path}"),
                None => "Write file contents".to_owned(),
            };
            ToolSummary {
                human_title,
                human_description,
                target,
                risk_level: "edit".to_owned(),
                diff_stats: stats,
            }
        }
        "delete_file" | "delete" => {
            let human_title = if short_target.is_empty() {
                "Delete file".to_owned()
            } else {
                format!("Delete {short_target}")
            };
            let human_description = match target.as_deref() {
                Some(path) => format!("Permanently delete {path}"),
                None => "Permanently delete file".to_owned(),
            };
            ToolSummary {
                human_title,
                human_description,
                target,
                risk_level: "destructive".to_owned(),
                diff_stats: None,
            }
        }
        "create_directory" | "mkdir" => {
            let human_title = if short_target.is_empty() {
                "Create directory".to_owned()
            } else {
                format!("Create directory {short_target}")
            };
            let human_description = match target.as_deref() {
                Some(path) => format!("Create directory {path}"),
                None => "Create directory in workspace".to_owned(),
            };
            ToolSummary {
                human_title,
                human_description,
                target,
                risk_level: "edit".to_owned(),
                diff_stats: None,
            }
        }
        "move_file" | "move" => {
            let src = args.get("source").and_then(Value::as_str).unwrap_or("");
            let dst = args
                .get("destination")
                .and_then(Value::as_str)
                .unwrap_or("");
            let human_title = if !dst.is_empty() {
                format!("Move to {}", compact_target(dst))
            } else {
                "Move file".to_owned()
            };
            let human_description = if !src.is_empty() && !dst.is_empty() {
                format!("Move {src} -> {dst}")
            } else {
                "Move or rename path".to_owned()
            };
            ToolSummary {
                human_title,
                human_description,
                target,
                risk_level: "edit".to_owned(),
                diff_stats: None,
            }
        }
        "read_file" | "read" => {
            let human_title = if short_target.is_empty() {
                "Read file".to_owned()
            } else {
                format!("Read {short_target}")
            };
            let human_description = match target.as_deref() {
                Some(path) => format!("Read contents of {path}"),
                None => "Read file contents".to_owned(),
            };
            ToolSummary {
                human_title,
                human_description,
                target,
                risk_level: "read".to_owned(),
                diff_stats: None,
            }
        }
        "list_directory" | "list" => {
            let human_title = if short_target.is_empty() {
                "List directory".to_owned()
            } else {
                format!("List {short_target}")
            };
            let human_description = match target.as_deref() {
                Some(path) => format!("List entries in {path}"),
                None => "List workspace directory entries".to_owned(),
            };
            ToolSummary {
                human_title,
                human_description,
                target,
                risk_level: "read".to_owned(),
                diff_stats: None,
            }
        }
        "search" | "grep" | "glob" | "find_files" | "search_files" => {
            let pattern = args.get("pattern").and_then(Value::as_str).unwrap_or("");
            let human_title = if pattern.is_empty() {
                format!("Search ({tool_name})")
            } else {
                format!("Search `{}`", truncate_str(pattern, 36))
            };
            let human_description = if !pattern.is_empty() {
                format!(
                    "Search workspace for pattern `{}`",
                    truncate_str(pattern, 80)
                )
            } else {
                "Search workspace files".to_owned()
            };
            ToolSummary {
                human_title,
                human_description,
                target,
                risk_level: "read".to_owned(),
                diff_stats: None,
            }
        }
        _ => {
            let op = args.get("operation").and_then(Value::as_str);
            let destructive = args
                .get("destructive")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let risk_level = if op == Some("delete") || destructive {
                "destructive"
            } else if op == Some("command") {
                "command"
            } else if matches!(op, Some("write" | "edit" | "create_directory" | "move")) {
                "edit"
            } else {
                "read"
            };
            let human_title = if short_target.is_empty() {
                format!("Run {tool_name}")
            } else {
                format!("{tool_name}: {short_target}")
            };
            let human_description = match target.as_deref() {
                Some(t) => format!("Invoke {tool_name} on {t}"),
                None => format!("Invoke tool {tool_name}"),
            };
            ToolSummary {
                human_title,
                human_description,
                target,
                risk_level: risk_level.to_owned(),
                diff_stats: None,
            }
        }
    }
}

fn extract_target(tool_name: &str, args: &Value) -> Option<String> {
    if matches!(tool_name, "run_command" | "bash" | "shell") {
        return args
            .get("command")
            .and_then(Value::as_str)
            .map(|cmd| truncate_str(first_line(cmd.trim()), 120));
    }
    for key in [
        "file_path",
        "path",
        "destination",
        "source",
        "pattern",
        "workdir",
        "url",
    ] {
        if let Some(value) = args.get(key).and_then(Value::as_str)
            && !value.trim().is_empty()
        {
            return Some(value.trim().to_owned());
        }
    }
    None
}

fn compact_target(target: &str) -> String {
    let trimmed = target.trim();
    if trimmed == "." {
        return ".".to_owned();
    }
    std::path::Path::new(trimmed)
        .file_name()
        .and_then(|name| name.to_str())
        .map(|s| truncate_str(s, 48))
        .unwrap_or_else(|| truncate_str(trimmed, 48))
}

fn first_line(text: &str) -> &str {
    text.lines().next().unwrap_or(text)
}

fn truncate_str(text: &str, max_chars: usize) -> String {
    let mut chars = text.chars();
    let collected: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{collected}…")
    } else {
        collected
    }
}

/// Timestamp RFC 3339 em milissegundos, usado em todas as projeções.
pub(crate) fn now_timestamp() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}
