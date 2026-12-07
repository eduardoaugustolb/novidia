use std::collections::{HashMap, VecDeque};
use std::convert::Infallible;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

use axum::body::Bytes;
use axum::extract::{Path, Query, RawQuery, State};
use axum::http::{HeaderMap, StatusCode};
use axum::middleware::{self, Next};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use futures::StreamExt;
use novidia_remote::{RemoteError, RemoteEvent, RemoteRequest, RemoteResponse};
use serde::Deserialize;
use serde_json::{Value, json};
use subtle::ConstantTimeEq;

use crate::capabilities::{HostCapabilities, McpServersResponse, SkillsResponse, ToolsResponse};
use crate::error::{ApiError, HostError};
use crate::model::{
    AnswerQuestionRequest, ApproveToolRequest, CreateSessionRequest, DeliverablesResponse,
    HOST_PROTOCOL_VERSION, HealthResponse, HostIdentity, Message, ModelsResponse,
    PendingApprovalsResponse, PendingQuestionsResponse, SchedulesResponse, SendMessageRequest,
    SendMessageResponse, SessionEvent, SessionState, UserMessage, now_timestamp,
};
use crate::planner::PlannerStateResponse;
use crate::provider::{HostDependencies, InMemoryRtkMetricsProvider, RtkMetricsProvider};
use crate::remote::{
    EmptyRemoteEventProvider, EmptyRemoteServiceRegistry, RemoteEventProvider, RemoteGateway,
    RemoteServiceRegistry,
};
use crate::settings::SettingsStore;
use crate::terminal::{CreateTerminalRequest, TerminalRegistry};
use crate::workspace::Workspace;

/// Cabeçalho preferencial de credencial.
pub const CREDENTIAL_HEADER: &str = "x-novidia-host-token";
/// Cabeçalho alternativo aceito para compatibilidade com o shell original.
pub const LEGACY_CREDENTIAL_HEADER: &str = "x-dsh-auth-token";

const CREDENTIAL_BYTES: usize = 32;
const DEFAULT_HEARTBEAT: Duration = Duration::from_secs(15);
const DEFAULT_BUFFERED_EVENTS: usize = 1024;

/// Configuração do host local.
#[derive(Clone, Debug)]
pub struct HostConfig {
    /// Endereço de escuta; `127.0.0.1:0` por padrão.
    pub address: SocketAddr,
    /// Credencial fixa; quando `None`, uma credencial aleatória é gerada no boot.
    pub credential: Option<String>,
    /// Intervalo do heartbeat SSE.
    pub heartbeat: Duration,
    /// Quantidade máxima de eventos mantidos por sessão no buffer do host.
    pub max_buffered_events: usize,
    /// Raiz do workspace de arquivos; todo caminho servedido é relativo a ela.
    pub workspace_root: PathBuf,
    /// Home do host; as settings ficam em `<home>/settings.json`.
    pub home: PathBuf,
    /// Limite de terminais simultâneos.
    pub max_terminals: usize,
}

impl Default for HostConfig {
    fn default() -> Self {
        let workspace_root = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        let home = default_home(&workspace_root);
        HostConfig {
            address: SocketAddr::from(([127, 0, 0, 1], 0)),
            credential: None,
            heartbeat: DEFAULT_HEARTBEAT,
            max_buffered_events: DEFAULT_BUFFERED_EVENTS,
            workspace_root,
            home,
            max_terminals: crate::terminal::DEFAULT_MAX_TERMINALS,
        }
    }
}

/// Home padrão do host (`~/.novidia`).
fn default_home(workspace_root: &std::path::Path) -> PathBuf {
    match std::env::var_os("HOME") {
        Some(home) if !home.is_empty() => PathBuf::from(home).join(".novidia"),
        _ => workspace_root.join(".novidia"),
    }
}

/// Estado compartilhado entre as rotas.
pub struct HostState {
    pub(crate) config: HostConfig,
    pub(crate) deps: HostDependencies,
    /// Workspace de arquivos confinado à raiz configurada.
    pub(crate) workspace: Workspace,
    /// Registro de terminais em memória.
    pub(crate) terminals: TerminalRegistry,
    /// Settings do host (`<home>/settings.json`).
    pub(crate) settings: SettingsStore,
    /// Providers de skills, servidores MCP e ferramentas.
    pub(crate) capabilities: RwLock<HostCapabilities>,
    /// Registry plugável dos serviços remotos (`POST /remote/call`).
    pub(crate) remote_registry: RwLock<Arc<dyn RemoteServiceRegistry>>,
    /// Provider plugável dos eventos remotos (`GET /remote/events`).
    pub(crate) remote_events: RwLock<Arc<dyn RemoteEventProvider>>,
    /// Provider plugável de métricas e toggle do RTK (`GET /rtk/metrics`).
    pub(crate) rtk_metrics: RwLock<Arc<dyn RtkMetricsProvider>>,
    instance_id: String,
    started_at: String,
    shutdown_notify: Arc<tokio::sync::Notify>,
    credential: String,
    buffer: Mutex<HashMap<String, VecDeque<SessionEvent>>>,
}

impl HostState {
    /// Verifica a credencial apresentada nos headers.
    pub fn authorize(&self, headers: &HeaderMap) -> bool {
        presented_credential(headers)
            .is_some_and(|presented| secret_eq(presented, &self.credential))
    }

    /// Credencial do processo (mantida apenas em memória).
    pub fn credential(&self) -> &str {
        &self.credential
    }

    /// Identificador único desta instância de host em execução.
    pub fn instance_id(&self) -> &str {
        &self.instance_id
    }

    /// Timestamp RFC 3339 de inicialização desta instância.
    pub fn started_at(&self) -> &str {
        &self.started_at
    }

    /// Metadados de identidade retornados por `GET /host/identity`.
    pub fn identity(&self) -> HostIdentity {
        HostIdentity {
            instance_id: self.instance_id.clone(),
            protocol_version: HOST_PROTOCOL_VERSION,
            app_version: env!("CARGO_PKG_VERSION").to_string(),
            pid: std::process::id(),
            started_at: self.started_at.clone(),
        }
    }

    /// Solicita o encerramento gracioso do servidor HTTP do host.
    pub fn trigger_shutdown(&self) {
        self.shutdown_notify.notify_waiters();
    }

    /// Substitui os providers de skills, servidores MCP e ferramentas.
    pub fn set_capabilities(&self, capabilities: HostCapabilities) {
        let mut current = self
            .capabilities
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *current = capabilities;
    }

    /// Providers de skills, servidores MCP e ferramentas em uso.
    pub fn capabilities(&self) -> HostCapabilities {
        self.capabilities
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    /// Registry remoto em uso.
    pub fn remote_registry(&self) -> Arc<dyn RemoteServiceRegistry> {
        self.remote_registry
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    /// Provider de eventos remotos em uso.
    pub fn remote_event_provider(&self) -> Arc<dyn RemoteEventProvider> {
        self.remote_events
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    fn buffered_after(&self, session_id: &str, after: Option<u64>) -> Vec<SessionEvent> {
        let buffer = self
            .buffer
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        buffer
            .get(session_id)
            .map(|events| {
                events
                    .iter()
                    .filter(|event| after.is_none_or(|cursor| event.id > cursor))
                    .cloned()
                    .collect()
            })
            .unwrap_or_default()
    }

    fn record_event(&self, session_id: &str, event: &SessionEvent) {
        let mut buffer = self
            .buffer
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let events = buffer.entry(session_id.to_string()).or_default();
        if events
            .iter()
            .any(|existing| existing.id == event.id && existing.session_id == event.session_id)
        {
            return;
        }
        events.push_back(event.clone());
        while events.len() > self.config.max_buffered_events {
            events.pop_front();
        }
    }
}

/// Servidor local do harness.
pub struct Host {
    state: Arc<HostState>,
    listener: tokio::net::TcpListener,
}

impl Host {
    /// Faz o bind do socket e prepara as dependências; a porta só é conhecida
    /// depois desta chamada (porta 0 pede uma porta efêmera ao sistema).
    pub async fn bind(config: HostConfig, deps: HostDependencies) -> Result<Host, HostError> {
        let credential = match config.credential.clone() {
            Some(credential) if !credential.is_empty() => credential,
            _ => generate_credential()?,
        };
        let workspace = Workspace::new(config.workspace_root.clone())?;
        let terminals = TerminalRegistry::new(config.max_terminals);
        let settings = SettingsStore::new(config.home.clone());
        let listener = tokio::net::TcpListener::bind(config.address).await?;
        let instance_id = uuid::Uuid::new_v4().to_string();
        let started_at = now_timestamp();
        Ok(Host {
            state: Arc::new(HostState {
                config,
                deps,
                workspace,
                terminals,
                settings,
                capabilities: RwLock::new(HostCapabilities::default()),
                remote_registry: RwLock::new(Arc::new(EmptyRemoteServiceRegistry)),
                remote_events: RwLock::new(Arc::new(EmptyRemoteEventProvider)),
                rtk_metrics: RwLock::new(Arc::new(InMemoryRtkMetricsProvider::default())),
                instance_id,
                started_at,
                shutdown_notify: Arc::new(tokio::sync::Notify::new()),
                credential,
                buffer: Mutex::new(HashMap::new()),
            }),
            listener,
        })
    }

    /// Faz o bind do socket e prepara as dependências, incluindo os providers
    /// de skills, servidores MCP e ferramentas.
    pub async fn bind_with_capabilities(
        config: HostConfig,
        deps: HostDependencies,
        capabilities: HostCapabilities,
    ) -> Result<Host, HostError> {
        let host = Self::bind(config, deps).await?;
        host.set_capabilities(capabilities);
        Ok(host)
    }

    /// Faz o bind do socket e prepara as dependências, incluindo o gateway
    /// remoto (registry de serviços e provider de eventos).
    pub async fn bind_with_remote(
        config: HostConfig,
        deps: HostDependencies,
        remote: RemoteGateway,
    ) -> Result<Host, HostError> {
        let host = Self::bind(config, deps).await?;
        host.set_remote_gateway(remote);
        Ok(host)
    }

    /// Porta efetivamente escutada.
    pub fn port(&self) -> u16 {
        self.listener
            .local_addr()
            .map(|addr| addr.port())
            .unwrap_or(0)
    }

    /// Endereço local efetivo.
    pub fn local_addr(&self) -> SocketAddr {
        self.listener
            .local_addr()
            .unwrap_or_else(|_| self.state.config.address)
    }

    /// URL base do host (`http://127.0.0.1:<porta>`).
    pub fn base_url(&self) -> String {
        format!("http://{}", self.local_addr())
    }

    /// Credencial aleatória do processo, mantida apenas em memória.
    pub fn credential(&self) -> &str {
        self.state.credential()
    }

    /// Identificador único desta instância de host em execução.
    pub fn instance_id(&self) -> &str {
        self.state.instance_id()
    }

    /// Timestamp RFC 3339 de inicialização desta instância.
    pub fn started_at(&self) -> &str {
        self.state.started_at()
    }

    /// Metadados de identidade desta instância.
    pub fn identity(&self) -> HostIdentity {
        self.state.identity()
    }

    /// Solicita o encerramento gracioso do servidor HTTP do host.
    pub fn trigger_shutdown(&self) {
        self.state.trigger_shutdown();
    }

    /// Estado compartilhado (credencial, dependências e buffer de eventos).
    pub fn state(&self) -> Arc<HostState> {
        self.state.clone()
    }

    /// Substitui os providers de skills, servidores MCP e ferramentas.
    ///
    /// Permite plugar as implementações reais sem alterar a forma de
    /// [`HostDependencies`].
    pub fn set_capabilities(&self, capabilities: HostCapabilities) {
        self.state.set_capabilities(capabilities);
    }

    /// Substitui o registry usado por `POST /remote/call`.
    ///
    /// Permite plugar as implementações reais sem alterar a forma de
    /// [`HostDependencies`].
    pub fn set_remote_registry(&self, registry: Arc<dyn RemoteServiceRegistry>) {
        let mut current = self
            .state
            .remote_registry
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *current = registry;
    }

    /// Substitui o provider de eventos usado por `GET /remote/events`.
    pub fn set_remote_event_provider(&self, provider: Arc<dyn RemoteEventProvider>) {
        let mut current = self
            .state
            .remote_events
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *current = provider;
    }

    /// Substitui o gateway remoto (registry de serviços e provider de eventos).
    pub fn set_remote_gateway(&self, remote: RemoteGateway) {
        self.set_remote_registry(remote.registry());
        self.set_remote_event_provider(remote.events());
    }

    /// Atualiza o provider de métricas e toggle on/off do RTK.
    pub fn set_rtk_metrics(&self, provider: Arc<dyn RtkMetricsProvider>) {
        *self
            .state
            .rtk_metrics
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = provider;
    }

    /// Serve até o processo ser encerrado ou receber `POST /host/shutdown`.
    pub async fn serve(self) -> Result<(), HostError> {
        let app = self.router();
        let notify = self.state.shutdown_notify.clone();
        axum::serve(self.listener, app)
            .with_graceful_shutdown(async move {
                notify.notified().await;
            })
            .await?;
        Ok(())
    }

    /// Serve até o futuro de shutdown ser resolvido ou receber `POST /host/shutdown`.
    pub async fn serve_with_shutdown<F>(self, shutdown: F) -> Result<(), HostError>
    where
        F: std::future::Future<Output = ()> + Send + 'static,
    {
        let app = self.router();
        let notify = self.state.shutdown_notify.clone();
        axum::serve(self.listener, app)
            .with_graceful_shutdown(async move {
                tokio::select! {
                    _ = shutdown => {}
                    _ = notify.notified() => {}
                }
            })
            .await?;
        Ok(())
    }

    /// Inicia o servidor em uma tarefa de background.
    pub fn spawn(self) -> tokio::task::JoinHandle<Result<(), HostError>> {
        tokio::spawn(self.serve())
    }

    fn router(&self) -> Router {
        let state = self.state.clone();
        let protected = Router::new()
            .route("/sessions", post(create_session).get(list_sessions))
            .route("/sessions/{id}", get(get_session))
            .route("/sessions/{id}/events", get(session_events))
            .route("/sessions/{id}/messages", post(send_message))
            .route("/sessions/{id}/cancel", post(cancel_session))
            .route("/models", get(list_models))
            .route("/skills", get(list_skills))
            .route("/mcp/servers", get(list_mcp_servers))
            .route("/tools", get(list_tools))
            .route("/planner/state", get(planner_state))
            .route("/schedules", get(list_schedules))
            .route("/deliverables", get(list_deliverables))
            .route("/tools/{name}/approve", post(approve_tool))
            .route("/approvals", get(list_approvals))
            .route("/approvals/{id}", post(approve_tool_by_id))
            .route("/questions", get(list_questions))
            .route("/questions/{id}/answer", post(answer_question))
            .route("/workspace/files", get(workspace_files))
            .route("/workspace/file", get(workspace_file))
            .route("/workspace/search", get(workspace_search))
            .route("/terminals", post(create_terminal).get(list_terminals))
            .route("/terminals/{id}/output", get(terminal_output))
            .route("/terminals/{id}/input", post(terminal_input))
            .route("/terminals/{id}/kill", post(terminal_kill))
            .route("/terminals/{id}/resize", post(terminal_resize))
            .route("/settings", get(get_settings).post(post_settings))
            .route("/rtk/metrics", get(get_rtk_metrics))
            .route("/rtk/toggle", post(post_rtk_toggle))
            .route("/rtk/reset", post(post_rtk_reset))
            .route("/host/identity", get(host_identity))
            .route("/host/shutdown", post(host_shutdown))
            .route("/remote/call", post(remote_call))
            .route("/remote/events", get(remote_events))
            .route_layer(middleware::from_fn_with_state(
                state.clone(),
                require_credential,
            ));
        Router::new()
            .route("/health", get(health))
            .merge(protected)
            .layer(middleware::from_fn(guard_local_request))
            .with_state(state)
    }
}

fn is_loopback_host(host: &str) -> bool {
    let trimmed = host.trim();
    if trimmed.is_empty() {
        return false;
    }
    if let Some(rest) = trimmed.strip_prefix('[') {
        let Some((addr, suffix)) = rest.split_once(']') else {
            return false;
        };
        let port_ok = suffix.is_empty()
            || suffix
                .strip_prefix(':')
                .is_some_and(|port| !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit()));
        return addr == "::1" && port_ok;
    }
    let name = match trimmed.rsplit_once(':') {
        Some((name, port)) if !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit()) => name,
        _ => trimmed,
    };
    matches!(
        name.to_ascii_lowercase().as_str(),
        "127.0.0.1" | "localhost"
    )
}

async fn guard_local_request(request: axum::extract::Request, next: Next) -> Response {
    if request.headers().contains_key(axum::http::header::ORIGIN) {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({
                "error": {
                    "code": "forbidden_origin",
                    "message": "requisições cross-origin não são permitidas no host local"
                }
            })),
        )
            .into_response();
    }
    if let Some(host) = request
        .headers()
        .get(axum::http::header::HOST)
        .and_then(|value| value.to_str().ok())
        && !is_loopback_host(host)
    {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({
                "error": {
                    "code": "forbidden_host",
                    "message": "cabeçalho Host inválido para o servidor loopback local"
                }
            })),
        )
            .into_response();
    }
    let mut response = next.run(request).await;
    let headers = response.headers_mut();
    headers.insert(
        axum::http::header::X_CONTENT_TYPE_OPTIONS,
        axum::http::HeaderValue::from_static("nosniff"),
    );
    if !headers.contains_key(axum::http::header::CACHE_CONTROL) {
        headers.insert(
            axum::http::header::CACHE_CONTROL,
            axum::http::HeaderValue::from_static("no-store"),
        );
    }
    response
}

fn generate_credential() -> Result<String, HostError> {
    let mut bytes = [0_u8; CREDENTIAL_BYTES];
    getrandom::fill(&mut bytes)
        .map_err(|error| HostError::Internal(format!("falha ao gerar credencial: {error}")))?;
    let mut credential = String::with_capacity(CREDENTIAL_BYTES * 2);
    for byte in bytes {
        credential.push_str(&format!("{byte:02x}"));
    }
    Ok(credential)
}

fn presented_credential(headers: &HeaderMap) -> Option<&str> {
    if let Some(value) = headers
        .get(CREDENTIAL_HEADER)
        .and_then(|value| value.to_str().ok())
    {
        return Some(value.trim());
    }
    if let Some(value) = headers
        .get(LEGACY_CREDENTIAL_HEADER)
        .and_then(|value| value.to_str().ok())
    {
        return Some(value.trim());
    }
    headers
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "))
        .map(|value| value.trim())
}

fn secret_eq(left: &str, right: &str) -> bool {
    let left = left.as_bytes();
    let right = right.as_bytes();
    left.len() == right.len() && bool::from(left.ct_eq(right))
}

async fn require_credential(
    State(state): State<Arc<HostState>>,
    request: axum::extract::Request,
    next: Next,
) -> Response {
    if state.authorize(request.headers()) {
        return next.run(request).await;
    }
    ApiError(HostError::Unauthorized).into_response()
}

async fn health() -> Json<HealthResponse> {
    Json(HealthResponse {
        status: "ok".to_string(),
        version: env!("CARGO_PKG_VERSION").to_string(),
    })
}

async fn host_identity(State(state): State<Arc<HostState>>) -> Json<HostIdentity> {
    Json(state.identity())
}

async fn host_shutdown(State(state): State<Arc<HostState>>) -> Json<Value> {
    state.trigger_shutdown();
    Json(json!({ "ok": true }))
}

async fn create_session(
    State(state): State<Arc<HostState>>,
    payload: Option<Json<CreateSessionRequest>>,
) -> Result<impl IntoResponse, ApiError> {
    let request = payload.map(|Json(payload)| payload).unwrap_or_default();
    let summary = state.deps.sessions.create(request).await?;
    let detail = state.deps.sessions.get(&summary.id).await?;
    Ok((StatusCode::CREATED, Json(detail)))
}

async fn list_sessions(State(state): State<Arc<HostState>>) -> Result<impl IntoResponse, ApiError> {
    let sessions = state.deps.sessions.list().await?;
    Ok(Json(serde_json::json!({ "sessions": sessions })))
}

async fn get_session(
    State(state): State<Arc<HostState>>,
    Path(id): Path<String>,
) -> Result<impl IntoResponse, ApiError> {
    let detail = state.deps.sessions.get(&id).await?;
    Ok(Json(detail))
}

async fn send_message(
    State(state): State<Arc<HostState>>,
    Path(id): Path<String>,
    Json(payload): Json<SendMessageRequest>,
) -> Result<impl IntoResponse, ApiError> {
    if payload.text.trim().is_empty() && payload.attachments.is_empty() {
        return Err(ApiError(HostError::Invalid("mensagem vazia".to_string())));
    }
    state.deps.sessions.get(&id).await?;
    let message_id = uuid::Uuid::new_v4().to_string();
    let now = crate::model::now_timestamp();
    state
        .deps
        .sessions
        .append_message(
            &id,
            Message {
                id: message_id.clone(),
                role: "user".to_string(),
                text: payload.text.clone(),
                created_at: now,
            },
        )
        .await?;
    state
        .deps
        .sessions
        .set_state(&id, SessionState::Running)
        .await?;
    let user_message = UserMessage {
        id: message_id.clone(),
        text: payload.text,
        model: payload.model,
        attachments: payload.attachments,
    };
    let agent = state.deps.agent.clone();
    let sessions = state.deps.sessions.clone();
    let publisher = state.deps.publisher.clone();
    let session_id = id.clone();
    tokio::spawn(async move {
        if let Err(error) = agent.launch(&session_id, user_message).await {
            tracing::error!(session = %session_id, error = %error, "agent loop falhou");
            if let Some(publisher) = publisher {
                let _ = publisher
                    .publish(
                        &session_id,
                        "agent.error",
                        serde_json::json!({ "message": error.to_string() }),
                    )
                    .await;
            }
            let _ = sessions.set_state(&session_id, SessionState::Failed).await;
        }
    });
    Ok(Json(SendMessageResponse {
        accepted: true,
        message_id,
    }))
}

async fn cancel_session(
    State(state): State<Arc<HostState>>,
    Path(id): Path<String>,
) -> Result<impl IntoResponse, ApiError> {
    let summary = state.deps.sessions.cancel(&id).await?;
    Ok(Json(summary))
}

async fn list_models(State(state): State<Arc<HostState>>) -> Result<impl IntoResponse, ApiError> {
    let models = state.deps.models.list().await?;
    Ok(Json(ModelsResponse { models }))
}

async fn list_skills(State(state): State<Arc<HostState>>) -> Json<SkillsResponse> {
    let skills = state.capabilities().skills();
    Json(SkillsResponse { skills })
}

async fn list_mcp_servers(State(state): State<Arc<HostState>>) -> Json<McpServersResponse> {
    let servers = state.capabilities().mcp_servers();
    Json(McpServersResponse { servers })
}

async fn list_tools(State(state): State<Arc<HostState>>) -> Json<ToolsResponse> {
    let tools = state.capabilities().tools();
    Json(ToolsResponse { tools })
}

async fn planner_state(State(state): State<Arc<HostState>>) -> Json<PlannerStateResponse> {
    Json(state.capabilities().planner_state())
}

async fn list_schedules(
    State(state): State<Arc<HostState>>,
) -> Result<Json<SchedulesResponse>, ApiError> {
    let schedules = state.deps.schedules.list().await?;
    let total = schedules.len();
    Ok(Json(SchedulesResponse { schedules, total }))
}

async fn list_deliverables(
    State(state): State<Arc<HostState>>,
) -> Result<Json<DeliverablesResponse>, ApiError> {
    let deliverables = state.deps.deliverables.list().await?;
    Ok(Json(DeliverablesResponse { deliverables }))
}

async fn approve_tool(
    State(state): State<Arc<HostState>>,
    Path(name): Path<String>,
    Json(payload): Json<ApproveToolRequest>,
) -> Result<impl IntoResponse, ApiError> {
    let outcome = state.deps.approvals.approve(&name, payload).await?;
    Ok(Json(outcome))
}

async fn list_approvals(State(state): State<Arc<HostState>>) -> Json<PendingApprovalsResponse> {
    let approvals = state.deps.approvals.pending().await;
    Json(PendingApprovalsResponse { approvals })
}

async fn list_questions(State(state): State<Arc<HostState>>) -> Json<PendingQuestionsResponse> {
    let questions = match &state.deps.questions {
        Some(provider) => provider.pending().await,
        None => Vec::new(),
    };
    Json(PendingQuestionsResponse { questions })
}

async fn answer_question(
    State(state): State<Arc<HostState>>,
    Path(id): Path<String>,
    Json(payload): Json<AnswerQuestionRequest>,
) -> Result<impl IntoResponse, ApiError> {
    let provider =
        state.deps.questions.clone().ok_or_else(|| {
            ApiError::from(HostError::NotFound("perguntas indisponíveis".to_owned()))
        })?;
    provider.answer(&id, payload).await?;
    Ok(Json(serde_json::json!({ "answered": true, "id": id })))
}

async fn approve_tool_by_id(
    State(state): State<Arc<HostState>>,
    Path(id): Path<String>,
    Json(mut payload): Json<ApproveToolRequest>,
) -> Result<impl IntoResponse, ApiError> {
    if payload.approval_id.is_none() {
        payload.approval_id = Some(id);
    }
    let outcome = state.deps.approvals.approve("approval", payload).await?;
    Ok(Json(outcome))
}

async fn session_events(
    State(state): State<Arc<HostState>>,
    Path(id): Path<String>,
    headers: HeaderMap,
    RawQuery(query): RawQuery,
) -> Result<Sse<impl futures::Stream<Item = Result<Event, Infallible>>>, ApiError> {
    let after = last_event_id(&headers, query.as_deref());
    let cached = state.buffered_after(&id, after);
    let provider_cursor = match (after, cached.last().map(|event| event.id)) {
        (Some(cursor), Some(last)) => Some(cursor.max(last)),
        (Some(cursor), None) => Some(cursor),
        (None, Some(last)) => Some(last),
        (None, None) => None,
    };
    let provider_stream = state.deps.sessions.subscribe(&id, provider_cursor)?;
    let recorder = state.clone();
    let session_id = id.clone();
    let live = provider_stream.map(move |event| {
        recorder.record_event(&session_id, &event);
        Ok::<Event, Infallible>(to_sse_event(&event))
    });
    let replay = futures::stream::iter(
        cached
            .into_iter()
            .map(|event| Ok::<Event, Infallible>(to_sse_event(&event))),
    );
    let stream = replay.chain(live);
    Ok(Sse::new(stream).keep_alive(
        KeepAlive::new()
            .interval(state.config.heartbeat)
            .text("keepalive"),
    ))
}

fn to_sse_event(event: &SessionEvent) -> Event {
    let payload = serde_json::to_string(event).unwrap_or_else(|_| "{}".to_string());
    Event::default()
        .id(event.id.to_string())
        .event(event.kind.clone())
        .data(payload)
}

fn last_event_id(headers: &HeaderMap, query: Option<&str>) -> Option<u64> {
    if let Some(value) = headers
        .get("last-event-id")
        .and_then(|value| value.to_str().ok())
        && let Ok(cursor) = value.trim().parse::<u64>()
    {
        return Some(cursor);
    }
    let query = query?;
    for pair in query.split('&') {
        let (key, value) = pair.split_once('=')?;
        if key == "lastEventId" || key == "last_event_id" {
            return value.parse::<u64>().ok();
        }
    }
    None
}

/// Query de `GET /workspace/files`.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceFilesQuery {
    /// Diretório listado, relativo à raiz do workspace.
    pub path: Option<String>,
    /// Profundidade da listagem; `1` (padrão) lista apenas as entradas diretas.
    pub depth: Option<usize>,
}

/// Query de `GET /workspace/file`.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceFileQuery {
    /// Arquivo lido, relativo à raiz do workspace.
    pub path: Option<String>,
}

/// Query de `GET /workspace/search`.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceSearchQuery {
    /// Texto procurado.
    pub q: Option<String>,
    /// Diretório onde a busca começa, relativo à raiz do workspace.
    pub path: Option<String>,
    /// Limite de resultados.
    pub limit: Option<usize>,
}

/// Query de `GET /terminals/{id}/output`.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TerminalOutputQuery {
    /// Cursor da última saída conhecida pelo cliente.
    pub since: Option<u64>,
}

/// Corpo de `POST /terminals/{id}/input`.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TerminalInputRequest {
    /// Texto enviado ao processo.
    pub data: String,
}

/// Corpo de `POST /terminals/{id}/resize`.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TerminalResizeRequest {
    /// Largura do terminal.
    pub cols: u16,
    /// Altura do terminal.
    pub rows: u16,
}

async fn post_settings(
    State(state): State<Arc<HostState>>,
    Json(payload): Json<serde_json::Value>,
) -> Result<impl IntoResponse, ApiError> {
    let changes = match payload {
        serde_json::Value::Object(mut map) => match map.remove("changes") {
            Some(inner) => inner,
            None => serde_json::Value::Object(map),
        },
        other => other,
    };
    let settings = state.settings.apply(&changes).await?;
    if let Some(enabled) = changes.get("rtkEnabled").and_then(Value::as_bool) {
        let provider = state
            .rtk_metrics
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        let _ = provider.set_enabled(enabled).await;
    }
    Ok(Json(settings))
}

#[derive(Debug, Deserialize)]
struct RtkToggleRequest {
    enabled: bool,
}

async fn get_rtk_metrics(State(state): State<Arc<HostState>>) -> Result<impl IntoResponse, ApiError> {
    let provider = state
        .rtk_metrics
        .read()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone();
    Ok(Json(provider.metrics().await?))
}

async fn post_rtk_toggle(
    State(state): State<Arc<HostState>>,
    Json(payload): Json<RtkToggleRequest>,
) -> Result<impl IntoResponse, ApiError> {
    let _ = state
        .settings
        .apply(&json!({ "rtkEnabled": payload.enabled }))
        .await?;
    let provider = state
        .rtk_metrics
        .read()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone();
    Ok(Json(provider.set_enabled(payload.enabled).await?))
}

async fn post_rtk_reset(State(state): State<Arc<HostState>>) -> Result<impl IntoResponse, ApiError> {
    let provider = state
        .rtk_metrics
        .read()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone();
    Ok(Json(provider.reset().await?))
}

async fn workspace_files(
    State(state): State<Arc<HostState>>,
    Query(query): Query<WorkspaceFilesQuery>,
) -> Result<impl IntoResponse, ApiError> {
    let listing = state
        .workspace
        .list(query.path.as_deref(), query.depth)
        .await?;
    Ok(Json(listing))
}

async fn workspace_file(
    State(state): State<Arc<HostState>>,
    Query(query): Query<WorkspaceFileQuery>,
) -> Result<impl IntoResponse, ApiError> {
    let file = state.workspace.read_file(query.path.as_deref()).await?;
    Ok(Json(file))
}

async fn workspace_search(
    State(state): State<Arc<HostState>>,
    Query(query): Query<WorkspaceSearchQuery>,
) -> Result<impl IntoResponse, ApiError> {
    let text = query.q.unwrap_or_default();
    let search = state
        .workspace
        .search(&text, query.path.as_deref(), query.limit)
        .await?;
    Ok(Json(search))
}

async fn create_terminal(
    State(state): State<Arc<HostState>>,
    Json(payload): Json<CreateTerminalRequest>,
) -> Result<impl IntoResponse, ApiError> {
    let cwd = state.workspace.resolve(payload.cwd.as_deref())?;
    let entry = state.terminals.create(payload, cwd).await?;
    Ok((
        StatusCode::CREATED,
        Json(json!({
            "id": entry.id,
            "backend": entry.session.backend_name(),
            "pid": entry.session.pid(),
        })),
    ))
}

async fn list_terminals(
    State(state): State<Arc<HostState>>,
) -> Result<impl IntoResponse, ApiError> {
    Ok(Json(state.terminals.list().await))
}

async fn terminal_output(
    State(state): State<Arc<HostState>>,
    Path(id): Path<String>,
    Query(query): Query<TerminalOutputQuery>,
) -> Result<impl IntoResponse, ApiError> {
    let entry = state.terminals.get(&id).await?;
    let chunks = entry.chunks_after(query.since);
    Ok(Json(crate::terminal::TerminalOutputResponse {
        seq: entry.current_seq(),
        chunks,
        screen: entry.session.screen(),
        status: entry.status().to_string(),
    }))
}

async fn terminal_input(
    State(state): State<Arc<HostState>>,
    Path(id): Path<String>,
    Json(payload): Json<TerminalInputRequest>,
) -> Result<impl IntoResponse, ApiError> {
    let entry = state.terminals.get(&id).await?;
    entry
        .session
        .write_str(&payload.data)
        .await
        .map_err(crate::terminal::map_terminal_error)?;
    Ok(Json(json!({ "ok": true, "seq": entry.current_seq() })))
}

async fn terminal_kill(
    State(state): State<Arc<HostState>>,
    Path(id): Path<String>,
) -> Result<impl IntoResponse, ApiError> {
    let entry = state.terminals.get(&id).await?;
    if let Err(error) = entry.session.kill().await
        && crate::terminal::session_is_running(&entry.session)
    {
        return Err(ApiError(crate::terminal::map_terminal_error(error)));
    }
    Ok(Json(json!({ "ok": true })))
}

async fn terminal_resize(
    State(state): State<Arc<HostState>>,
    Path(id): Path<String>,
    Json(payload): Json<TerminalResizeRequest>,
) -> Result<impl IntoResponse, ApiError> {
    let entry = state.terminals.get(&id).await?;
    entry
        .session
        .resize(payload.rows, payload.cols)
        .map_err(crate::terminal::map_terminal_error)?;
    Ok(Json(json!({ "ok": true })))
}

async fn get_settings(State(state): State<Arc<HostState>>) -> Result<impl IntoResponse, ApiError> {
    let settings = state.settings.state().await?;
    Ok(Json(settings))
}

/// Query de `GET /remote/events`.
#[derive(Clone, Debug, Default, Deserialize)]
pub struct RemoteEventsQuery {
    /// Namespace cujos eventos são desejados; ausente significa todos.
    pub namespace: Option<String>,
}

/// `POST /remote/call`: despacha um envelope remoto e devolve o envelope de
/// resposta.
///
/// Um envelope malformado responde `400` com `request/invalid`; uma chamada
/// válida sempre responde `200`, com `ok` verdadeiro ou falso conforme o
/// resultado do despacho.
async fn remote_call(State(state): State<Arc<HostState>>, body: Bytes) -> Response {
    let request: RemoteRequest = match serde_json::from_slice(&body) {
        Ok(request) => request,
        Err(error) => {
            let id = serde_json::from_slice::<Value>(&body)
                .ok()
                .and_then(|value| value.get("id").and_then(Value::as_str).map(str::to_string))
                .unwrap_or_default();
            let response = RemoteResponse::error(
                id,
                RemoteError::new(
                    "request/invalid",
                    format!("envelope de requisição inválido: {error}"),
                ),
            );
            return (StatusCode::BAD_REQUEST, Json(response)).into_response();
        }
    };
    let registry = state.remote_registry();
    let response = registry.dispatch(request).await;
    (StatusCode::OK, Json(response)).into_response()
}

/// `GET /remote/events`: stream SSE com os eventos remotos do harness.
async fn remote_events(
    State(state): State<Arc<HostState>>,
    Query(query): Query<RemoteEventsQuery>,
) -> Result<Sse<impl futures::Stream<Item = Result<Event, Infallible>>>, ApiError> {
    let provider = state.remote_event_provider();
    let stream = provider.subscribe(query.namespace.as_deref()).await?;
    let live = stream.map(|event| Ok::<Event, Infallible>(to_remote_sse_event(&event)));
    Ok(Sse::new(live).keep_alive(
        KeepAlive::new()
            .interval(state.config.heartbeat)
            .text("keepalive"),
    ))
}

/// Converte um evento remoto no quadro SSE correspondente.
///
/// O quadro carrega `event:` com o nome do evento e `data:` com o
/// [`RemoteEvent`] serializado, formato lido pelo `RemoteClient`.
fn to_remote_sse_event(event: &RemoteEvent) -> Event {
    let payload = serde_json::to_string(event).unwrap_or_else(|_| "{}".to_string());
    let (name, id) = match event {
        RemoteEvent::Notification { event, id, .. } => (event.clone(), id.clone()),
        RemoteEvent::Error { .. } => ("error".to_string(), None),
    };
    let mut frame = Event::default().event(name).data(payload);
    if let Some(id) = id {
        frame = frame.id(id);
    }
    frame
}
