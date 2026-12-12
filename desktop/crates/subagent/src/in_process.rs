//! Provider que executa o subagente no mesmo processo, com `novidia-agent`.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use async_trait::async_trait;
use novidia_agent::{
    AgentLoop, AgentLoopConfig, ApprovalPolicy, CancellationToken, ChatMessage, ChatProvider,
    ContentBlock, FinishReason, MemorySession, Role, RunOutcome, SessionEvent, SessionSink,
    ToolRegistry,
};
use tokio::sync::{Mutex, mpsc};

use crate::error::SubagentError;
use crate::provider::{SubagentExecution, SubagentProvider, SubagentStartRequest};
use crate::types::{SubagentResult, SubagentStatus};

/// Declaração de escopo fixa entregue a todo subagente delegado.
///
/// Equivale ao contexto de delegação do harness original: o escopo do filho é
/// congelado na delegação e as mensagens de outros agentes são atribuídas.
pub const SUBAGENT_DELEGATION_CONTEXT: &str = "You are a delegated subagent: your permission scope was fixed when you were started and cannot be widened from inside this session — operations that require approval are rejected automatically. When the task needs access beyond that scope, do not retry the denied operation; state the limitation in your reply so the delegating agent can handle it. Messages from other agents begin with \"Agent <name> sent a message:\". Other user messages come from the human user, who reads this conversation directly. You can still message other agents to coordinate, but answer the human user in your reply.";

/// Configuração do provider in-process.
#[derive(Clone)]
pub struct InProcessConfig {
    /// Provider de LLM usado pelo `AgentLoop` do filho.
    pub provider: Arc<dyn ChatProvider>,
    /// Tools disponibilizadas ao filho.
    pub tools: ToolRegistry,
    /// Modelo padrão do filho; a requisição pode sobrepor.
    pub model: Option<String>,
    /// Prompt de sistema do filho; por padrão usa o contexto de delegação.
    pub system_prompt: Option<String>,
    /// Número máximo de rodadas de LLM por turno do filho.
    pub max_iterations: usize,
    /// Política de aprovação do filho; por padrão falha fechada.
    pub approval_policy: ApprovalPolicy,
}

impl InProcessConfig {
    /// Cria a configuração com o provider de LLM informado.
    pub fn new(provider: Arc<dyn ChatProvider>) -> Self {
        Self {
            provider,
            tools: ToolRegistry::new(),
            model: None,
            system_prompt: None,
            max_iterations: 48,
            approval_policy: ApprovalPolicy::AlwaysAsk,
        }
    }
}

/// Provider que roda o filho no mesmo processo.
///
/// O filho recebe uma sessão própria: o pai nunca enxerga o histórico
/// interno dele, apenas o resultado final.
pub struct InProcessProvider {
    config: InProcessConfig,
}

impl InProcessProvider {
    /// Cria o provider com a configuração padrão.
    pub fn new(provider: Arc<dyn ChatProvider>) -> Self {
        Self {
            config: InProcessConfig::new(provider),
        }
    }

    /// Cria o provider com uma configuração explícita.
    pub fn with_config(config: InProcessConfig) -> Self {
        Self { config }
    }

    /// Define as tools do filho.
    pub fn with_tools(mut self, tools: ToolRegistry) -> Self {
        self.config.tools = tools;
        self
    }

    /// Define o modelo padrão do filho.
    pub fn with_model(mut self, model: impl Into<String>) -> Self {
        self.config.model = Some(model.into());
        self
    }

    /// Define o prompt de sistema do filho.
    pub fn with_system_prompt(mut self, prompt: impl Into<String>) -> Self {
        self.config.system_prompt = Some(prompt.into());
        self
    }
}

#[async_trait]
impl SubagentProvider for InProcessProvider {
    fn name(&self) -> &str {
        "spawn"
    }

    async fn start(
        &self,
        request: SubagentStartRequest,
    ) -> Result<Box<dyn SubagentExecution>, SubagentError> {
        let session = Arc::new(MemorySession::new());
        let system_prompt = self
            .config
            .system_prompt
            .clone()
            .unwrap_or_else(|| SUBAGENT_DELEGATION_CONTEXT.to_owned());
        session
            .append(ChatMessage::system(system_prompt))
            .await
            .map_err(|error| SubagentError::Provider(self.name().to_owned(), error.to_string()))?;

        let (inbox_tx, inbox_rx) = mpsc::unbounded_channel::<String>();
        let (result_tx, result_rx) =
            mpsc::unbounded_channel::<Result<SubagentResult, SubagentError>>();
        let inner = Arc::new(InProcessInner {
            session: Arc::clone(&session),
            status: std::sync::Mutex::new(SubagentStatus::Running),
            child_id: request.child_id.clone(),
            label: request.label.clone(),
            inbox: Mutex::new(Some(inbox_tx)),
            current: Mutex::new(None),
            results: Mutex::new(result_rx),
            interrupted: AtomicBool::new(false),
        });

        let task_inner = Arc::clone(&inner);
        let config = self.config.clone();
        tokio::spawn(async move {
            run_child(config, session, request, inbox_rx, result_tx, task_inner).await;
        });

        Ok(Box::new(InProcessExecution { inner }))
    }
}

struct InProcessInner {
    session: Arc<MemorySession>,
    status: std::sync::Mutex<SubagentStatus>,
    child_id: String,
    label: String,
    inbox: Mutex<Option<mpsc::UnboundedSender<String>>>,
    current: Mutex<Option<CancellationToken>>,
    results: Mutex<mpsc::UnboundedReceiver<Result<SubagentResult, SubagentError>>>,
    interrupted: AtomicBool,
}

struct InProcessExecution {
    inner: Arc<InProcessInner>,
}

#[async_trait]
impl SubagentExecution for InProcessExecution {
    fn status(&self) -> Option<SubagentStatus> {
        self.inner.status.lock().ok().map(|status| *status)
    }

    fn activity(&self) -> String {
        let events = self.inner.session.events();
        let mut activity = String::new();
        for event in &events[events.len().saturating_sub(512)..] {
            match event {
                SessionEvent::TextDelta { text } => activity.push_str(text),
                SessionEvent::ToolCall { call } => {
                    activity.push_str(&format!("\n→ {}\n", call.name));
                }
                SessionEvent::ToolResult { result } => {
                    activity.push_str(if result.is_error {
                        "Tool failed\n"
                    } else {
                        "Tool finished\n"
                    });
                }
                SessionEvent::Error { message } => activity.push_str(message),
                _ => {}
            }
        }
        let mut start = activity.len().saturating_sub(24_000);
        while !activity.is_char_boundary(start) {
            start += 1;
        }
        activity.drain(..start);
        activity
    }

    async fn wait_turn(&self) -> Result<SubagentResult, SubagentError> {
        let mut results = self.inner.results.lock().await;
        match results.recv().await {
            Some(result) => result,
            None => Err(SubagentError::Cancelled),
        }
    }

    async fn interrupt(&self) -> Result<(), SubagentError> {
        let current = self.inner.current.lock().await;
        if self.status().is_some_and(SubagentStatus::is_terminal) {
            return Ok(());
        }
        self.inner.interrupted.store(true, Ordering::SeqCst);
        if let Some(token) = current.as_ref() {
            token.cancel();
        }
        Ok(())
    }

    async fn send_message(&self, text: &str) -> Result<(), SubagentError> {
        let inbox = self.inner.inbox.lock().await;
        let sender = inbox.as_ref().ok_or_else(|| {
            SubagentError::Provider("spawn".to_owned(), "child inbox closed".to_owned())
        })?;
        sender.send(text.to_owned()).map_err(|_| {
            SubagentError::Provider("spawn".to_owned(), "child inbox closed".to_owned())
        })
    }
}

async fn run_child(
    config: InProcessConfig,
    session: Arc<MemorySession>,
    request: SubagentStartRequest,
    mut inbox: mpsc::UnboundedReceiver<String>,
    results: mpsc::UnboundedSender<Result<SubagentResult, SubagentError>>,
    inner: Arc<InProcessInner>,
) {
    let mut pending = request.task.clone();
    loop {
        let message = match pending.take() {
            Some(message) => Some(message),
            None => inbox.recv().await,
        };
        let Some(message) = message else {
            break;
        };

        if let Ok(mut status) = inner.status.lock() {
            *status = SubagentStatus::Running;
        }
        let framed = format!("Agent {} sent a message: {message}", request.parent_id);
        if session
            .append(ChatMessage::new(
                Role::User,
                vec![ContentBlock::text(framed)],
            ))
            .await
            .is_err()
        {
            break;
        }

        let model = request.model.clone().or_else(|| config.model.clone());
        let agent_loop = AgentLoop::new(
            Arc::clone(&session) as Arc<dyn SessionSink>,
            Arc::clone(&config.provider),
            config.tools.clone(),
            config.approval_policy.clone(),
        )
        .with_config(AgentLoopConfig {
            model,
            max_iterations: config.max_iterations,
            ..AgentLoopConfig::default()
        });

        let token = agent_loop.cancellation_token();
        {
            let mut current = inner.current.lock().await;
            *current = Some(token.clone());
        }
        if inner.interrupted.load(Ordering::SeqCst) {
            token.cancel();
        }

        let started = Instant::now();
        let outcome = tokio::select! {
            biased;
            _ = token.cancelled() => Ok(RunOutcome {
                reason: FinishReason::Cancelled,
                iterations: 0,
                final_message: None,
            }),
            outcome = agent_loop.run() => outcome,
        };
        let duration_ms = started.elapsed().as_millis() as u64;
        let mut current = inner.current.lock().await;
        *current = None;

        let result = match outcome {
            Ok(outcome) => match outcome.reason {
                FinishReason::Completed => SubagentResult {
                    child_id: inner.child_id.clone(),
                    label: inner.label.clone(),
                    output: outcome
                        .final_message
                        .map(|message| message.text())
                        .unwrap_or_default(),
                    status: SubagentStatus::Completed,
                    duration_ms,
                    error: None,
                },
                FinishReason::Cancelled => SubagentResult {
                    child_id: inner.child_id.clone(),
                    label: inner.label.clone(),
                    output: String::new(),
                    status: if inner.interrupted.swap(false, Ordering::SeqCst) {
                        SubagentStatus::Interrupted
                    } else {
                        SubagentStatus::Cancelled
                    },
                    duration_ms,
                    error: Some("subagent cancelled".to_owned()),
                },
                FinishReason::MaxIterations | FinishReason::ToolLoop => SubagentResult {
                    child_id: inner.child_id.clone(),
                    label: inner.label.clone(),
                    output: outcome.final_message.map(|message| message.text()).unwrap_or_default(),
                    status: SubagentStatus::Failed,
                    duration_ms,
                    error: Some(if outcome.reason == FinishReason::ToolLoop {
                        "subagent stopped after repeated tool calls".to_owned()
                    } else {
                        "subagent iteration budget exhausted".to_owned()
                    }),
                },
            },
            Err(error) => SubagentResult {
                child_id: inner.child_id.clone(),
                label: inner.label.clone(),
                output: String::new(),
                status: SubagentStatus::Failed,
                duration_ms,
                error: Some(error.to_string()),
            },
        };

        if result.status == SubagentStatus::Failed
            && let Some(message) = &result.error
        {
            let _ = session
                .emit(SessionEvent::Error {
                    message: format!("\n{message}\n"),
                })
                .await;
        }
        inner.interrupted.store(false, Ordering::SeqCst);
        if let Ok(mut status) = inner.status.lock() {
            *status = result.status;
        }
        drop(current);

        if results.send(Ok(result)).is_err() {
            break;
        }
    }
}
