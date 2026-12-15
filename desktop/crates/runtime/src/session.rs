use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use crate::approvals::PendingApprovalRegistry;
use crate::harness_features::DiffRecorder;
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use futures::StreamExt;
use ivvo_agent::CancellationToken;
use ivvo_agent::session::{SessionError, SessionSink};
use ivvo_agent::types::{ChatMessage, ContentBlock, Role, SessionEvent, ToolCallResult};
use ivvo_host::{
    CreateSessionRequest, EventPublisher, EventStream, HostError, Message,
    MessageBlock as HostMessageBlock, SessionDetail, SessionDiffsResponse,
    SessionEvent as HostSessionEvent, SessionProvider, SessionState as HostSessionState,
    SessionSummary, UpdateSessionRequest, format_tool_natural_summary,
};
use ivvo_session::{
    CreateSessionOptions, Message as StoreMessage, MessageBlock, MessageRole, SessionEventKind,
    SessionState as StoreSessionState, SessionStore, UpdateSessionOptions,
};
use serde_json::Value;
use tokio::sync::broadcast;

const EVENT_CHANNEL_CAPACITY: usize = 2048;
static MESSAGE_SEQUENCE: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Default)]
pub struct CancellationRegistry {
    inner: Arc<Mutex<HashMap<String, CancellationToken>>>,
}

impl CancellationRegistry {
    pub fn register(&self, session_id: &str, token: CancellationToken) {
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(session_id.to_owned(), token);
    }

    pub fn cancel(&self, session_id: &str) -> bool {
        let token = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(session_id);
        if let Some(token) = token {
            token.cancel();
            true
        } else {
            false
        }
    }
}

#[derive(Clone)]
pub struct StoreSessionProvider {
    store: SessionStore,
    sender: broadcast::Sender<HostSessionEvent>,
    logs: Arc<Mutex<HashMap<String, VecDeque<HostSessionEvent>>>>,
    next_ids: Arc<Mutex<HashMap<String, u64>>>,
    cancellations: CancellationRegistry,
    approvals: PendingApprovalRegistry,
    diffs: DiffRecorder,
}

impl StoreSessionProvider {
    pub fn new(store: SessionStore, cancellations: CancellationRegistry) -> Self {
        let (sender, _) = broadcast::channel(EVENT_CHANNEL_CAPACITY);
        Self {
            store,
            sender,
            logs: Arc::new(Mutex::new(HashMap::new())),
            next_ids: Arc::new(Mutex::new(HashMap::new())),
            cancellations,
            approvals: PendingApprovalRegistry::default(),
            diffs: DiffRecorder::default(),
        }
    }

    pub fn with_approvals(mut self, approvals: PendingApprovalRegistry) -> Self {
        self.approvals = approvals;
        self
    }

    pub fn with_diffs(mut self, diffs: DiffRecorder) -> Self {
        self.diffs = diffs;
        self
    }

    pub fn store(&self) -> &SessionStore {
        &self.store
    }

    pub fn cancellations(&self) -> &CancellationRegistry {
        &self.cancellations
    }

    pub fn publisher(&self) -> SessionEventPublisher {
        SessionEventPublisher::new(
            self.store.clone(),
            self.sender.clone(),
            Arc::clone(&self.logs),
            Arc::clone(&self.next_ids),
        )
    }

    /// Um receptor dos eventos publicados pelo harness.
    ///
    /// Usado pelo gateway remoto para republicar os eventos das sessões no
    /// stream SSE do protocolo remoto.
    pub fn event_receiver(&self) -> broadcast::Receiver<HostSessionEvent> {
        self.sender.subscribe()
    }

    fn host_error(error: ivvo_session::SessionError) -> HostError {
        match error {
            ivvo_session::SessionError::SessionNotFound(id) => HostError::NotFound(id),
            other => HostError::Internal(other.to_string()),
        }
    }

    fn host_state(state: StoreSessionState) -> HostSessionState {
        match state {
            StoreSessionState::Active | StoreSessionState::Idle => HostSessionState::Idle,
            StoreSessionState::AwaitingApproval => HostSessionState::WaitingApproval,
            StoreSessionState::Error => HostSessionState::Failed,
            StoreSessionState::Terminated => HostSessionState::Cancelled,
        }
    }

    fn store_state(state: HostSessionState) -> StoreSessionState {
        match state {
            HostSessionState::Idle => StoreSessionState::Idle,
            HostSessionState::Running => StoreSessionState::Active,
            HostSessionState::WaitingApproval => StoreSessionState::AwaitingApproval,
            HostSessionState::Cancelled => StoreSessionState::Terminated,
            HostSessionState::Completed => StoreSessionState::Idle,
            HostSessionState::Failed => StoreSessionState::Error,
        }
    }

    fn summary(session: &ivvo_session::Session) -> SessionSummary {
        SessionSummary {
            id: session.id.clone(),
            title: session
                .title
                .clone()
                .filter(|title| !title.trim().is_empty())
                .unwrap_or_else(|| "Nova sessão".to_owned()),
            model: session.model.clone(),
            workspace: session
                .working_directory
                .as_ref()
                .map(|path| path.to_string_lossy().into_owned()),
            state: Self::host_state(session.state),
            pinned: session.pinned,
            archived: session.archived,
            created_at: timestamp(session.created_at),
            updated_at: timestamp(session.updated_at),
            message_count: session.messages.len(),
        }
    }
}

#[async_trait]
impl SessionProvider for StoreSessionProvider {
    async fn create(&self, request: CreateSessionRequest) -> Result<SessionSummary, HostError> {
        let session = self
            .store
            .create_session(CreateSessionOptions {
                title: Some(
                    request
                        .title
                        .filter(|title| !title.trim().is_empty())
                        .unwrap_or_else(|| "Nova sessão".to_owned()),
                ),
                working_directory: request.workspace.map(std::path::PathBuf::from),
                model: request.model,
                state: Some(StoreSessionState::Idle),
                id: None,
            })
            .await
            .map_err(Self::host_error)?;
        Ok(Self::summary(&session))
    }

    async fn list(&self) -> Result<Vec<SessionSummary>, HostError> {
        let sessions = self.store.list_sessions().await.map_err(Self::host_error)?;
        Ok(sessions
            .into_iter()
            .map(|summary| SessionSummary {
                id: summary.id,
                title: summary
                    .title
                    .filter(|title| !title.trim().is_empty())
                    .unwrap_or_else(|| "Nova sessão".to_owned()),
                model: summary.model,
                workspace: summary
                    .working_directory
                    .map(|path| path.to_string_lossy().into_owned()),
                state: Self::host_state(summary.state),
                pinned: summary.pinned,
                archived: summary.archived,
                created_at: timestamp(summary.created_at),
                updated_at: timestamp(summary.updated_at),
                message_count: summary.message_count,
            })
            .collect())
    }

    async fn get(&self, id: &str) -> Result<SessionDetail, HostError> {
        let session = self
            .store
            .open_session(id)
            .await
            .map_err(Self::host_error)?;
        let messages = session
            .messages
            .iter()
            .map(|message| {
                let blocks = message
                    .blocks
                    .iter()
                    .map(|block| match block {
                        MessageBlock::Text { text } => {
                            HostMessageBlock::Text { text: text.clone() }
                        }
                        MessageBlock::Reasoning { text } => {
                            HostMessageBlock::Reasoning { text: text.clone() }
                        }
                        MessageBlock::ToolCall {
                            call_id,
                            name,
                            arguments,
                        } => HostMessageBlock::ToolCall {
                            call_id: call_id.clone(),
                            name: name.clone(),
                            arguments: arguments.clone(),
                            summary: Some(format_tool_natural_summary(name, arguments)),
                        },
                        MessageBlock::ToolResult {
                            call_id,
                            content,
                            is_error,
                        } => HostMessageBlock::ToolResult {
                            call_id: call_id.clone(),
                            content: content.clone(),
                            is_error: *is_error,
                        },
                    })
                    .collect();
                Message {
                    id: message.id.clone(),
                    role: message.role.as_str().to_owned(),
                    text: message
                        .blocks
                        .iter()
                        .filter_map(MessageBlock::text)
                        .collect::<Vec<_>>()
                        .join("\n"),
                    created_at: timestamp(message.created_at),
                    blocks,
                }
            })
            .collect();
        Ok(SessionDetail {
            summary: Self::summary(&session),
            messages,
            pending_approval: self.approvals.pending_for_session(id),
        })
    }

    async fn cancel(&self, id: &str) -> Result<SessionSummary, HostError> {
        self.cancellations.cancel(id);
        self.approvals.clear_session(id);
        self.store
            .set_state(id, StoreSessionState::Terminated)
            .await
            .map_err(Self::host_error)?;
        self.get(id).await.map(|detail| detail.summary)
    }

    async fn update(
        &self,
        id: &str,
        request: UpdateSessionRequest,
    ) -> Result<SessionSummary, HostError> {
        let options = UpdateSessionOptions {
            title: request.title,
            working_directory: request.workspace.map(|ws| {
                if ws.trim().is_empty() {
                    None
                } else {
                    Some(PathBuf::from(ws))
                }
            }),
            pinned: request.pinned,
            archived: request.archived,
        };
        let session = self
            .store
            .update_session(id, options)
            .await
            .map_err(Self::host_error)?;
        Ok(Self::summary(&session))
    }

    async fn delete(&self, id: &str) -> Result<(), HostError> {
        self.cancellations.cancel(id);
        self.approvals.clear_session(id);
        self.diffs.clear_session(id);
        self.store
            .delete_session(id)
            .await
            .map_err(Self::host_error)?;
        self.logs
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(id);
        Ok(())
    }

    async fn diffs(&self, id: &str) -> Result<SessionDiffsResponse, HostError> {
        self.store
            .open_session(id)
            .await
            .map_err(Self::host_error)?;
        Ok(self.diffs.for_session(id))
    }

    async fn set_state(&self, id: &str, state: HostSessionState) -> Result<(), HostError> {
        self.store
            .set_state(id, Self::store_state(state))
            .await
            .map_err(Self::host_error)
    }

    async fn append_message(&self, id: &str, message: Message) -> Result<(), HostError> {
        let role = match message.role.as_str() {
            "assistant" => MessageRole::Assistant,
            "system" => MessageRole::System,
            "tool" => MessageRole::Tool,
            _ => MessageRole::User,
        };
        if role == MessageRole::User {
            if let Ok(session) = self.store.open_session(id).await {
                let needs_title = session
                    .title
                    .as_deref()
                    .map(str::trim)
                    .is_none_or(|t| t.is_empty() || t == "Nova sessão");
                if needs_title {
                    let derived = derive_session_title(&message.text);
                    if !derived.is_empty() {
                        let _ = self.store.rename_session(id, derived).await;
                    }
                }
            }
        }
        self.store
            .append_message(
                id,
                StoreMessage::new(
                    message.id,
                    role,
                    vec![MessageBlock::Text { text: message.text }],
                ),
            )
            .await
            .map_err(Self::host_error)?;
        Ok(())
    }

    fn subscribe(&self, session_id: &str, after: Option<u64>) -> Result<EventStream, HostError> {
        let replay = {
            let logs = self
                .logs
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            logs.get(session_id)
                .map(|events| {
                    events
                        .iter()
                        .filter(|event| after.is_none_or(|cursor| event.id > cursor))
                        .cloned()
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default()
        };
        let last_id = replay
            .last()
            .map(|event| event.id)
            .unwrap_or_else(|| after.unwrap_or(0));
        let receiver = self.sender.subscribe();
        let session = session_id.to_owned();
        let live = futures::stream::unfold((receiver, last_id), move |(mut receiver, last_id)| {
            let session = session.clone();
            async move {
                loop {
                    match receiver.recv().await {
                        Ok(event) if event.session_id == session && event.id > last_id => {
                            let next_id = event.id;
                            return Some((event, (receiver, next_id)));
                        }
                        Ok(_) => continue,
                        Err(broadcast::error::RecvError::Lagged(_)) => continue,
                        Err(broadcast::error::RecvError::Closed) => return None,
                    }
                }
            }
        });
        Ok(Box::pin(futures::stream::iter(replay).chain(live)))
    }

    fn subscribe_all(&self) -> Option<EventStream> {
        let receiver = self.sender.subscribe();
        let live = futures::stream::unfold(receiver, |mut receiver| async move {
            loop {
                match receiver.recv().await {
                    Ok(event) => return Some((event, receiver)),
                    Err(broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(broadcast::error::RecvError::Closed) => return None,
                }
            }
        });
        Some(Box::pin(live))
    }
}

#[derive(Clone)]
pub struct SessionEventPublisher {
    store: SessionStore,
    sender: broadcast::Sender<HostSessionEvent>,
    logs: Arc<Mutex<HashMap<String, VecDeque<HostSessionEvent>>>>,
    next_ids: Arc<Mutex<HashMap<String, u64>>>,
}

impl SessionEventPublisher {
    pub fn new(
        store: SessionStore,
        sender: broadcast::Sender<HostSessionEvent>,
        logs: Arc<Mutex<HashMap<String, VecDeque<HostSessionEvent>>>>,
        next_ids: Arc<Mutex<HashMap<String, u64>>>,
    ) -> Self {
        Self {
            store,
            sender,
            logs,
            next_ids,
        }
    }

    async fn persist(&self, session_id: &str, kind: &str, data: &Value) {
        let event = match kind {
            "assistant.delta" => Some(SessionEventKind::TextDelta {
                message_id: data
                    .get("messageId")
                    .and_then(Value::as_str)
                    .unwrap_or("assistant")
                    .to_owned(),
                delta: data
                    .get("text")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
            }),
            "tool.called" => Some(SessionEventKind::ToolCalled {
                call_id: data
                    .get("id")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
                name: data
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
                arguments: data.get("arguments").cloned().unwrap_or(Value::Null),
            }),
            "agent.error" => Some(SessionEventKind::Error {
                message: data
                    .get("message")
                    .and_then(Value::as_str)
                    .unwrap_or("agent error")
                    .to_owned(),
            }),
            "agent.done" => Some(SessionEventKind::Terminated {
                reason: data
                    .get("reason")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
            }),
            _ => None,
        };
        if let Some(event) = event {
            let _ = self.store.append_event(session_id, event).await;
        }
    }
}

#[async_trait]
impl EventPublisher for SessionEventPublisher {
    async fn publish(
        &self,
        session_id: &str,
        kind: &str,
        data: Value,
    ) -> Result<HostSessionEvent, HostError> {
        self.persist(session_id, kind, &data).await;
        let id = {
            let mut ids = self
                .next_ids
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let next = ids.entry(session_id.to_owned()).or_insert(0);
            *next += 1;
            *next
        };
        let event = HostSessionEvent {
            id,
            session_id: session_id.to_owned(),
            kind: kind.to_owned(),
            data,
            created_at: timestamp(Utc::now()),
        };
        {
            let mut logs = self
                .logs
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let log = logs.entry(session_id.to_owned()).or_default();
            log.push_back(event.clone());
            while log.len() > EVENT_CHANNEL_CAPACITY {
                log.pop_front();
            }
        }
        let _ = self.sender.send(event.clone());
        Ok(event)
    }
}

pub struct StoreSessionSink {
    session_id: String,
    store: SessionStore,
    publisher: Arc<dyn EventPublisher>,
}

impl StoreSessionSink {
    pub fn new(
        session_id: impl Into<String>,
        store: SessionStore,
        publisher: Arc<dyn EventPublisher>,
    ) -> Self {
        Self {
            session_id: session_id.into(),
            store,
            publisher,
        }
    }
}

#[async_trait]
impl SessionSink for StoreSessionSink {
    async fn history(&self) -> Result<Arc<Vec<ChatMessage>>, SessionError> {
        let session = self
            .store
            .open_session(&self.session_id)
            .await
            .map_err(|error| SessionError::Read(error.to_string()))?;
        Ok(Arc::new(
            session
                .messages
                .iter()
                .map(store_to_agent_message)
                .collect(),
        ))
    }

    async fn append(&self, message: ChatMessage) -> Result<(), SessionError> {
        let role = match message.role {
            Role::System => MessageRole::System,
            Role::User => MessageRole::User,
            Role::Assistant => MessageRole::Assistant,
            Role::Tool => MessageRole::Tool,
        };
        let blocks = message
            .content
            .iter()
            .map(|block| match block {
                ContentBlock::Text { text } => MessageBlock::Text { text: text.clone() },
                ContentBlock::ToolCall { call } => MessageBlock::ToolCall {
                    call_id: call.id.clone(),
                    name: call.name.clone(),
                    arguments: call.arguments.clone(),
                },
                ContentBlock::ToolResult { result } => MessageBlock::ToolResult {
                    call_id: result.call_id.clone(),
                    content: result.text(),
                    is_error: result.is_error,
                },
            })
            .collect();
        self.store
            .append_message(
                &self.session_id,
                StoreMessage::new(
                    format!(
                        "message-{}-{}",
                        Utc::now().timestamp_nanos_opt().unwrap_or_default(),
                        MESSAGE_SEQUENCE.fetch_add(1, Ordering::Relaxed)
                    ),
                    role,
                    blocks,
                ),
            )
            .await
            .map_err(|error| SessionError::Write(error.to_string()))?;
        Ok(())
    }

    async fn replace_range(
        &self,
        range: std::ops::Range<usize>,
        _messages: Vec<ChatMessage>,
    ) -> Result<(), SessionError> {
        Err(SessionError::Write(format!(
            "replacing session range {range:?} is not supported by the persistent store"
        )))
    }

    async fn emit(&self, event: SessionEvent) -> Result<(), SessionError> {
        let (kind, data) = match event {
            SessionEvent::TextDelta { text } => {
                ("assistant.delta", serde_json::json!({ "text": text }))
            }
            SessionEvent::ToolCall { call } => {
                let summary = format_tool_natural_summary(&call.name, &call.arguments);
                (
                    "tool.called",
                    serde_json::json!({
                        "id": call.id,
                        "name": call.name,
                        "arguments": call.arguments,
                        "humanTitle": summary.human_title,
                        "humanDescription": summary.human_description,
                        "target": summary.target,
                        "riskLevel": summary.risk_level,
                        "diffStats": summary.diff_stats,
                    }),
                )
            }
            SessionEvent::ToolResult { result } => (
                "tool.result",
                serde_json::json!({
                    "id": result.call_id,
                    "isError": result.is_error,
                    "text": result.text(),
                }),
            ),
            SessionEvent::ApprovalRequested { request } => {
                let args = request.arguments.clone().unwrap_or(Value::Null);
                let summary = format_tool_natural_summary(&request.tool_name, &args);
                (
                    "approval.requested",
                    serde_json::json!({
                        "id": request.id,
                        "tool": request.tool_name,
                        "callId": request.call_id,
                        "arguments": args,
                        "humanTitle": summary.human_title,
                        "humanDescription": summary.human_description,
                        "target": summary.target,
                        "riskLevel": summary.risk_level,
                        "diffStats": summary.diff_stats,
                    }),
                )
            }
            SessionEvent::ApprovalResolved {
                request_id,
                decision,
            } => (
                "approval.resolved",
                serde_json::json!({ "id": request_id, "decision": decision }),
            ),
            SessionEvent::Finished { reason } => (
                "agent.finished",
                serde_json::json!({ "reason": format!("{reason:?}") }),
            ),
            SessionEvent::Error { message } => {
                ("agent.error", serde_json::json!({ "message": message }))
            }
        };
        self.publisher
            .publish(&self.session_id, kind, data)
            .await
            .map_err(|error| SessionError::Write(error.to_string()))?;
        Ok(())
    }
}

fn store_to_agent_message(message: &StoreMessage) -> ChatMessage {
    let role = match message.role {
        MessageRole::System => Role::System,
        MessageRole::User => Role::User,
        MessageRole::Assistant => Role::Assistant,
        MessageRole::Tool => Role::Tool,
    };
    let content = message
        .blocks
        .iter()
        .map(|block| match block {
            MessageBlock::Text { text } | MessageBlock::Reasoning { text } => {
                ContentBlock::Text { text: text.clone() }
            }
            MessageBlock::ToolCall {
                call_id,
                name,
                arguments,
            } => ContentBlock::ToolCall {
                call: ivvo_agent::types::ToolCall::new(call_id, name, arguments.clone()),
            },
            MessageBlock::ToolResult {
                call_id,
                content,
                is_error,
            } => ContentBlock::ToolResult {
                result: ToolCallResult {
                    call_id: call_id.clone(),
                    content: vec![ContentBlock::Text {
                        text: content.clone(),
                    }],
                    is_error: *is_error,
                    metadata: serde_json::Map::new(),
                },
            },
        })
        .collect();
    ChatMessage { role, content }
}

fn timestamp(time: DateTime<Utc>) -> String {
    time.to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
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
