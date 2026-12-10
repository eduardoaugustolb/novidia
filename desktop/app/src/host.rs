use std::io::{BufRead, BufReader};
use std::sync::{Arc, RwLock};
use std::time::Duration;

use novidia_host::{
    ApprovalDecisionInput, ApprovalMode, ApprovalModeResponse, ApprovalOutcome, BtwRequest,
    BtwResponse, CREDENTIAL_HEADER, HostIdentity, MessageBlock, SessionDetail, SessionDiffsResponse,
    UpdateSessionRequest,
};
use serde::Deserialize;
use serde_json::Value;

use crate::api::models;

/// Cliente do host local do harness (o processo `novidia serve`, `/api/*` do hub unificado ou `--internal-host`).
#[derive(Clone)]
pub struct HostClient {
    endpoint: Arc<RwLock<Endpoint>>,
    http: reqwest::blocking::Client,
    stream_http: reqwest::blocking::Client,
}

#[derive(Debug, Clone, Default)]
pub struct HostSession {
    pub id: String,
    pub title: String,
    pub model: String,
    pub status: String,
    pub updated_at: String,
    pub workspace: Option<String>,
    pub pinned: bool,
    pub archived: bool,
}

#[derive(Debug, Clone, Default)]
pub struct HostMessage {
    pub id: String,
    pub role: String,
    pub text: String,
    pub created_at: String,
    pub blocks: Vec<MessageBlock>,
}

/// Aprovação de tool pendente.
#[derive(Debug, Clone, Default)]
pub struct HostApproval {
    pub id: String,
    pub tool: String,
    pub arguments: String,
    pub session_id: Option<String>,
    pub human_title: Option<String>,
    pub human_description: Option<String>,
    pub target: Option<String>,
    pub risk_level: Option<String>,
    pub diff_stats: Option<(usize, usize)>,
    pub created_at: Option<String>,
}

/// Evento recebido do stream SSE de uma sessão do host.
#[derive(Debug, Clone, PartialEq)]
pub struct HostEvent {
    pub id: u64,
    pub kind: String,
    pub data: Value,
}

/// Evento recebido do stream SSE global (`/api/events` ou `/events`).
#[derive(Debug, Clone, PartialEq)]
pub struct GlobalSseEvent {
    pub id: String,
    pub kind: String,
    pub session_id: Option<String>,
    pub data: Value,
    pub at: Option<String>,
}

/// Acumulador de frames SSE multi-linha (`id:`, `event:`, `data:` + linha em branco).
#[derive(Debug, Default)]
pub struct SseFrameAccumulator {
    event_id: String,
    event_type: String,
    data_lines: Vec<String>,
}

impl SseFrameAccumulator {
    pub fn push_line(&mut self, raw_line: &str) -> Option<GlobalSseEvent> {
        let line = raw_line.trim_end_matches(['\r', '\n']);
        if line.is_empty() {
            return self.flush();
        }
        if line.starts_with(':') {
            return None;
        }
        if let Some(rest) = line.strip_prefix("id:") {
            self.event_id = rest.trim().to_string();
        } else if let Some(rest) = line.strip_prefix("event:") {
            self.event_type = rest.trim().to_string();
        } else if let Some(rest) = line.strip_prefix("data:") {
            self.data_lines.push(rest.trim_start().to_string());
        }
        None
    }

    pub fn flush(&mut self) -> Option<GlobalSseEvent> {
        if self.data_lines.is_empty() && self.event_type.is_empty() {
            self.event_id.clear();
            return None;
        }
        let raw_data = self.data_lines.join("\n");
        let parsed: Value = if raw_data.is_empty() {
            Value::Null
        } else {
            serde_json::from_str(&raw_data).unwrap_or(Value::String(raw_data))
        };

        let id = if !self.event_id.is_empty() {
            std::mem::take(&mut self.event_id)
        } else {
            parsed
                .get("id")
                .and_then(|v| {
                    v.as_str()
                        .map(str::to_owned)
                        .or_else(|| v.as_u64().map(|n| n.to_string()))
                })
                .unwrap_or_default()
        };

        let frame_type = std::mem::take(&mut self.event_type);
        let kind = if !frame_type.is_empty() {
            frame_type
        } else {
            parsed
                .get("type")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string()
        };

        let data = if parsed.is_object() && parsed.get("data").is_some() {
            parsed.get("data").cloned().unwrap_or(Value::Null)
        } else {
            parsed.clone()
        };

        let session_id = parsed
            .get("sessionId")
            .or_else(|| parsed.get("session_id"))
            .and_then(Value::as_str)
            .map(str::to_owned)
            .or_else(|| {
                data.get("sessionId")
                    .or_else(|| data.get("session_id"))
                    .and_then(Value::as_str)
                    .map(str::to_owned)
            })
            .or_else(|| {
                data.get("session")
                    .and_then(|s| s.get("id"))
                    .and_then(Value::as_str)
                    .map(str::to_owned)
            });

        let at = parsed
            .get("at")
            .or_else(|| parsed.get("createdAt"))
            .and_then(Value::as_str)
            .map(str::to_owned);

        self.data_lines.clear();
        if kind.is_empty() {
            None
        } else {
            Some(GlobalSseEvent {
                id,
                kind,
                session_id,
                data,
                at,
            })
        }
    }
}

/// Faz o parse de uma linha `data: {...}` do stream SSE do host.
pub fn parse_sse_data_line(line: &str) -> Option<HostEvent> {
    let trimmed = line.trim_end();
    let payload = trimmed.strip_prefix("data:")?;
    let value = serde_json::from_str::<Value>(payload.trim()).ok()?;
    let id = value.get("id").and_then(Value::as_u64).unwrap_or(0);
    let kind = value
        .get("type")
        .and_then(|value| value.as_str())
        .unwrap_or("")
        .to_string();
    let data = value.get("data").cloned().unwrap_or(Value::Null);
    Some(HostEvent { id, kind, data })
}

/// Entrada de arquivo ou diretório retornada por `GET /workspace/files`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceEntry {
    pub name: String,
    pub path: String,
    pub kind: String,
    pub size: u64,
    #[serde(rename = "modified_ms")]
    pub modified_ms: u64,
}

/// Listagem de diretório retornada por `GET /workspace/files`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceListing {
    pub path: String,
    pub depth: usize,
    pub entries: Vec<WorkspaceEntry>,
}

/// Conteúdo de arquivo retornado por `GET /workspace/file`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceFile {
    pub path: String,
    pub content: String,
    pub encoding: String,
    pub truncated: bool,
    pub size: u64,
}

/// Ocorrência de busca textual retornada por `GET /workspace/search`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceMatch {
    pub path: String,
    pub line: usize,
    pub column: usize,
    pub text: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct WorkspaceSearchResponse {
    matches: Vec<WorkspaceMatch>,
}

/// Codifica um componente de query string em percent-encoding UTF-8 seguro.
pub fn encode_query_component(input: &str) -> String {
    let mut encoded = String::with_capacity(input.len());
    for byte in input.as_bytes() {
        let keep = matches!(
            *byte,
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~'
        );
        if keep {
            encoded.push(*byte as char);
        } else {
            encoded.push('%');
            encoded.push_str(&format!("{:02X}", byte));
        }
    }
    encoded
}

fn parse_host_session(item: &Value) -> HostSession {
    let status = item
        .get("state")
        .or_else(|| item.get("status"))
        .and_then(Value::as_str)
        .unwrap_or("idle")
        .to_string();
    let updated_at = item
        .get("updatedAt")
        .or_else(|| item.get("updated_at"))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    HostSession {
        id: item
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
        title: item
            .get("title")
            .and_then(Value::as_str)
            .unwrap_or("Sessão sem título")
            .to_string(),
        model: item
            .get("model")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
        status,
        updated_at,
        workspace: item
            .get("workspace")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(str::to_owned),
        pinned: item.get("pinned").and_then(Value::as_bool).unwrap_or(false),
        archived: item
            .get("archived")
            .and_then(Value::as_bool)
            .unwrap_or(false),
    }
}

pub fn approval_from_pending(pending: novidia_host::PendingApproval) -> HostApproval {
    HostApproval {
        id: pending.id,
        tool: pending.tool,
        arguments: pending.arguments.to_string(),
        session_id: pending.session_id,
        human_title: pending.human_title,
        human_description: pending.human_description,
        target: pending.target,
        risk_level: pending.risk_level,
        diff_stats: pending.diff_stats,
        created_at: Some(pending.created_at),
    }
}

fn parse_host_approval(approval: &Value) -> HostApproval {
    let diff_stats = approval
        .get("diffStats")
        .or_else(|| approval.get("diff_stats"))
        .and_then(|v| serde_json::from_value::<(usize, usize)>(v.clone()).ok());
    HostApproval {
        id: approval
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
        tool: approval
            .get("tool")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
        arguments: approval
            .get("arguments")
            .map(|value| value.to_string())
            .unwrap_or_default(),
        session_id: approval
            .get("sessionId")
            .or_else(|| approval.get("session_id"))
            .and_then(Value::as_str)
            .map(str::to_owned),
        human_title: approval
            .get("humanTitle")
            .or_else(|| approval.get("human_title"))
            .and_then(Value::as_str)
            .map(str::to_owned),
        human_description: approval
            .get("humanDescription")
            .or_else(|| approval.get("human_description"))
            .and_then(Value::as_str)
            .map(str::to_owned),
        target: approval
            .get("target")
            .and_then(Value::as_str)
            .map(str::to_owned),
        risk_level: approval
            .get("riskLevel")
            .or_else(|| approval.get("risk_level"))
            .and_then(Value::as_str)
            .map(str::to_owned),
        diff_stats,
        created_at: approval
            .get("createdAt")
            .or_else(|| approval.get("created_at"))
            .and_then(Value::as_str)
            .map(str::to_owned),
    }
}

impl HostClient {
    pub fn new(base: impl Into<String>) -> Self {
        let mut endpoint = discover_endpoint();
        let base = base.into();
        if !base.is_empty() {
            endpoint.base = base;
        }
        Self::from_endpoint(endpoint)
    }

    pub fn from_endpoint(endpoint: Endpoint) -> Self {
        let http = reqwest::blocking::Client::builder()
            .connect_timeout(Duration::from_secs(2))
            .timeout(Duration::from_secs(10))
            .pool_max_idle_per_host(8)
            .pool_idle_timeout(Duration::from_secs(60))
            .tcp_nodelay(true)
            .build()
            .expect("falha ao criar o cliente HTTP do host");
        let stream_http = reqwest::blocking::Client::builder()
            .connect_timeout(Duration::from_secs(5))
            .tcp_nodelay(true)
            .build()
            .expect("falha ao criar o cliente SSE do host");
        Self {
            endpoint: Arc::new(RwLock::new(endpoint)),
            http,
            stream_http,
        }
    }

    pub fn endpoint(&self) -> Endpoint {
        self.endpoint
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    pub fn update_endpoint(&self, endpoint: Endpoint) {
        let mut guard = self
            .endpoint
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *guard = endpoint;
    }

    pub fn base(&self) -> String {
        self.endpoint().base
    }

    fn request(
        &self,
        method: reqwest::Method,
        path: &str,
        body: Option<Value>,
    ) -> Result<Value, String> {
        let endpoint = self.endpoint();
        let url = format!("{}{}", endpoint.base.trim_end_matches('/'), path);
        let mut request = self.http.request(method, &url);
        if let Some(token) = &endpoint.token {
            request = request
                .header(CREDENTIAL_HEADER, token)
                .header("authorization", format!("Bearer {}", token));
        }
        if let Some(body) = body {
            request = request
                .header("content-type", "application/json")
                .body(serde_json::to_vec(&body).map_err(|error| error.to_string())?);
        }
        let response = request.send().map_err(|error| error.to_string())?;
        let status = response.status();
        let payload = response.json::<Value>().unwrap_or(Value::Null);
        if !status.is_success() {
            let message = payload
                .get("error")
                .and_then(|error| error.get("message"))
                .and_then(|message| message.as_str())
                .unwrap_or("falha na comunicação com o host");
            return Err(message.to_string());
        }
        Ok(payload)
    }

    pub fn health(&self) -> Result<(), String> {
        self.request(reqwest::Method::GET, "/health", None)
            .map(|_| ())
    }

    pub fn identity(&self) -> Result<HostIdentity, String> {
        let payload = self.request(reqwest::Method::GET, "/host/identity", None)?;
        serde_json::from_value(payload).map_err(|error| error.to_string())
    }

    pub fn shutdown(&self) -> Result<(), String> {
        self.request(reqwest::Method::POST, "/host/shutdown", None)
            .map(|_| ())
    }

    pub fn sessions(&self) -> Result<Vec<HostSession>, String> {
        let payload = self.request(reqwest::Method::GET, "/sessions", None)?;
        let items = payload
            .get("sessions")
            .and_then(|value| value.as_array())
            .cloned()
            .unwrap_or_default();
        Ok(items.iter().map(parse_host_session).collect())
    }

    pub fn session_detail(&self, session: &str) -> Result<SessionDetail, String> {
        let payload = self.request(
            reqwest::Method::GET,
            &format!("/sessions/{}", encode_query_component(session)),
            None,
        )?;
        serde_json::from_value(payload).map_err(|error| error.to_string())
    }

    pub fn messages(&self, session: &str) -> Result<Vec<HostMessage>, String> {
        let payload = self.request(
            reqwest::Method::GET,
            &format!("/sessions/{}", encode_query_component(session)),
            None,
        )?;
        if let Ok(detail) = serde_json::from_value::<SessionDetail>(payload.clone()) {
            return Ok(detail
                .messages
                .into_iter()
                .map(|m| HostMessage {
                    id: m.id,
                    role: m.role,
                    text: m.text,
                    created_at: m.created_at,
                    blocks: m.blocks,
                })
                .collect());
        }
        let items = payload
            .get("messages")
            .and_then(|value| value.as_array())
            .cloned()
            .unwrap_or_default();
        Ok(items
            .into_iter()
            .map(|item| HostMessage {
                id: item
                    .get("id")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
                role: item
                    .get("role")
                    .and_then(Value::as_str)
                    .unwrap_or("assistant")
                    .to_string(),
                text: item
                    .get("text")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
                created_at: item
                    .get("createdAt")
                    .or_else(|| item.get("created_at"))
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
                blocks: item
                    .get("blocks")
                    .and_then(|v| serde_json::from_value::<Vec<MessageBlock>>(v.clone()).ok())
                    .unwrap_or_default(),
            })
            .collect())
    }

    pub fn send_message(
        &self,
        session: &str,
        text: &str,
        model: Option<&str>,
        plan_mode: bool,
        attachments: Vec<novidia_host::AttachmentInput>,
    ) -> Result<(), String> {
        let mut body = serde_json::Map::new();
        body.insert(
            "text".to_string(),
            serde_json::Value::String(text.to_string()),
        );
        body.insert("planMode".to_string(), serde_json::Value::Bool(plan_mode));
        if !attachments.is_empty() {
            body.insert(
                "attachments".to_string(),
                serde_json::to_value(attachments).map_err(|error| error.to_string())?,
            );
        }
        if let Some(model) = model {
            body.insert(
                "model".to_string(),
                serde_json::Value::String(model.to_string()),
            );
        }
        self.request(
            reqwest::Method::POST,
            &format!("/sessions/{}/messages", encode_query_component(session)),
            Some(serde_json::Value::Object(body)),
        )
        .map(|_| ())
    }

    /// Cria uma sessão no host.
    pub fn create_session(
        &self,
        title: Option<&str>,
        model: Option<&str>,
        workspace: Option<&str>,
    ) -> Result<HostSession, String> {
        let mut body = serde_json::Map::new();
        if let Some(title) = title {
            body.insert("title".into(), Value::String(title.to_string()));
        }
        if let Some(model) = model {
            body.insert("model".into(), Value::String(model.to_string()));
        }
        if let Some(workspace) = workspace.map(str::trim).filter(|w| !w.is_empty()) {
            body.insert("workspace".into(), Value::String(workspace.to_string()));
        }
        let payload = self.request(
            reqwest::Method::POST,
            "/sessions",
            Some(Value::Object(body)),
        )?;
        Ok(parse_host_session(&payload))
    }

    /// Atualiza título, workspace, pin ou archive da sessão (`PATCH /sessions/{id}`).
    pub fn update_session(
        &self,
        session: &str,
        patch: &UpdateSessionRequest,
    ) -> Result<HostSession, String> {
        let body = serde_json::to_value(patch).map_err(|error| error.to_string())?;
        let payload = self.request(
            reqwest::Method::PATCH,
            &format!("/sessions/{}", encode_query_component(session)),
            Some(body),
        )?;
        Ok(parse_host_session(&payload))
    }

    /// Remove uma sessão (`DELETE /sessions/{id}`).
    pub fn delete_session(&self, session: &str) -> Result<(), String> {
        self.request(
            reqwest::Method::DELETE,
            &format!("/sessions/{}", encode_query_component(session)),
            None,
        )
        .map(|_| ())
    }

    /// Lista os diffs registrados na sessão (`GET /sessions/{id}/diffs`).
    pub fn session_diffs(&self, session: &str) -> Result<SessionDiffsResponse, String> {
        let payload = self.request(
            reqwest::Method::GET,
            &format!("/sessions/{}/diffs", encode_query_component(session)),
            None,
        )?;
        serde_json::from_value(payload).map_err(|error| error.to_string())
    }

    /// Envia uma pergunta lateral `/btw` sem poluir o histórico principal (`POST /sessions/{id}/btw`).
    pub fn btw(
        &self,
        session: &str,
        question: &str,
        model: Option<&str>,
    ) -> Result<BtwResponse, String> {
        let body = serde_json::to_value(BtwRequest {
            question: question.to_string(),
            model: model.map(str::to_owned),
        })
        .map_err(|error| error.to_string())?;
        let payload = self.request(
            reqwest::Method::POST,
            &format!("/sessions/{}/btw", encode_query_component(session)),
            Some(body),
        )?;
        serde_json::from_value(payload).map_err(|error| error.to_string())
    }

    /// Consulta o modo global de aprovação (`GET /approval-mode`).
    pub fn approval_mode(&self) -> Result<ApprovalMode, String> {
        let payload = self.request(reqwest::Method::GET, "/approval-mode", None)?;
        let resp: ApprovalModeResponse =
            serde_json::from_value(payload).map_err(|error| error.to_string())?;
        Ok(resp.mode)
    }

    /// Altera o modo global de aprovação (`POST /approval-mode`).
    pub fn set_approval_mode(&self, mode: ApprovalMode) -> Result<ApprovalMode, String> {
        let payload = self.request(
            reqwest::Method::POST,
            "/approval-mode",
            Some(serde_json::json!({ "mode": mode })),
        )?;
        let resp: ApprovalModeResponse =
            serde_json::from_value(payload).map_err(|error| error.to_string())?;
        Ok(resp.mode)
    }

    /// Resolve uma aprovação explícita por ID (`POST /approvals/{id}`) com decisão.
    pub fn approve_decision(
        &self,
        approval_id: &str,
        decision: ApprovalDecisionInput,
        session_id: Option<&str>,
    ) -> Result<ApprovalOutcome, String> {
        let approved = matches!(
            decision,
            ApprovalDecisionInput::Approve | ApprovalDecisionInput::AllowSession
        );
        let mut body = serde_json::Map::new();
        body.insert("approvalId".into(), Value::String(approval_id.to_string()));
        body.insert("approved".into(), Value::Bool(approved));
        body.insert(
            "decision".into(),
            serde_json::to_value(decision).map_err(|e| e.to_string())?,
        );
        if let Some(session) = session_id {
            body.insert("sessionId".into(), Value::String(session.to_string()));
        }
        let payload = self.request(
            reqwest::Method::POST,
            &format!("/approvals/{}", encode_query_component(approval_id)),
            Some(Value::Object(body)),
        )?;
        serde_json::from_value(payload).map_err(|error| error.to_string())
    }

    /// Aprovação de tool pendente na sessão.
    pub fn pending_approval(&self, session: &str) -> Result<Option<HostApproval>, String> {
        let payload = self.request(
            reqwest::Method::GET,
            &format!("/sessions/{}", encode_query_component(session)),
            None,
        )?;
        let Some(approval) = payload.get("pendingApproval") else {
            return Ok(None);
        };
        if approval.is_null() {
            return Ok(None);
        }
        Ok(Some(parse_host_approval(approval)))
    }

    /// Resolve uma aprovação de tool (compatibilidade legada).
    pub fn approve_tool(
        &self,
        tool: &str,
        session: Option<&str>,
        approval: Option<&str>,
        approved: bool,
    ) -> Result<(), String> {
        let mut body = serde_json::Map::new();
        if let Some(session) = session {
            body.insert("sessionId".into(), Value::String(session.to_string()));
        }
        if let Some(approval) = approval {
            body.insert("approvalId".into(), Value::String(approval.to_string()));
        }
        body.insert("approved".into(), Value::Bool(approved));
        self.request(
            reqwest::Method::POST,
            &format!("/tools/{}/approve", encode_query_component(tool)),
            Some(Value::Object(body)),
        )
        .map(|_| ())
    }

    pub fn cancel(&self, session: &str) -> Result<(), String> {
        self.request(
            reqwest::Method::POST,
            &format!("/sessions/{}/cancel", encode_query_component(session)),
            None,
        )
        .map(|_| ())
    }

    pub fn models(&self) -> Result<Vec<models::ModelInfo>, String> {
        let payload = self.request(reqwest::Method::GET, "/models", None)?;
        let items = payload
            .get("models")
            .and_then(|value| value.as_array())
            .cloned()
            .unwrap_or_default();
        Ok(items
            .into_iter()
            .filter_map(|item| serde_json::from_value::<models::ModelInfo>(item).ok())
            .collect())
    }

    /// Registra um novo workspace no host em execução (`POST /workspaces`).
    pub fn register_workspace(&self, path: &std::path::Path) -> Result<String, String> {
        let body = serde_json::json!({
            "path": path.to_string_lossy(),
        });
        let payload = self.request(reqwest::Method::POST, "/workspaces", Some(body))?;
        Ok(payload
            .get("root")
            .and_then(|v| v.as_str())
            .map(ToString::to_string)
            .unwrap_or_else(|| path.to_string_lossy().to_string()))
    }

    /// Lista arquivos e diretórios do workspace do host (`GET /workspace/files`).
    pub fn workspace_files(
        &self,
        path: Option<&str>,
        depth: Option<usize>,
        root: Option<&str>,
    ) -> Result<WorkspaceListing, String> {
        let mut params = Vec::new();
        if let Some(path) = path.map(str::trim).filter(|value| !value.is_empty()) {
            params.push(format!("path={}", encode_query_component(path)));
        }
        if let Some(depth) = depth {
            params.push(format!("depth={}", depth));
        }
        if let Some(root) = root.map(str::trim).filter(|value| !value.is_empty()) {
            params.push(format!("root={}", encode_query_component(root)));
        }
        let endpoint = if params.is_empty() {
            "/workspace/files".to_string()
        } else {
            format!("/workspace/files?{}", params.join("&"))
        };
        let payload = self.request(reqwest::Method::GET, &endpoint, None)?;
        serde_json::from_value(payload).map_err(|error| error.to_string())
    }

    /// Lê o conteúdo textual de um arquivo do workspace (`GET /workspace/file`).
    pub fn workspace_file(
        &self,
        path: &str,
        root: Option<&str>,
    ) -> Result<WorkspaceFile, String> {
        let mut params = vec![format!("path={}", encode_query_component(path))];
        if let Some(root) = root.map(str::trim).filter(|value| !value.is_empty()) {
            params.push(format!("root={}", encode_query_component(root)));
        }
        let endpoint = format!("/workspace/file?{}", params.join("&"));
        let payload = self.request(reqwest::Method::GET, &endpoint, None)?;
        serde_json::from_value(payload).map_err(|error| error.to_string())
    }

    /// Busca ocorrências textuais nos arquivos do workspace (`GET /workspace/search`).
    pub fn workspace_search(
        &self,
        query: &str,
        path: Option<&str>,
        limit: Option<usize>,
        root: Option<&str>,
    ) -> Result<Vec<WorkspaceMatch>, String> {
        let mut params = vec![format!("q={}", encode_query_component(query))];
        if let Some(path) = path.map(str::trim).filter(|value| !value.is_empty()) {
            params.push(format!("path={}", encode_query_component(path)));
        }
        if let Some(limit) = limit {
            params.push(format!("limit={}", limit));
        }
        if let Some(root) = root.map(str::trim).filter(|value| !value.is_empty()) {
            params.push(format!("root={}", encode_query_component(root)));
        }
        let endpoint = format!("/workspace/search?{}", params.join("&"));
        let payload = self.request(reqwest::Method::GET, &endpoint, None)?;
        let response: WorkspaceSearchResponse =
            serde_json::from_value(payload).map_err(|error| error.to_string())?;
        Ok(response.matches)
    }

    /// Consome o stream SSE global (`/events` no host ou `/api/events` no backend unificado).
    pub fn stream_global_events_after(
        &self,
        after_id: Option<&str>,
        mut on_event: impl FnMut(GlobalSseEvent),
    ) -> Result<(), String> {
        let endpoint = self.endpoint();
        let base = endpoint.base.trim_end_matches('/');
        let url = match after_id.filter(|id| !id.is_empty()) {
            Some(cursor) => format!(
                "{}/events?lastEventId={}",
                base,
                encode_query_component(cursor)
            ),
            None => format!("{}/events", base),
        };
        let mut request = self.stream_http.get(url);
        if let Some(token) = &endpoint.token {
            request = request
                .header(CREDENTIAL_HEADER, token)
                .header("authorization", format!("Bearer {}", token));
        }
        if let Some(cursor) = after_id.filter(|id| !id.is_empty()) {
            request = request.header("last-event-id", cursor);
        }
        let response = request.send().map_err(|error| error.to_string())?;
        let status = response.status();
        if !status.is_success() {
            return Err(format!("o stream global recusou a conexão ({}).", status));
        }

        let mut reader = BufReader::new(response);
        let mut acc = SseFrameAccumulator::default();
        let mut line = String::new();
        loop {
            line.clear();
            let read = reader
                .read_line(&mut line)
                .map_err(|error| error.to_string())?;
            if read == 0 {
                if let Some(event) = acc.flush() {
                    on_event(event);
                }
                break;
            }
            if let Some(event) = acc.push_line(&line) {
                on_event(event);
            }
        }
        Ok(())
    }

    /// Consome o stream SSE da sessão, chamando `on_event` para cada evento.
    ///
    /// A leitura é bloqueante: use em uma thread dedicada.
    pub fn stream_events(
        &self,
        session: &str,
        on_event: impl FnMut(HostEvent),
    ) -> Result<(), String> {
        self.stream_events_after(session, None, on_event)
    }

    /// Consome o stream SSE da sessão a partir de `after_id` (`Last-Event-ID`).
    ///
    /// Usa um cliente dedicado sem timeout total de resposta para suportar
    /// gerações e sessões longas sem queda a cada 10s.
    pub fn stream_events_after(
        &self,
        session: &str,
        after_id: Option<u64>,
        mut on_event: impl FnMut(HostEvent),
    ) -> Result<(), String> {
        let endpoint = self.endpoint();
        let base = endpoint.base.trim_end_matches('/');
        let encoded_session = encode_query_component(session);
        let url = match after_id {
            Some(cursor) => format!(
                "{}/sessions/{}/events?lastEventId={}",
                base, encoded_session, cursor
            ),
            None => format!("{}/sessions/{}/events", base, encoded_session),
        };
        let mut request = self.stream_http.get(url);
        if let Some(token) = &endpoint.token {
            request = request
                .header(CREDENTIAL_HEADER, token)
                .header("authorization", format!("Bearer {}", token));
        }
        if let Some(cursor) = after_id {
            request = request.header("last-event-id", cursor.to_string());
        }
        let response = request.send().map_err(|error| error.to_string())?;
        let status = response.status();
        if !status.is_success() {
            return Err(format!("o host recusou o stream ({}).", status));
        }

        let mut reader = BufReader::new(response);
        let mut line = String::new();
        loop {
            line.clear();
            let read = reader
                .read_line(&mut line)
                .map_err(|error| error.to_string())?;
            if read == 0 {
                break;
            }
            if let Some(event) = parse_sse_data_line(&line) {
                on_event(event);
            }
        }
        Ok(())
    }
}

/// Descobre a origem do host local: `NOVIDIA_HOST_URL`, o arquivo de endpoint
/// gravado pelo `novidia serve` (`$NOVIDIA_HOME/host.json`) ou a porta padrão.
pub fn discover_host() -> String {
    discover_endpoint().base
}

/// Endpoint do host local (URL + credencial opcional + metadados).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Endpoint {
    pub base: String,
    pub token: Option<String>,
    pub pid: Option<u32>,
    pub instance_id: Option<String>,
}

/// Lê o endpoint gravado pelo host (`{ "url": ..., "token": ... }`).
pub fn discover_endpoint() -> Endpoint {
    if let Ok(url) = std::env::var("NOVIDIA_HOST_URL") {
        return Endpoint {
            base: url,
            token: std::env::var("NOVIDIA_HOST_TOKEN").ok(),
            pid: None,
            instance_id: None,
        };
    }

    if let Some(path) = endpoint_path() {
        if let Ok(raw) = std::fs::read_to_string(&path) {
            if let Ok(value) = serde_json::from_str::<Value>(&raw) {
                let base = value
                    .get("url")
                    .and_then(|value| value.as_str())
                    .map(|url| url.to_string());
                if let Some(base) = base {
                    return Endpoint {
                        base,
                        token: value
                            .get("token")
                            .and_then(|value| value.as_str())
                            .map(|token| token.to_string()),
                        pid: value
                            .get("pid")
                            .and_then(|value| value.as_u64())
                            .map(|pid| pid as u32),
                        instance_id: value
                            .get("instanceId")
                            .and_then(|value| value.as_str())
                            .map(|id| id.to_string()),
                    };
                }
            }
        }
    }

    Endpoint {
        base: "http://127.0.0.1:8790".to_string(),
        token: std::env::var("NOVIDIA_HOST_TOKEN").ok(),
        pid: None,
        instance_id: None,
    }
}

/// Caminho do arquivo de endpoint (`$NOVIDIA_HOME/host.json`).
pub fn endpoint_path() -> Option<std::path::PathBuf> {
    if let Some(home) = std::env::var_os("NOVIDIA_HOME") {
        return Some(std::path::PathBuf::from(home).join("host.json"));
    }
    let base = std::env::var_os("XDG_STATE_HOME")
        .map(std::path::PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME").map(|home| std::path::PathBuf::from(home).join(".local/state"))
        })?;
    Some(base.join("novidia").join("host.json"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encode_query_component_escapes_reserved_and_utf8_bytes() {
        assert_eq!(encode_query_component("src/main.rs"), "src%2Fmain.rs");
        assert_eq!(encode_query_component("a b&c=1"), "a%20b%26c%3D1");
        assert_eq!(encode_query_component("ação"), "a%C3%A7%C3%A3o");
    }

    #[test]
    fn workspace_dtos_deserialize_host_contract() {
        let listing_json = r#"{
            "path": ".",
            "depth": 1,
            "entries": [
                {"name": "src", "path": "src", "kind": "dir", "size": 0, "modified_ms": 1700000},
                {"name": "Cargo.toml", "path": "Cargo.toml", "kind": "file", "size": 512, "modified_ms": 1700001}
            ]
        }"#;
        let listing: WorkspaceListing =
            serde_json::from_str(listing_json).expect("desserializa WorkspaceListing");
        assert_eq!(listing.entries.len(), 2);
        assert_eq!(listing.entries[0].kind, "dir");
        assert_eq!(listing.entries[1].size, 512);
        assert_eq!(listing.entries[1].modified_ms, 1700001);

        let file_json = r#"{
            "path": "README.md",
            "content": "Olá",
            "encoding": "utf8",
            "truncated": false,
            "size": 4
        }"#;
        let file: WorkspaceFile =
            serde_json::from_str(file_json).expect("desserializa WorkspaceFile");
        assert_eq!(file.path, "README.md");
        assert!(!file.truncated);

        let search_json = r#"{
            "matches": [
                {"path": "src/main.rs", "line": 12, "column": 5, "text": "fn main() {}"}
            ]
        }"#;
        let search: WorkspaceSearchResponse =
            serde_json::from_str(search_json).expect("desserializa WorkspaceSearchResponse");
        assert_eq!(search.matches.len(), 1);
        assert_eq!(search.matches[0].line, 12);
    }

    #[test]
    fn parse_sse_data_line_extracts_id_kind_and_data() {
        let line =
            r#"data: {"id":42,"sessionId":"s1","type":"assistant.delta","data":{"text":"olá"}}"#;
        let event = parse_sse_data_line(line).expect("evento válido");
        assert_eq!(event.id, 42);
        assert_eq!(event.kind, "assistant.delta");
        assert_eq!(event.data["text"], "olá");

        assert!(parse_sse_data_line("event: assistant.delta").is_none());
        assert!(parse_sse_data_line("data: not-json").is_none());
    }

    #[test]
    fn parse_host_session_prefers_camel_case_state_and_updated_at() {
        let json = serde_json::json!({
            "id": "s1",
            "title": "Teste",
            "model": "m1",
            "state": "running",
            "updatedAt": "2026-12-07T10:00:00Z",
            "workspace": "/tmp/ws",
            "pinned": true,
            "archived": false
        });
        let session = parse_host_session(&json);
        assert_eq!(session.id, "s1");
        assert_eq!(session.status, "running");
        assert_eq!(session.updated_at, "2026-12-07T10:00:00Z");
        assert_eq!(session.workspace.as_deref(), Some("/tmp/ws"));
        assert!(session.pinned);
        assert!(!session.archived);
    }

    #[test]
    fn sse_frame_accumulator_parses_hub_and_host_events() {
        let mut acc = SseFrameAccumulator::default();
        assert!(acc.push_line(": keepalive\n").is_none());
        assert!(acc.push_line("id: 7\n").is_none());
        assert!(acc.push_line("event: session.created\n").is_none());
        assert!(
            acc.push_line(
                "data: {\"id\":7,\"type\":\"session.created\",\"data\":{\"session\":{\"id\":\"s9\",\"state\":\"idle\"}}}\n"
            )
            .is_none()
        );
        let ev = acc.push_line("\n").expect("evento completo");
        assert_eq!(ev.id, "7");
        assert_eq!(ev.kind, "session.created");
        assert_eq!(ev.session_id.as_deref(), Some("s9"));
        assert_eq!(ev.data["session"]["state"], "idle");
    }
}
