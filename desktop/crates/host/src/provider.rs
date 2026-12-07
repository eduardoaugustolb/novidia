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
    AnswerQuestionRequest, ApprovalOutcome, ApproveToolRequest, CreateSessionRequest,
    DeliverableItem, Message, ModelInfo, PendingApproval, PendingQuestion, ScheduleItem,
    SessionDetail, SessionEvent, SessionState, SessionSummary, UserMessage, now_timestamp,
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

/// Lista as tarefas agendadas conhecidas pelo harness.
#[async_trait]
pub trait ScheduleProvider: Send + Sync + 'static {
    /// Lista as tarefas agendadas.
    async fn list(&self) -> Result<Vec<ScheduleItem>, HostError>;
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
            schedules: Arc::new(InMemorySchedules),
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

/// Provider de tarefas agendadas vazio, usado por padrão.
#[derive(Default)]
pub struct InMemorySchedules;

#[async_trait]
impl ScheduleProvider for InMemorySchedules {
    async fn list(&self) -> Result<Vec<ScheduleItem>, HostError> {
        Ok(Vec::new())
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
    async fn approve(
        &self,
        tool: &str,
        request: ApproveToolRequest,
    ) -> Result<ApprovalOutcome, HostError> {
        if request.approved && request.session_id.is_none() && request.approval_id.is_none() {
            return Err(HostError::Invalid(
                "aprovação exige sessionId ou approvalId".to_string(),
            ));
        }
        let outcome = ApprovalOutcome {
            tool: tool.to_string(),
            approval_id: request.approval_id,
            session_id: request.session_id,
            approved: request.approved,
        };
        self.decisions
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push(outcome.clone());
        Ok(outcome)
    }
}
