//! Providers remotos: harness via `novidia-sdk` (HTTP/SSE) e via ACP.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use async_trait::async_trait;
use novidia_sdk::acp::{AcpClient, ContentBlock as AcpContentBlock};
use novidia_sdk::sse::decode_session_event;
use novidia_sdk::{CreateSessionRequest, Sdk};
use tokio::sync::{Mutex, broadcast, mpsc};

use crate::error::SubagentError;
use crate::provider::{SubagentExecution, SubagentProvider, SubagentStartRequest};
use crate::types::{SubagentResult, SubagentStatus};

/// Configuração do provider que fala com um harness remoto via HTTP/SSE.
#[derive(Clone)]
pub struct SdkProviderConfig {
    /// Cliente do harness remoto.
    pub sdk: Sdk,
    /// Modelo pedido ao host remoto.
    pub model: Option<String>,
    /// Diretório de trabalho da sessão remota.
    pub workspace: Option<String>,
    /// Título da sessão remota criada para o filho.
    pub title: Option<String>,
}

/// Provider remoto baseado no `novidia-sdk`.
///
/// O filho roda em uma sessão remota do host: o SDK expõe criação de sessão,
/// envio de mensagem, cancelamento e o stream SSE de eventos, que é
/// suficiente para observar o resultado do turno.
pub struct SdkProvider {
    config: SdkProviderConfig,
}

impl SdkProvider {
    /// Cria o provider com um cliente do harness remoto.
    pub fn new(sdk: Sdk) -> Self {
        Self {
            config: SdkProviderConfig {
                sdk,
                model: None,
                workspace: None,
                title: None,
            },
        }
    }

    /// Cria o provider com uma configuração explícita.
    pub fn with_config(config: SdkProviderConfig) -> Self {
        Self { config }
    }

    /// Define o modelo pedido ao host remoto.
    pub fn with_model(mut self, model: impl Into<String>) -> Self {
        self.config.model = Some(model.into());
        self
    }

    /// Define o diretório de trabalho da sessão remota.
    pub fn with_workspace(mut self, workspace: impl Into<String>) -> Self {
        self.config.workspace = Some(workspace.into());
        self
    }
}

#[async_trait]
impl SubagentProvider for SdkProvider {
    fn name(&self) -> &str {
        "sdk"
    }

    async fn start(
        &self,
        request: SubagentStartRequest,
    ) -> Result<Box<dyn SubagentExecution>, SubagentError> {
        let session = self
            .config
            .sdk
            .open_session(CreateSessionRequest {
                title: self
                    .config
                    .title
                    .clone()
                    .or_else(|| Some(request.label.clone())),
                model: self.config.model.clone().or_else(|| request.model.clone()),
                workspace: self.config.workspace.clone(),
            })
            .await
            .map_err(|error| SubagentError::Remote(error.to_string()))?;

        let (result_tx, result_rx) = mpsc::unbounded_channel();
        let (inbox_tx, inbox_rx) = mpsc::unbounded_channel::<String>();
        let inner = Arc::new(SdkInner {
            child_id: request.child_id.clone(),
            label: request.label.clone(),
            session,
            inbox: Mutex::new(Some(inbox_tx)),
            results: Mutex::new(result_rx),
            cancelled: AtomicBool::new(false),
        });

        let task_inner = Arc::clone(&inner);
        tokio::spawn(async move {
            run_sdk_child(task_inner, request, result_tx, inbox_rx).await;
        });

        Ok(Box::new(SdkExecution { inner }))
    }
}

struct SdkInner {
    child_id: String,
    label: String,
    session: novidia_sdk::SessionHandle,
    inbox: Mutex<Option<mpsc::UnboundedSender<String>>>,
    results: Mutex<mpsc::UnboundedReceiver<Result<SubagentResult, SubagentError>>>,
    cancelled: AtomicBool,
}

struct SdkExecution {
    inner: Arc<SdkInner>,
}

#[async_trait]
impl SubagentExecution for SdkExecution {
    async fn wait_turn(&self) -> Result<SubagentResult, SubagentError> {
        let mut results = self.inner.results.lock().await;
        match results.recv().await {
            Some(result) => result,
            None => Err(SubagentError::Cancelled),
        }
    }

    async fn interrupt(&self) -> Result<(), SubagentError> {
        self.inner.cancelled.store(true, Ordering::SeqCst);
        self.inner
            .session
            .cancel()
            .await
            .map(|_| ())
            .map_err(|error| SubagentError::Remote(error.to_string()))
    }

    async fn send_message(&self, text: &str) -> Result<(), SubagentError> {
        let inbox = self.inner.inbox.lock().await;
        let sender = inbox.as_ref().ok_or_else(|| {
            SubagentError::Provider("sdk".to_owned(), "child inbox closed".to_owned())
        })?;
        sender
            .send(text.to_owned())
            .map_err(|_| SubagentError::Provider("sdk".to_owned(), "child inbox closed".to_owned()))
    }
}

async fn run_sdk_child(
    inner: Arc<SdkInner>,
    request: SubagentStartRequest,
    results: mpsc::UnboundedSender<Result<SubagentResult, SubagentError>>,
    mut inbox: mpsc::UnboundedReceiver<String>,
) {
    let mut stream = match inner.session.events(None).await {
        Ok(stream) => stream,
        Err(error) => {
            let _ = results.send(Err(SubagentError::Remote(error.to_string())));
            return;
        }
    };

    let mut pending = request.task.clone();
    loop {
        let message = match pending.take() {
            Some(message) => Some(message),
            None => inbox.recv().await,
        };
        let Some(message) = message else {
            break;
        };

        if let Err(error) = inner
            .session
            .send_message(message, request.model.clone())
            .await
        {
            let _ = results.send(Err(SubagentError::Remote(error.to_string())));
            break;
        }

        let mut text = String::new();
        let mut failure: Option<String> = None;
        loop {
            let item = match stream.next().await {
                Ok(Some(item)) => item,
                Ok(None) => {
                    failure = Some("remote event stream closed".to_owned());
                    break;
                }
                Err(error) => {
                    failure = Some(error.to_string());
                    break;
                }
            };
            let event = match decode_session_event(&item) {
                Ok(Some(event)) => event,
                Ok(None) => continue,
                Err(error) => {
                    failure = Some(error.to_string());
                    break;
                }
            };
            match event.kind.as_str() {
                "assistant.delta" => text.push_str(&event_text(&event.data)),
                "agent.done" => break,
                "agent.error" => {
                    failure = Some(event_text(&event.data));
                    break;
                }
                _ => {}
            }
        }

        let status = if failure.is_some() {
            SubagentStatus::Failed
        } else if inner.cancelled.load(Ordering::SeqCst) {
            SubagentStatus::Interrupted
        } else {
            SubagentStatus::Completed
        };
        let result = SubagentResult {
            child_id: inner.child_id.clone(),
            label: inner.label.clone(),
            output: text,
            status,
            duration_ms: 0,
            error: failure,
        };
        if results.send(Ok(result)).is_err() {
            break;
        }
    }
}

fn event_text(data: &serde_json::Value) -> String {
    match data {
        serde_json::Value::String(text) => text.clone(),
        serde_json::Value::Object(object) => object
            .get("text")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        _ => String::new(),
    }
}

/// Configuração do provider ACP.
#[derive(Clone)]
pub struct AcpProviderConfig {
    /// Cliente ACP conectado a um agente remoto.
    pub client: Arc<AcpClient>,
    /// Diretório de trabalho da sessão ACP.
    pub cwd: PathBuf,
}

/// Provider remoto baseado no Agent Client Protocol.
///
/// O `novidia-sdk` já expõe o cliente ACP (handshake, criação de sessão,
/// prompt e cancelamento), então o provider apenas orquestra essas chamadas.
pub struct AcpProvider {
    config: AcpProviderConfig,
}

impl AcpProvider {
    /// Cria o provider com um cliente ACP e um diretório de trabalho.
    pub fn new(client: Arc<AcpClient>, cwd: impl Into<PathBuf>) -> Self {
        Self {
            config: AcpProviderConfig {
                client,
                cwd: cwd.into(),
            },
        }
    }

    /// Cria o provider com uma configuração explícita.
    pub fn with_config(config: AcpProviderConfig) -> Self {
        Self { config }
    }
}

#[async_trait]
impl SubagentProvider for AcpProvider {
    fn name(&self) -> &str {
        "acp"
    }

    async fn start(
        &self,
        request: SubagentStartRequest,
    ) -> Result<Box<dyn SubagentExecution>, SubagentError> {
        self.config
            .client
            .initialize()
            .await
            .map_err(|error| SubagentError::Remote(error.to_string()))?;
        let session_id = self
            .config
            .client
            .new_session(self.config.cwd.to_string_lossy().to_string())
            .await
            .map_err(|error| SubagentError::Remote(error.to_string()))?;

        let (result_tx, result_rx) = mpsc::unbounded_channel();
        let (inbox_tx, inbox_rx) = mpsc::unbounded_channel::<String>();
        let inner = Arc::new(AcpInner {
            child_id: request.child_id.clone(),
            label: request.label.clone(),
            client: Arc::clone(&self.config.client),
            session_id,
            inbox: Mutex::new(Some(inbox_tx)),
            results: Mutex::new(result_rx),
            cancelled: AtomicBool::new(false),
        });

        let task_inner = Arc::clone(&inner);
        tokio::spawn(async move {
            run_acp_child(task_inner, request, result_tx, inbox_rx).await;
        });

        Ok(Box::new(AcpExecution { inner }))
    }
}

struct AcpInner {
    child_id: String,
    label: String,
    client: Arc<AcpClient>,
    session_id: String,
    inbox: Mutex<Option<mpsc::UnboundedSender<String>>>,
    results: Mutex<mpsc::UnboundedReceiver<Result<SubagentResult, SubagentError>>>,
    cancelled: AtomicBool,
}

struct AcpExecution {
    inner: Arc<AcpInner>,
}

#[async_trait]
impl SubagentExecution for AcpExecution {
    async fn wait_turn(&self) -> Result<SubagentResult, SubagentError> {
        let mut results = self.inner.results.lock().await;
        match results.recv().await {
            Some(result) => result,
            None => Err(SubagentError::Cancelled),
        }
    }

    async fn interrupt(&self) -> Result<(), SubagentError> {
        self.inner.cancelled.store(true, Ordering::SeqCst);
        self.inner
            .client
            .cancel(self.inner.session_id.clone())
            .await
            .map_err(|error| SubagentError::Remote(error.to_string()))
    }

    async fn send_message(&self, text: &str) -> Result<(), SubagentError> {
        let inbox = self.inner.inbox.lock().await;
        let sender = inbox.as_ref().ok_or_else(|| {
            SubagentError::Provider("acp".to_owned(), "child inbox closed".to_owned())
        })?;
        sender
            .send(text.to_owned())
            .map_err(|_| SubagentError::Provider("acp".to_owned(), "child inbox closed".to_owned()))
    }
}

async fn run_acp_child(
    inner: Arc<AcpInner>,
    request: SubagentStartRequest,
    results: mpsc::UnboundedSender<Result<SubagentResult, SubagentError>>,
    mut inbox: mpsc::UnboundedReceiver<String>,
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

        let mut updates = inner.client.subscribe_updates();
        let client = Arc::clone(&inner.client);
        let session_id = inner.session_id.clone();
        let mut prompt = tokio::spawn(async move {
            client
                .prompt(session_id, vec![AcpContentBlock::text(message)])
                .await
        });

        let mut text = String::new();
        let mut failure: Option<String> = None;
        loop {
            tokio::select! {
                outcome = &mut prompt => {
                    match outcome {
                        Ok(Ok(response)) => {
                            if response.stop_reason == "cancelled" {
                                failure = Some("acp turn cancelled".to_owned());
                            }
                        }
                        Ok(Err(error)) => failure = Some(error.to_string()),
                        Err(error) => failure = Some(error.to_string()),
                    }
                    break;
                }
                update = updates.recv() => {
                    match update {
                        Ok(notification) => {
                            if notification.update.session_update == "agent_message_chunk"
                                && let Some(chunk) = notification.update.text()
                            {
                                text.push_str(chunk);
                            }
                        }
                        Err(broadcast::error::RecvError::Closed) => break,
                        Err(broadcast::error::RecvError::Lagged(_)) => {}
                    }
                }
            }
        }

        let status = if failure.is_some() {
            SubagentStatus::Failed
        } else if inner.cancelled.load(Ordering::SeqCst) {
            SubagentStatus::Interrupted
        } else {
            SubagentStatus::Completed
        };
        let result = SubagentResult {
            child_id: inner.child_id.clone(),
            label: inner.label.clone(),
            output: text,
            status,
            duration_ms: 0,
            error: failure,
        };
        if results.send(Ok(result)).is_err() {
            break;
        }
    }
}
