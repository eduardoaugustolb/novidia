use std::collections::{HashMap, VecDeque};
use std::pin::Pin;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use futures::Stream;
use futures::StreamExt;
use serde_json::Value;
use tokio::sync::broadcast;
use tokio_stream::wrappers::BroadcastStream;

use crate::error::HostError;
use crate::model::{
    AnswerQuestionRequest, ApprovalMode, ApprovalOutcome, ApproveToolRequest, BtwRequest,
    BtwResponse, CreateSessionRequest, DeliverableItem, Message, ModelInfo, PendingApproval,
    PendingQuestion, ScheduleItem, SessionDetail, SessionDiffsResponse, SessionEvent, SessionState,
    SessionSummary, UpdateSessionRequest, UserMessage, now_timestamp,
};

/// Fluxo de eventos de uma sessão. Os `id`s são monotônicos por sessão e
/// servem como cursor de reconexão (`Last-Event-ID`).
pub type EventStream = Pin<Box<dyn Stream<Item = SessionEvent> + Send>>;

/// Fornece e projeta as sessões do harness.
///
/// `subscribe` deve entregar primeiro os eventos já armazenados com `id` maior
/// que `after` e depois os eventos novos, sem lacunas nem repetições.
#[async_trait]
pub trait SessionProvider: Send + Sync + 'static {
    /// Cria uma sessão nova.
    async fn create(&self, request: CreateSessionRequest) -> Result<SessionSummary, HostError>;
    /// Lista as sessões conhecidas.
    async fn list(&self) -> Result<Vec<SessionSummary>, HostError>;
    /// Devolve a projeção completa de uma sessão.
    async fn get(&self, id: &str) -> Result<SessionDetail, HostError>;
    /// Cancela a sessão e devolve o estado atualizado.
    async fn cancel(&self, id: &str) -> Result<SessionSummary, HostError>;
    /// Atualiza metadados mutáveis da sessão (`title`, `workspace`, `pinned`, `archived`).
    async fn update(
        &self,
        _id: &str,
        _request: UpdateSessionRequest,
    ) -> Result<SessionSummary, HostError> {
        Err(HostError::Invalid(
            "atualização de sessão não suportada neste provider".to_owned(),
        ))
    }
    /// Remove permanentemente a sessão.
    async fn delete(&self, _id: &str) -> Result<(), HostError> {
        Err(HostError::Invalid(
            "remoção de sessão não suportada neste provider".to_owned(),
        ))
    }
    /// Devolve os diffs de arquivo acumulados durante a sessão.
    async fn diffs(&self, id: &str) -> Result<SessionDiffsResponse, HostError> {
        let _ = self.get(id).await?;
        Ok(SessionDiffsResponse {
            session_id: id.to_owned(),
            diffs: Vec::new(),
            total_added: 0,
            total_removed: 0,
        })
    }
    /// Atualiza o estado da sessão (usado pelo agent loop).
    async fn set_state(&self, _id: &str, _state: SessionState) -> Result<(), HostError> {
        Ok(())
    }
    /// Acrescenta uma mensagem à sessão.
    async fn append_message(&self, _id: &str, _message: Message) -> Result<(), HostError> {
        Ok(())
    }
    /// Assina os eventos da sessão a partir de `after` (cursor inclusive-exclusive).
    fn subscribe(&self, session_id: &str, after: Option<u64>) -> Result<EventStream, HostError>;
    /// Assina todos os eventos de todas as sessões, quando suportado pelo provider.
    fn subscribe_all(&self) -> Option<EventStream> {
        None
    }
}

/// Publica eventos de sessão no buffer compartilhado.
#[async_trait]
pub trait EventPublisher: Send + Sync + 'static {
    /// Publica um evento e devolve o evento persistido (com o `id` atribuído).
    async fn publish(
        &self,
        session_id: &str,
        kind: &str,
        data: Value,
    ) -> Result<SessionEvent, HostError>;
}

/// Dispara o agent loop para uma mensagem do usuário.
#[async_trait]
pub trait AgentLauncher: Send + Sync + 'static {
    /// Inicia o agent loop da sessão em resposta à mensagem do usuário.
    async fn launch(&self, session_id: &str, message: UserMessage) -> Result<(), HostError>;

    /// Retoma o agent loop a partir do histórico persistido, sem anexar uma
    /// nova mensagem do usuário. Usado para reenviar um turno interrompido
    /// (cancelamento, erro do provedor ou queda do backend).
    async fn continue_session(
        &self,
        _session_id: &str,
        _model: Option<String>,
        _plan_mode: bool,
    ) -> Result<(), HostError> {
        Err(HostError::Unavailable(
            "retomar turno não suportado neste agent launcher".to_owned(),
        ))
    }

    /// Lista os subagentes da sessão para a interface do usuário.
    fn list_subagents(&self, _session_id: &str) -> Result<Value, HostError> {
        Ok(serde_json::json!([]))
    }

    /// Consulta a atividade recente de um filho da sessão.
    fn subagent_activity(&self, _session_id: &str, child_id: &str) -> Result<Value, HostError> {
        Err(HostError::NotFound(child_id.to_owned()))
    }

    /// Interrompe o filho selecionado pelo usuário.
    async fn interrupt_subagent(&self, _session_id: &str, child_id: &str) -> Result<(), HostError> {
        Err(HostError::NotFound(child_id.to_owned()))
    }

    /// Libera as referências de acompanhamento ao excluir uma sessão.
    fn forget_subagents(&self, _session_id: &str) {}

    /// Executa uma pergunta rápida somente leitura (`/btw`) sem mutar o histórico.
    async fn btw(&self, _session_id: &str, _request: BtwRequest) -> Result<BtwResponse, HostError> {
        Err(HostError::Unavailable(
            "perguntas paralelas /btw não suportadas neste agent launcher".to_owned(),
        ))
    }
}

/// Lista os modelos disponíveis para as sessões.
#[async_trait]
pub trait ModelProvider: Send + Sync + 'static {
    /// Lista os modelos conhecidos pelo host.
    async fn list(&self) -> Result<Vec<ModelInfo>, HostError>;
}

/// Registra decisões de aprovação de tools.
#[async_trait]
pub trait ApprovalProvider: Send + Sync + 'static {
    /// Aprova (ou recusa) a execução de uma tool.
    async fn approve(
        &self,
        tool: &str,
        request: ApproveToolRequest,
    ) -> Result<ApprovalOutcome, HostError>;

    /// Lista as aprovações que ainda aguardam uma decisão.
    async fn pending(&self) -> Vec<PendingApproval> {
        Vec::new()
    }

    /// Modo de aprovação vigente (`normal`, `accept_edits`, `yolo`).
    async fn approval_mode(&self) -> ApprovalMode {
        ApprovalMode::Normal
    }

    /// Atualiza o modo de aprovação vigente.
    async fn set_approval_mode(&self, mode: ApprovalMode) -> Result<ApprovalMode, HostError> {
        Ok(mode)
    }
}

/// Registra decisões de aprovação de tools.
#[async_trait]
pub trait QuestionProvider: Send + Sync + 'static {
    /// Lista as perguntas que aguardam resposta.
    async fn pending(&self) -> Vec<PendingQuestion> {
        Vec::new()
    }

    /// Entrega a resposta de uma pergunta.
    async fn answer(&self, id: &str, request: AnswerQuestionRequest) -> Result<(), HostError>;
}

/// Lista e gerencia as tarefas agendadas conhecidas pelo harness.
#[async_trait]
pub trait ScheduleProvider: Send + Sync + 'static {
    /// Lista as tarefas agendadas.
    async fn list(&self) -> Result<Vec<ScheduleItem>, HostError>;

    /// Cria uma nova tarefa agendada.
    async fn create(
        &self,
        _input: crate::model::CreateScheduleInput,
    ) -> Result<ScheduleItem, HostError> {
        Err(HostError::Invalid(
            "criação de tarefas agendadas não suportada neste provider".to_string(),
        ))
    }

    /// Cancela (remove) uma tarefa agendada.
    async fn cancel(&self, _id: &str) -> Result<(), HostError> {
        Err(HostError::Invalid(
            "cancelamento de tarefas agendadas não suportado neste provider".to_string(),
        ))
    }

    /// Pausa ou retoma uma tarefa agendada.
    async fn toggle_pause(&self, _id: &str, _paused: bool) -> Result<(), HostError> {
        Err(HostError::Invalid(
            "pausa de tarefas agendadas não suportada neste provider".to_string(),
        ))
    }

    /// Dispara imediatamente uma tarefa agendada.
    async fn run_now(&self, _id: &str) -> Result<(), HostError> {
        Err(HostError::Invalid(
            "execução imediata não suportada neste provider".to_string(),
        ))
    }
}

/// Lista os entregáveis declarados pelo agente.
#[async_trait]
pub trait DeliverableProvider: Send + Sync + 'static {
    /// Lista os arquivos entregues.
    async fn list(&self) -> Result<Vec<DeliverableItem>, HostError>;
}

/// Provider das métricas e do toggle on/off do RTK (Rust Token Killer).
#[async_trait]
pub trait RtkMetricsProvider: Send + Sync {
    /// Devolve o snapshot JSON de eficiência e tokens do RTK.
    async fn metrics(&self) -> Result<serde_json::Value, HostError>;
    /// Liga ou desliga o RTK em tempo de execução e devolve o novo snapshot.
    async fn set_enabled(&self, enabled: bool) -> Result<serde_json::Value, HostError>;
    /// Zera os contadores acumulados e devolve o snapshot atualizado.
    async fn reset(&self) -> Result<serde_json::Value, HostError>;
}

/// Implementação padrão em memória de [`RtkMetricsProvider`].
#[derive(Debug)]
pub struct InMemoryRtkMetricsProvider {
    enabled: std::sync::atomic::AtomicBool,
}

impl Default for InMemoryRtkMetricsProvider {
    fn default() -> Self {
        Self {
            enabled: std::sync::atomic::AtomicBool::new(true),
        }
    }
}

#[async_trait]
impl RtkMetricsProvider for InMemoryRtkMetricsProvider {
    async fn metrics(&self) -> Result<serde_json::Value, HostError> {
        let enabled = self.enabled.load(std::sync::atomic::Ordering::Relaxed);
        Ok(serde_json::json!({
            "enabled": enabled,
            "commandsTotal": 0,
            "commandsCompressed": 0,
            "originalChars": 0,
            "compressedChars": 0,
            "savedChars": 0,
            "estimatedOriginalTokens": 0,
            "estimatedCompressedTokens": 0,
            "estimatedTokensSaved": 0,
            "efficiencyPercent": 0.0,
            "byCategory": {}
        }))
    }

    async fn set_enabled(&self, enabled: bool) -> Result<serde_json::Value, HostError> {
        self.enabled
            .store(enabled, std::sync::atomic::Ordering::Relaxed);
        self.metrics().await
    }

    async fn reset(&self) -> Result<serde_json::Value, HostError> {
        self.metrics().await
    }
}

/// Dependências montadas pelo host.
#[derive(Clone)]
pub struct HostDependencies {
    pub sessions: Arc<dyn SessionProvider>,
    pub agent: Arc<dyn AgentLauncher>,
    pub models: Arc<dyn ModelProvider>,
    pub approvals: Arc<dyn ApprovalProvider>,
    /// Publicador de eventos usado pelo host para reportar falhas do agent loop.
    pub publisher: Option<Arc<dyn EventPublisher>>,
    /// Canal das perguntas feitas ao usuário durante a execução do agente.
    pub questions: Option<Arc<dyn QuestionProvider>>,
    /// Provider das tarefas agendadas expostas por `GET /schedules`.
    pub schedules: Arc<dyn ScheduleProvider>,
    /// Provider dos entregáveis expostos por `GET /deliverables`.
    pub deliverables: Arc<dyn DeliverableProvider>,
}

impl HostDependencies {
    /// Implementação default, em memória, para desenvolvimento e testes.
    ///
    /// O agent default é um loop de eco: ele publica `agent.started`,
    /// `assistant.delta` e `agent.done`. Deve ser substituído pela integração
    /// com `novidia-agent`/`novidia-llm` quando esses crates existirem.
    pub fn in_memory() -> Self {
        let provider = Arc::new(InMemorySessionProvider::new());
        let publisher: Arc<dyn EventPublisher> = provider.clone();
        let sessions: Arc<dyn SessionProvider> = provider.clone();
        HostDependencies {
            sessions,
            agent: Arc::new(InMemoryAgent::new(provider.clone(), publisher.clone())),
            models: Arc::new(InMemoryModels::default()),
            approvals: Arc::new(InMemoryApprovals::new()),
            publisher: Some(publisher),
            questions: None,
            schedules: Arc::new(InMemorySchedules::default()),
            deliverables: Arc::new(InMemoryDeliverables),
        }
    }
}

impl Default for HostDependencies {
    fn default() -> Self {
        HostDependencies::in_memory()
    }
}

const EVENT_CHANNEL_CAPACITY: usize = 1024;

/// Sessões, mensagens e eventos mantidos apenas em memória.
#[derive(Clone)]
pub struct InMemorySessionProvider {
    inner: Arc<Inner>,
}

struct Inner {
    sessions: Mutex<HashMap<String, SessionRecord>>,
    logs: Mutex<HashMap<String, EventLog>>,
    tx: broadcast::Sender<SessionEvent>,
}

struct SessionRecord {
    summary: SessionSummary,
    messages: Vec<Message>,
    pending_approval: Option<crate::model::PendingApproval>,
}

struct EventLog {
    events: VecDeque<SessionEvent>,
    next_id: u64,
}

impl Default for InMemorySessionProvider {
    fn default() -> Self {
        Self::new()
    }
}

impl InMemorySessionProvider {
    /// Cria um provider vazio.
    pub fn new() -> Self {
        let (tx, _rx) = broadcast::channel(EVENT_CHANNEL_CAPACITY);
        InMemorySessionProvider {
            inner: Arc::new(Inner {
                sessions: Mutex::new(HashMap::new()),
                logs: Mutex::new(HashMap::new()),
                tx,
            }),
        }
    }

    fn lock_sessions(&self) -> std::sync::MutexGuard<'_, HashMap<String, SessionRecord>> {
        self.inner
            .sessions
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn lock_logs(&self) -> std::sync::MutexGuard<'_, HashMap<String, EventLog>> {
        self.inner
            .logs
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

#[async_trait]
impl SessionProvider for InMemorySessionProvider {
    async fn create(&self, request: CreateSessionRequest) -> Result<SessionSummary, HostError> {
        let now = now_timestamp();
        let id = uuid::Uuid::new_v4().to_string();
        let title = request
            .title
            .filter(|title| !title.trim().is_empty())
            .unwrap_or_else(|| "Nova sessão".to_string());
        let summary = SessionSummary {
            id: id.clone(),
            title,
            model: request.model,
            workspace: request.workspace,
            state: SessionState::Idle,
            pinned: false,
            archived: false,
            created_at: now.clone(),
            updated_at: now,
            message_count: 0,
        };
        let mut sessions = self.lock_sessions();
        sessions.insert(
            id.clone(),
            SessionRecord {
                summary: summary.clone(),
                messages: Vec::new(),
                pending_approval: None,
            },
        );
        Ok(summary)
    }

    async fn list(&self) -> Result<Vec<SessionSummary>, HostError> {
        let sessions = self.lock_sessions();
        let mut list: Vec<SessionSummary> = sessions
            .values()
            .map(|record| record.summary.clone())
            .collect();
        list.sort_by(|left, right| right.updated_at.cmp(&left.updated_at));
        Ok(list)
    }

    async fn get(&self, id: &str) -> Result<SessionDetail, HostError> {
        let sessions = self.lock_sessions();
        let record = sessions
            .get(id)
            .ok_or_else(|| HostError::NotFound(id.to_string()))?;
        Ok(SessionDetail {
            summary: record.summary.clone(),
            messages: record.messages.clone(),
            pending_approval: record.pending_approval.clone(),
        })
    }

    async fn cancel(&self, id: &str) -> Result<SessionSummary, HostError> {
        let mut sessions = self.lock_sessions();
        let record = sessions
            .get_mut(id)
            .ok_or_else(|| HostError::NotFound(id.to_string()))?;
        record.summary.state = SessionState::Cancelled;
        record.summary.updated_at = now_timestamp();
        Ok(record.summary.clone())
    }

    async fn update(
        &self,
        id: &str,
        request: UpdateSessionRequest,
    ) -> Result<SessionSummary, HostError> {
        let mut sessions = self.lock_sessions();
        let record = sessions
            .get_mut(id)
            .ok_or_else(|| HostError::NotFound(id.to_string()))?;
        if let Some(title) = request.title {
            record.summary.title = title;
        }
        if let Some(workspace) = request.workspace {
            record.summary.workspace = if workspace.trim().is_empty() {
                None
            } else {
                Some(workspace)
            };
        }
        if let Some(pinned) = request.pinned {
            record.summary.pinned = pinned;
        }
        if let Some(archived) = request.archived {
            record.summary.archived = archived;
        }
        record.summary.updated_at = now_timestamp();
        Ok(record.summary.clone())
    }

    async fn delete(&self, id: &str) -> Result<(), HostError> {
        let mut sessions = self.lock_sessions();
        if sessions.remove(id).is_none() {
            return Err(HostError::NotFound(id.to_string()));
        }
        self.lock_logs().remove(id);
        Ok(())
    }

    async fn set_state(&self, id: &str, state: SessionState) -> Result<(), HostError> {
        let mut sessions = self.lock_sessions();
        let record = sessions
            .get_mut(id)
            .ok_or_else(|| HostError::NotFound(id.to_string()))?;
        record.summary.state = state;
        record.summary.updated_at = now_timestamp();
        Ok(())
    }

    async fn append_message(&self, id: &str, message: Message) -> Result<(), HostError> {
        let mut sessions = self.lock_sessions();
        let record = sessions
            .get_mut(id)
            .ok_or_else(|| HostError::NotFound(id.to_string()))?;
        if message.role == "user"
            && (record.summary.title.trim().is_empty() || record.summary.title == "Nova sessão")
        {
            let derived = derive_session_title(&message.text);
            if !derived.is_empty() {
                record.summary.title = derived;
            }
        }
        record.messages.push(message);
        record.summary.message_count = record.messages.len();
        record.summary.updated_at = now_timestamp();
        Ok(())
    }

    fn subscribe(&self, session_id: &str, after: Option<u64>) -> Result<EventStream, HostError> {
        if !self.lock_sessions().contains_key(session_id) {
            return Err(HostError::NotFound(session_id.to_string()));
        }
        // Assina antes do snapshot para não perder eventos publicados entre as
        // duas operações; a monotonia do `id` remove as repetições.
        let receiver = self.inner.tx.subscribe();
        let replay: Vec<SessionEvent> = {
            let logs = self.lock_logs();
            logs.get(session_id)
                .map(|log| {
                    log.events
                        .iter()
                        .filter(|event| after.is_none_or(|cursor| event.id > cursor))
                        .cloned()
                        .collect()
                })
                .unwrap_or_default()
        };
        let last_id = replay
            .last()
            .map(|event| event.id)
            .unwrap_or_else(|| after.unwrap_or(0));
        let session = session_id.to_string();
        let live = BroadcastStream::new(receiver).filter_map(move |received| {
            futures::future::ready(match received {
                Ok(event) if event.session_id == session && event.id > last_id => Some(event),
                _ => None,
            })
        });
        Ok(Box::pin(futures::stream::iter(replay).chain(live)))
    }

    fn subscribe_all(&self) -> Option<EventStream> {
        let receiver = self.inner.tx.subscribe();
        let live = BroadcastStream::new(receiver)
            .filter_map(|received| futures::future::ready(received.ok()));
        Some(Box::pin(live))
    }
}

#[async_trait]
impl EventPublisher for InMemorySessionProvider {
    async fn publish(
        &self,
        session_id: &str,
        kind: &str,
        data: Value,
    ) -> Result<SessionEvent, HostError> {
        let event = {
            let mut logs = self.lock_logs();
            let log = logs.entry(session_id.to_string()).or_insert(EventLog {
                events: VecDeque::new(),
                next_id: 0,
            });
            log.next_id += 1;
            let event = SessionEvent {
                id: log.next_id,
                session_id: session_id.to_string(),
                kind: kind.to_string(),
                data,
                created_at: now_timestamp(),
            };
            log.events.push_back(event.clone());
            event
        };
        let _ = self.inner.tx.send(event.clone());
        Ok(event)
    }
}

/// Agent loop de eco, usado como implementação default.
pub struct InMemoryAgent {
    sessions: Arc<InMemorySessionProvider>,
    publisher: Arc<dyn EventPublisher>,
}

impl InMemoryAgent {
    /// Cria o agent default com o provider de sessões e o publicador de eventos.
    pub fn new(sessions: Arc<InMemorySessionProvider>, publisher: Arc<dyn EventPublisher>) -> Self {
        InMemoryAgent {
            sessions,
            publisher,
        }
    }
}

#[async_trait]
impl AgentLauncher for InMemoryAgent {
    async fn launch(&self, session_id: &str, message: UserMessage) -> Result<(), HostError> {
        self.publisher
            .publish(
                session_id,
                "agent.started",
                serde_json::json!({ "messageId": message.id }),
            )
            .await?;
        self.publisher
            .publish(
                session_id,
                "assistant.delta",
                serde_json::json!({ "text": message.text }),
            )
            .await?;
        self.publisher
            .publish(session_id, "agent.done", serde_json::json!({}))
            .await?;
        self.sessions
            .set_state(session_id, SessionState::Completed)
            .await?;
        Ok(())
    }

    async fn continue_session(
        &self,
        session_id: &str,
        _model: Option<String>,
        _plan_mode: bool,
    ) -> Result<(), HostError> {
        self.publisher
            .publish(
                session_id,
                "agent.started",
                serde_json::json!({ "messageId": "" }),
            )
            .await?;
        self.publisher
            .publish(session_id, "agent.done", serde_json::json!({}))
            .await?;
        self.sessions
            .set_state(session_id, SessionState::Completed)
            .await?;
        Ok(())
    }

    async fn btw(&self, session_id: &str, request: BtwRequest) -> Result<BtwResponse, HostError> {
        let detail = self.sessions.get(session_id).await?;
        let model = request
            .model
            .or(detail.summary.model)
            .unwrap_or_else(|| "default".to_owned());
        Ok(BtwResponse {
            answer: format!("btw: {}", request.question.trim()),
            model: Some(model),
        })
    }
}

/// Lista de modelos de exemplo.
#[derive(Default)]
pub struct InMemoryModels {
    models: Vec<ModelInfo>,
}

#[async_trait]
impl ModelProvider for InMemoryModels {
    async fn list(&self) -> Result<Vec<ModelInfo>, HostError> {
        if self.models.is_empty() {
            return Ok(vec![ModelInfo {
                id: "default".to_string(),
                name: "Default".to_string(),
                provider: "novidia".to_string(),
                default_model: true,
            }]);
        }
        Ok(self.models.clone())
    }
}

/// Registro de aprovações de tools.
#[derive(Default)]
pub struct InMemoryApprovals {
    decisions: Mutex<Vec<ApprovalOutcome>>,
    mode: std::sync::RwLock<ApprovalMode>,
}

impl InMemoryApprovals {
    /// Cria um registro vazio.
    pub fn new() -> Self {
        Self::default()
    }

    /// Devolve as decisões registradas até agora.
    pub fn decisions(&self) -> Vec<ApprovalOutcome> {
        self.decisions
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }
}

/// Provider de tarefas agendadas em memória.
#[derive(Default)]
pub struct InMemorySchedules {
    items: Mutex<Vec<ScheduleItem>>,
}

#[async_trait]
impl ScheduleProvider for InMemorySchedules {
    async fn list(&self) -> Result<Vec<ScheduleItem>, HostError> {
        Ok(self
            .items
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone())
    }

    async fn create(
        &self,
        input: crate::model::CreateScheduleInput,
    ) -> Result<ScheduleItem, HostError> {
        let prompt = input.prompt.trim().to_string();
        if prompt.is_empty() {
            return Err(HostError::Invalid(
                "o prompt da tarefa não pode ser vazio".to_string(),
            ));
        }
        let title = input
            .title
            .as_deref()
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| derive_session_title(&prompt));
        let item = ScheduleItem {
            id: uuid::Uuid::new_v4().to_string(),
            title,
            prompt,
            status: crate::model::ScheduleStatus::Active,
            rule: input.rule,
            scheduled_at: None,
            created_at: Some(now_timestamp()),
            session_id: input.session_id,
        };
        self.items
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(0, item.clone());
        Ok(item)
    }

    async fn cancel(&self, id: &str) -> Result<(), HostError> {
        let mut items = self
            .items
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let before = items.len();
        items.retain(|item| item.id != id);
        if items.len() == before {
            return Err(HostError::NotFound(id.to_string()));
        }
        Ok(())
    }

    async fn toggle_pause(&self, id: &str, paused: bool) -> Result<(), HostError> {
        let mut items = self
            .items
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let Some(item) = items.iter_mut().find(|item| item.id == id) else {
            return Err(HostError::NotFound(id.to_string()));
        };
        item.status = if paused {
            crate::model::ScheduleStatus::Paused
        } else {
            crate::model::ScheduleStatus::Active
        };
        Ok(())
    }

    async fn run_now(&self, id: &str) -> Result<(), HostError> {
        let items = self
            .items
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if !items.iter().any(|item| item.id == id) {
            return Err(HostError::NotFound(id.to_string()));
        }
        Ok(())
    }
}

/// Provider de entregáveis vazio, usado por padrão.
#[derive(Default)]
pub struct InMemoryDeliverables;

#[async_trait]
impl DeliverableProvider for InMemoryDeliverables {
    async fn list(&self) -> Result<Vec<DeliverableItem>, HostError> {
        Ok(Vec::new())
    }
}

#[async_trait]
impl ApprovalProvider for InMemoryApprovals {
    async fn approval_mode(&self) -> ApprovalMode {
        *self
            .mode
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    async fn set_approval_mode(&self, mode: ApprovalMode) -> Result<ApprovalMode, HostError> {
        *self
            .mode
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = mode;
        Ok(mode)
    }

    async fn approve(
        &self,
        tool: &str,
        request: ApproveToolRequest,
    ) -> Result<ApprovalOutcome, HostError> {
        let approved = request.effective_approved();
        if approved && request.session_id.is_none() && request.approval_id.is_none() {
            return Err(HostError::Invalid(
                "aprovação exige sessionId ou approvalId".to_string(),
            ));
        }
        let outcome = ApprovalOutcome {
            tool: tool.to_string(),
            approval_id: request.approval_id,
            session_id: request.session_id,
            approved,
            decision: request.decision,
        };
        self.decisions
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push(outcome.clone());
        Ok(outcome)
    }
}

fn derive_session_title(text: &str) -> String {
    let first_line = text
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or_default();
    let cleaned = first_line
        .trim_start_matches(['#', '*', '-', '>', '`', ' '])
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if cleaned.is_empty() {
        return String::new();
    }
    const MAX_CHARS: usize = 42;
    if cleaned.chars().count() <= MAX_CHARS {
        return cleaned;
    }
    let mut prefix: String = cleaned.chars().take(MAX_CHARS).collect();
    if let Some(last_space) = prefix.rfind(' ')
        && last_space >= 12
    {
        prefix.truncate(last_space);
    }
    format!("{}…", prefix.trim_end())
}
