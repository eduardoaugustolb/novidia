//! Cliente assincrono do host local do harness.
//!
//! # Contrato esperado do host Rust
//!
//! O host local expoe uma API HTTP em `base_url`, protegida por uma credencial
//! presentationada nos headers `x-novidia-host-token` (preferencial),
//! `x-dsh-auth-token` (legado) ou `Authorization: Bearer <credencial>`.
//!
//! | Metodo | Rota | Corpo | Resposta |
//! |---|---|---|---|
//! | `GET` | `/health` | - | `{ "status": "ok", "version": "..." }` |
//! | `POST` | `/sessions` | `{ "title"?, "model"?, "workspace"? }` | `Session` (201) |
//! | `GET` | `/sessions` | - | `{ "sessions": [Session] }` |
//! | `GET` | `/sessions/{id}` | - | `Session` |
//! | `POST` | `/sessions/{id}/messages` | `{ "text", "model"? }` | `{ "accepted": true, "messageId" }` |
//! | `POST` | `/sessions/{id}/cancel` | - | `Session` |
//! | `GET` | `/sessions/{id}/events` | - | SSE (`id`, `event`, `data`) |
//! | `GET` | `/models` | - | `{ "models": [Model] }` |
//! | `POST` | `/tools/{name}/approve` | `{ "sessionId"?, "approvalId"?, "approved" }` | `ApprovalOutcome` |
//! | `POST` | `/approvals/{id}` | mesmo corpo | `ApprovalOutcome` |
//!
//! Rotas adicionais esperadas do harness original, mas opcionais neste
//! cliente (o host Rust atual ainda nao as expoe):
//!
//! | Metodo | Rota | Resposta |
//! |---|---|---|
//! | `GET` | `/plugins` | `{ "plugins": [Plugin] }` |
//! | `GET` | `/skills` | `{ "skills": [Skill] }` |
//! | `GET` | `/tools` | `{ "tools": [Tool] }` |
//! | `POST` | `/headless/run` | `{ "output", "sessionId"?, "finishReason"? }` |
//!
//! O cliente tolera variations pequenas: listas podem chegar como array puro
//! ou embrulhadas em `{"items": [...]}`, ids de evento podem ser numero ou
//! string, e as rotas de plugins/skills/tools/headless podem ter o prefixo
//! `/api` ou o sufixo `/list`.

use std::time::Duration;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::api::{Event, HeadlessResult, Model, PermissionRequest, Plugin, Session, Skill, Tool};
use crate::error::{Result, SdkError};
use crate::sse::{EventStream, require_sse};

/// Cabecalho preferencial de credencial do host.
pub const CREDENTIAL_HEADER: &str = "x-novidia-host-token";
/// Cabecalho legado aceito pelo host.
pub const LEGACY_CREDENTIAL_HEADER: &str = "x-dsh-auth-token";

/// Corpo de criacao de sessao.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateSessionRequest {
    /// Titulo opcional.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Modelo opcional.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Diretorio de trabalho opcional.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace: Option<String>,
}

/// Corpo de envio de mensagem.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SendMessageRequest {
    /// Texto da mensagem do usuario.
    #[serde(default)]
    pub text: String,
    /// Modelo a usar nesta mensagem.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
}

/// Resposta de envio de mensagem.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SendMessageResponse {
    /// Indica que o host aceitou a mensagem.
    #[serde(default)]
    pub accepted: bool,
    /// Identificador da mensagem enfileirada.
    #[serde(default, alias = "message_id")]
    pub message_id: String,
}

/// Cliente HTTP do host local.
#[derive(Clone, Debug)]
pub struct HarnessClient {
    base_url: String,
    credential: Option<String>,
    http: reqwest::Client,
}

impl HarnessClient {
    /// Cria um cliente com credencial.
    pub fn new(base_url: impl Into<String>, credential: impl Into<String>) -> Result<Self> {
        Self::build(base_url.into(), Some(credential.into()))
    }

    /// Cria um cliente para um host sem autenticacao.
    pub fn without_credentials(base_url: impl Into<String>) -> Result<Self> {
        Self::build(base_url.into(), None)
    }

    fn build(base_url: String, credential: Option<String>) -> Result<Self> {
        let trimmed = base_url.trim().trim_end_matches('/').to_string();
        if trimmed.is_empty() {
            return Err(SdkError::InvalidBaseUrl(base_url));
        }
        let parsed =
            reqwest::Url::parse(&trimmed).map_err(|_| SdkError::InvalidBaseUrl(trimmed.clone()))?;
        if !matches!(parsed.scheme(), "http" | "https") {
            return Err(SdkError::InvalidBaseUrl(trimmed));
        }
        let http = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(10))
            .build()?;
        Ok(Self {
            base_url: trimmed,
            credential,
            http,
        })
    }

    /// URL base configurada.
    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    /// URL absoluta de uma rota do host.
    pub fn endpoint(&self, path: &str) -> String {
        if path.starts_with('/') {
            format!("{}{}", self.base_url, path)
        } else {
            format!("{}/{}", self.base_url, path)
        }
    }

    fn request(&self, method: reqwest::Method, path: &str) -> reqwest::RequestBuilder {
        let mut builder = self.http.request(method, self.endpoint(path));
        if let Some(credential) = &self.credential {
            builder = builder
                .header(CREDENTIAL_HEADER, credential.as_str())
                .header(LEGACY_CREDENTIAL_HEADER, credential.as_str())
                .bearer_auth(credential.as_str());
        }
        builder
    }

    /// Health check do host.
    pub async fn health(&self) -> Result<Value> {
        self.get_json("/health").await
    }

    /// Cria uma sessao.
    pub async fn create_session(&self, request: CreateSessionRequest) -> Result<Session> {
        let value = self
            .send_json(reqwest::Method::POST, "/sessions", &request)
            .await?;
        Ok(serde_json::from_value(value)?)
    }

    /// Lista as sessoes conhecidas pelo host.
    pub async fn list_sessions(&self) -> Result<Vec<Session>> {
        let value = self.get_json("/sessions").await?;
        decode_list(&value, &["sessions", "items"])
    }

    /// Le uma sessao especifica.
    pub async fn get_session(&self, session_id: &str) -> Result<Session> {
        let value = self
            .get_json(&format!("/sessions/{}", encode_path(session_id)))
            .await?;
        Ok(serde_json::from_value(value)?)
    }

    /// Envia uma mensagem para uma sessao.
    pub async fn send_message(
        &self,
        session_id: &str,
        text: impl Into<String>,
        model: Option<String>,
    ) -> Result<SendMessageResponse> {
        let request = SendMessageRequest {
            text: text.into(),
            model,
        };
        let value = self
            .send_json(
                reqwest::Method::POST,
                &format!("/sessions/{}/messages", encode_path(session_id)),
                &request,
            )
            .await?;
        Ok(serde_json::from_value(value)?)
    }

    /// Cancela a atividade de uma sessao.
    pub async fn cancel_session(&self, session_id: &str) -> Result<Session> {
        let value = self
            .send_json(
                reqwest::Method::POST,
                &format!("/sessions/{}/cancel", encode_path(session_id)),
                &Value::Null,
            )
            .await?;
        Ok(serde_json::from_value(value)?)
    }

    /// Lista os modelos disponiveis.
    pub async fn list_models(&self) -> Result<Vec<Model>> {
        let value = self.get_json("/models").await?;
        decode_list(&value, &["models", "items"])
    }

    /// Abre o stream SSE de eventos de uma sessao.
    ///
    /// `cursor` reenvia o evento como `Last-Event-ID`, retomando do ponto
    /// desejado; use [`EventStream::last_event_id`] para reconectar.
    pub async fn stream_events(
        &self,
        session_id: &str,
        cursor: Option<u64>,
    ) -> Result<EventStream> {
        let mut request = self.request(
            reqwest::Method::GET,
            &format!("/sessions/{}/events", encode_path(session_id)),
        );
        if let Some(cursor) = cursor {
            request = request.header("last-event-id", cursor.to_string());
            request = request.query(&[("lastEventId", cursor.to_string())]);
        }
        let response = request.send().await?;
        let response = ensure_success(response).await?;
        require_sse(&response)?;
        Ok(EventStream::new(response))
    }

    /// Abre um stream SSE reconectando a partir de um cursor conhecido.
    pub async fn reconnect_events(
        &self,
        session_id: &str,
        last_event_id: Option<&str>,
    ) -> Result<EventStream> {
        let cursor =
            match last_event_id {
                Some(value) => Some(value.parse::<u64>().map_err(|_| {
                    SdkError::protocol(format!("cursor de evento invalido: {value}"))
                })?),
                None => None,
            };
        self.stream_events(session_id, cursor).await
    }

    /// Aprova (ou rejeita) uma tool pelo nome.
    pub async fn approve_tool(&self, tool_name: &str, approval: &ToolApproval) -> Result<Value> {
        self.send_json(
            reqwest::Method::POST,
            &format!("/tools/{}/approve", encode_path(tool_name)),
            approval,
        )
        .await
    }

    /// Aprova (ou rejeita) uma tool pelo identificador da aprovacao.
    pub async fn approve_tool_by_id(
        &self,
        approval_id: &str,
        approval: &ToolApproval,
    ) -> Result<Value> {
        self.send_json(
            reqwest::Method::POST,
            &format!("/approvals/{}", encode_path(approval_id)),
            approval,
        )
        .await
    }

    /// Lista plugins instalados.
    pub async fn list_plugins(&self) -> Result<Vec<Plugin>> {
        let value = self
            .get_first(&["/plugins", "/api/plugins", "/plugins/list"])
            .await?;
        decode_list(&value, &["plugins", "items"])
    }

    /// Lista skills expostas pelo host.
    pub async fn list_skills(&self) -> Result<Vec<Skill>> {
        let value = self
            .get_first(&["/skills", "/api/skills", "/skills/list"])
            .await?;
        decode_list(&value, &["skills", "items"])
    }

    /// Lista tools expostas pelo host.
    pub async fn list_tools(&self) -> Result<Vec<Tool>> {
        let value = self
            .get_first(&["/tools", "/api/tools", "/tools/list"])
            .await?;
        decode_list(&value, &["tools", "items"])
    }

    /// Executa um prompt em modo headless.
    pub async fn execute_headless(
        &self,
        prompt: impl Into<String>,
        model: Option<String>,
        session_id: Option<String>,
    ) -> Result<HeadlessResult> {
        #[derive(Serialize)]
        #[serde(rename_all = "camelCase")]
        struct Body {
            prompt: String,
            #[serde(skip_serializing_if = "Option::is_none")]
            model: Option<String>,
            #[serde(skip_serializing_if = "Option::is_none")]
            session_id: Option<String>,
        }

        let body = Body {
            prompt: prompt.into(),
            model,
            session_id,
        };
        let value = self
            .send_first(
                reqwest::Method::POST,
                &["/headless/run", "/run/headless", "/headless"],
                &body,
            )
            .await?;
        Ok(decode_headless(value))
    }

    /// Le uma rota e devolve o JSON cru.
    pub async fn get_json(&self, path: &str) -> Result<Value> {
        let response = self.request(reqwest::Method::GET, path).send().await?;
        let response = ensure_success(response).await?;
        Ok(response.json().await?)
    }

    async fn get_first(&self, paths: &[&str]) -> Result<Value> {
        let mut last: Option<SdkError> = None;
        for path in paths {
            match self.get_json(path).await {
                Ok(value) => return Ok(value),
                Err(error @ SdkError::Status { status: 404, .. }) => {
                    last = Some(error);
                }
                Err(error) => return Err(error),
            }
        }
        Err(last.unwrap_or_else(|| SdkError::protocol("nenhuma rota candidata encontrada")))
    }

    async fn send_json<T: Serialize>(
        &self,
        method: reqwest::Method,
        path: &str,
        body: &T,
    ) -> Result<Value> {
        let response = self.request(method, path).json(body).send().await?;
        let response = ensure_success(response).await?;
        let text = response.text().await?;
        if text.trim().is_empty() {
            return Ok(Value::Null);
        }
        Ok(serde_json::from_str(&text)?)
    }

    async fn send_first<T: Serialize>(
        &self,
        method: reqwest::Method,
        paths: &[&str],
        body: &T,
    ) -> Result<Value> {
        let mut last: Option<SdkError> = None;
        for path in paths {
            match self.send_json(method.clone(), path, body).await {
                Ok(value) => return Ok(value),
                Err(error @ SdkError::Status { status: 404, .. }) => {
                    last = Some(error);
                }
                Err(error) => return Err(error),
            }
        }
        Err(last.unwrap_or_else(|| SdkError::protocol("nenhuma rota candidata encontrada")))
    }
}

/// Decisao de aprovacao enviada ao host.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolApproval {
    /// Sessao relacionada, quando conhecida.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    /// Identificador da aprovacao pendente.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approval_id: Option<String>,
    /// `true` aprova, `false` rejeita.
    #[serde(default = "default_approved")]
    pub approved: bool,
}

fn default_approved() -> bool {
    true
}

impl ToolApproval {
    /// Aprovacao de uma unica operacao.
    pub fn allow(session_id: Option<String>, approval_id: Option<String>) -> Self {
        Self {
            session_id,
            approval_id,
            approved: true,
        }
    }

    /// Rejeicao de uma operacao.
    pub fn reject(session_id: Option<String>, approval_id: Option<String>) -> Self {
        Self {
            session_id,
            approval_id,
            approved: false,
        }
    }
}

/// Converte uma aprovacao em pendente no formato do SDK.
impl From<PermissionRequest> for ToolApproval {
    fn from(value: PermissionRequest) -> Self {
        Self {
            session_id: value.session_id,
            approval_id: Some(value.id).filter(|id| !id.is_empty()),
            approved: true,
        }
    }
}

async fn ensure_success(response: reqwest::Response) -> Result<reqwest::Response> {
    let status = response.status();
    if status.is_success() {
        return Ok(response);
    }
    let body = response.text().await.unwrap_or_default();
    let truncated: String = body.chars().take(4096).collect();
    Err(SdkError::Status {
        status: status.as_u16(),
        body: truncated,
    })
}

fn encode_path(value: &str) -> String {
    let mut encoded = String::with_capacity(value.len());
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                encoded.push(byte as char);
            }
            _ => encoded.push_str(&format!("%{byte:02X}")),
        }
    }
    encoded
}

fn decode_list<T: DeserializeOwned>(value: &Value, keys: &[&str]) -> Result<Vec<T>> {
    match value {
        Value::Array(items) => Ok(serde_json::from_value(Value::Array(items.clone()))?),
        Value::Object(map) => {
            for key in keys {
                if let Some(items) = map.get(*key) {
                    return Ok(serde_json::from_value(items.clone())?);
                }
            }
            if let Some(items) = map.get("data") {
                return Ok(serde_json::from_value(items.clone())?);
            }
            Err(SdkError::protocol(format!(
                "lista nao contem chave conhecida {keys:?}"
            )))
        }
        Value::Null => Ok(Vec::new()),
        _ => Err(SdkError::protocol("lista em formato inesperado")),
    }
}

fn decode_headless(value: Value) -> HeadlessResult {
    match value {
        Value::String(text) => HeadlessResult {
            output: text,
            ..HeadlessResult::default()
        },
        Value::Object(_) => {
            let mut result: HeadlessResult =
                serde_json::from_value(value.clone()).unwrap_or_default();
            if result.output.is_empty() {
                for key in ["output", "text", "finalResponse", "result", "content"] {
                    if let Some(Value::String(text)) = value.get(key) {
                        result.output = text.clone();
                        break;
                    }
                }
            }
            result
        }
        _ => HeadlessResult::default(),
    }
}

/// Evento de sessao reexportado para conveniência.
pub use crate::api::Event as SessionEvent;

/// Conversor generico usado por consumers que querem tipos proprios.
pub async fn decode_json<T: DeserializeOwned>(response: reqwest::Response) -> Result<T> {
    let response = ensure_success(response).await?;
    Ok(response.json().await?)
}

/// Le um stream de eventos ja decodificados.
pub async fn collect_events(stream: &mut EventStream) -> Result<Vec<Event>> {
    let mut events = Vec::new();
    while let Some(item) = stream.next().await? {
        if let Some(event) = crate::sse::decode_session_event(&item)? {
            events.push(event);
        }
    }
    Ok(events)
}
