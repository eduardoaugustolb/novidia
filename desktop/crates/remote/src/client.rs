//! Cliente HTTP de um host remoto.
//!
//! O [`RemoteClient`] fala com o gateway remoto pelo mesmo estilo do
//! `novidia-sdk`: HTTP + JSON, com a credencial do host no header
//! `x-novidia-host-token`. Ele expõe duas operações:
//!
//! - [`RemoteClient::call`] envia um [`RemoteRequest`] e devolve o
//!   `result` do [`RemoteResponse`];
//! - [`RemoteClient::subscribe`] abre o stream SSE de um namespace e entrega
//!   os eventos num [`Receiver`](tokio::sync::mpsc::Receiver), reconectando
//!   quando o stream cai.
//!
//! # Contrato de rotas
//!
//! O crate define o contrato de rede usado pelo cliente e pelo servidor:
//!
//! | Método | Rota | Corpo | Resposta |
//! |---|---|---|---|
//! | `POST` | `/remote/call` | `RemoteRequest` | `RemoteResponse` |
//! | `GET` | `/remote/events?namespace=<ns>` | - | SSE com `RemoteEvent` |
//!
//! O `novidia-host` ainda não expõe essas rotas (ele só fala as rotas de
//! sessão, workspace, terminal e settings); expor o gateway remoto no host
//! exige editar o crate `novidia-host`, fora do escopo deste crate. O
//! cliente funciona contra qualquer servidor que respeite o contrato acima.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use serde_json::Value;
use tokio::sync::mpsc::{self, Receiver, Sender};

use crate::protocol::{
    CREDENTIAL_HEADER, LEGACY_CREDENTIAL_HEADER, RemoteError, RemoteEvent, RemoteRequest,
    RemoteResponse,
};

/// Rota HTTP usada para despachar uma chamada remota.
pub const REMOTE_CALL_PATH: &str = "/remote/call";
/// Rota HTTP usada para abrir o stream de eventos de um namespace.
pub const REMOTE_EVENTS_PATH: &str = "/remote/events";
/// Capacidade do canal interno de eventos.
const EVENT_CHANNEL_CAPACITY: usize = 64;

/// Uma falha de construção do cliente.
#[derive(Clone, Debug, thiserror::Error)]
pub enum RemoteClientError {
    /// A URL base não é uma URL HTTP válida.
    #[error("invalid base url: {0}")]
    InvalidBaseUrl(String),
    /// O cliente HTTP não pôde ser construído.
    #[error("failed to build the HTTP client: {0}")]
    Build(String),
}

/// Política de reconexão do stream de eventos.
#[derive(Clone, Debug)]
pub struct ReconnectPolicy {
    /// Espera antes da primeira reconexão.
    pub initial_delay: Duration,
    /// Teto da espera entre reconexões.
    pub max_delay: Duration,
    /// Número máximo de reconexões; `None` reconecta indefinidamente.
    pub max_attempts: Option<usize>,
}

impl Default for ReconnectPolicy {
    fn default() -> Self {
        Self {
            initial_delay: Duration::from_millis(100),
            max_delay: Duration::from_secs(5),
            max_attempts: None,
        }
    }
}

impl ReconnectPolicy {
    /// Cria uma política sem espera entre reconexões.
    pub fn immediate() -> Self {
        Self {
            initial_delay: Duration::ZERO,
            max_delay: Duration::ZERO,
            max_attempts: None,
        }
    }

    /// Espera antes da tentativa número `attempt` (1 = primeira reconexão).
    pub fn delay_for(&self, attempt: usize) -> Duration {
        if attempt <= 1 {
            return self.initial_delay.min(self.max_delay);
        }
        let shift = u32::try_from(attempt - 1).unwrap_or(u32::MAX);
        let factor = 1u32.checked_shl(shift).unwrap_or(u32::MAX);
        self.initial_delay
            .saturating_mul(factor)
            .min(self.max_delay)
    }
}

/// Cliente HTTP de um host remoto.
#[derive(Clone, Debug)]
pub struct RemoteClient {
    base_url: String,
    credential: Option<String>,
    http: reqwest::Client,
    reconnect: ReconnectPolicy,
    sequence: Arc<AtomicU64>,
}

impl RemoteClient {
    /// Cria um cliente com credencial de host.
    pub fn new(
        base_url: impl Into<String>,
        credential: impl Into<String>,
    ) -> Result<Self, RemoteClientError> {
        Self::build(
            base_url.into(),
            Some(credential.into()),
            ReconnectPolicy::default(),
        )
    }

    /// Cria um cliente para um host sem autenticação.
    pub fn without_credentials(base_url: impl Into<String>) -> Result<Self, RemoteClientError> {
        Self::build(base_url.into(), None, ReconnectPolicy::default())
    }

    /// Cria um cliente com uma política de reconexão própria.
    pub fn with_reconnect(
        base_url: impl Into<String>,
        credential: impl Into<String>,
        reconnect: ReconnectPolicy,
    ) -> Result<Self, RemoteClientError> {
        Self::build(base_url.into(), Some(credential.into()), reconnect)
    }

    fn build(
        base_url: String,
        credential: Option<String>,
        reconnect: ReconnectPolicy,
    ) -> Result<Self, RemoteClientError> {
        let trimmed = base_url.trim().trim_end_matches('/').to_string();
        if trimmed.is_empty() {
            return Err(RemoteClientError::InvalidBaseUrl(base_url));
        }
        let parsed = reqwest::Url::parse(&trimmed)
            .map_err(|_| RemoteClientError::InvalidBaseUrl(trimmed.clone()))?;
        if !matches!(parsed.scheme(), "http" | "https") {
            return Err(RemoteClientError::InvalidBaseUrl(trimmed));
        }
        let http = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(10))
            .build()
            .map_err(|error| RemoteClientError::Build(error.to_string()))?;
        Ok(Self {
            base_url: trimmed,
            credential,
            http,
            reconnect,
            sequence: Arc::new(AtomicU64::new(0)),
        })
    }

    /// URL base configurada.
    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    /// URL absoluta de uma rota do gateway remoto.
    pub fn endpoint(&self, path: &str) -> String {
        if path.starts_with('/') {
            format!("{}{}", self.base_url, path)
        } else {
            format!("{}/{}", self.base_url, path)
        }
    }

    /// Política de reconexão em uso.
    pub fn reconnect_policy(&self) -> &ReconnectPolicy {
        &self.reconnect
    }

    /// Identificador único (por processo) da próxima chamada.
    pub fn next_request_id(&self) -> String {
        let value = self.sequence.fetch_add(1, Ordering::Relaxed);
        format!("novidia-{value}")
    }

    fn request(&self, method: reqwest::Method, url: String) -> reqwest::RequestBuilder {
        let mut builder = self.http.request(method, url);
        if let Some(credential) = &self.credential {
            builder = builder
                .header(CREDENTIAL_HEADER, credential.as_str())
                .header(LEGACY_CREDENTIAL_HEADER, credential.as_str())
                .bearer_auth(credential.as_str());
        }
        builder
    }

    /// Envia um envelope de chamada e devolve o envelope de resposta.
    pub async fn send(&self, request: RemoteRequest) -> Result<RemoteResponse, RemoteError> {
        let url = self.endpoint(REMOTE_CALL_PATH);
        let response = self
            .request(reqwest::Method::POST, url)
            .json(&request)
            .send()
            .await
            .map_err(|error| RemoteError::retryable("client/unreachable", error.to_string()))?;
        let status = response.status();
        if !status.is_success() {
            return Err(RemoteError::retryable(
                "client/http-error",
                format!("remote host answered with status {status}"),
            ));
        }
        response.json::<RemoteResponse>().await.map_err(|error| {
            RemoteError::new(
                "client/invalid-response",
                format!("remote host answered with an invalid envelope: {error}"),
            )
        })
    }

    /// Chama um método de um namespace e devolve o seu resultado.
    pub async fn call(
        &self,
        namespace: &str,
        method: &str,
        params: Value,
    ) -> Result<Value, RemoteError> {
        let request = RemoteRequest::new(self.next_request_id(), namespace, method, params);
        let response = self.send(request).await?;
        response.into_result()
    }

    /// Abre o stream de eventos de um namespace.
    ///
    /// O canal entregue recebe [`RemoteEvent::Notification`] para cada evento
    /// do stream e [`RemoteEvent::Error`] quando o stream falha; o cliente
    /// reconecta sozinho segundo a [`ReconnectPolicy`].
    pub fn subscribe(&self, namespace: &str) -> Receiver<RemoteEvent> {
        let (sender, receiver) = mpsc::channel(EVENT_CHANNEL_CAPACITY);
        let client = self.clone();
        let namespace = namespace.to_string();
        tokio::spawn(async move {
            client.run_subscription(namespace, sender).await;
        });
        receiver
    }

    async fn run_subscription(&self, namespace: String, sender: Sender<RemoteEvent>) {
        let mut attempt = 0usize;
        loop {
            match self.open_event_stream(&namespace).await {
                Ok(mut response) => {
                    attempt = 0;
                    let mut parser = SseParser::default();
                    loop {
                        match response.chunk().await {
                            Ok(Some(chunk)) => {
                                for frame in parser.push(&chunk) {
                                    let event = frame_to_event(&namespace, frame);
                                    if sender.send(event).await.is_err() {
                                        return;
                                    }
                                }
                            }
                            Ok(None) => break,
                            Err(error) => {
                                let failed = sender
                                    .send(RemoteEvent::Error {
                                        code: "client/stream".to_string(),
                                        message: error.to_string(),
                                        retryable: true,
                                    })
                                    .await;
                                if failed.is_err() {
                                    return;
                                }
                                break;
                            }
                        }
                    }
                }
                Err(error) => {
                    let failed = sender
                        .send(RemoteEvent::Error {
                            code: error.code.clone(),
                            message: error.message.clone(),
                            retryable: error.retryable,
                        })
                        .await;
                    if failed.is_err() {
                        return;
                    }
                }
            }

            attempt += 1;
            if let Some(max_attempts) = self.reconnect.max_attempts {
                if attempt >= max_attempts {
                    return;
                }
            }
            let delay = self.reconnect.delay_for(attempt);
            if !delay.is_zero() {
                tokio::time::sleep(delay).await;
            }
        }
    }

    async fn open_event_stream(&self, namespace: &str) -> Result<reqwest::Response, RemoteError> {
        let url = format!(
            "{}?namespace={}",
            self.endpoint(REMOTE_EVENTS_PATH),
            urlencode(namespace)
        );
        let response = self
            .request(reqwest::Method::GET, url)
            .header(reqwest::header::ACCEPT, "text/event-stream")
            .send()
            .await
            .map_err(|error| RemoteError::retryable("client/unreachable", error.to_string()))?;
        let status = response.status();
        if !status.is_success() {
            return Err(RemoteError::retryable(
                "client/http-error",
                format!("remote host answered with status {status}"),
            ));
        }
        Ok(response)
    }
}

/// Escapa um valor para uso em query string.
fn urlencode(value: &str) -> String {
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

/// Um quadro SSE já montado.
#[derive(Clone, Debug, PartialEq, Eq)]
struct SseFrame {
    id: Option<String>,
    event: Option<String>,
    data: String,
}

/// Parser incremental de quadros SSE.
#[derive(Debug, Default)]
struct SseParser {
    buffer: String,
}

impl SseParser {
    fn push(&mut self, chunk: &[u8]) -> Vec<SseFrame> {
        let text = String::from_utf8_lossy(chunk);
        self.buffer
            .push_str(&text.replace("\r\n", "\n").replace('\r', "\n"));
        let mut frames = Vec::new();
        while let Some(end) = self.buffer.find("\n\n") {
            let block: String = self.buffer.drain(..end).collect();
            self.buffer.drain(..2);
            if let Some(frame) = parse_block(&block) {
                frames.push(frame);
            }
        }
        frames
    }
}

fn parse_block(block: &str) -> Option<SseFrame> {
    let mut id = None;
    let mut event = None;
    let mut data = Vec::new();
    for line in block.lines() {
        if line.is_empty() || line.starts_with(':') {
            continue;
        }
        let (field, value) = match line.split_once(':') {
            Some((field, value)) => (field, value.strip_prefix(' ').unwrap_or(value)),
            None => (line, ""),
        };
        match field {
            "id" => id = Some(value.to_string()),
            "event" => event = Some(value.to_string()),
            "data" => data.push(value.to_string()),
            _ => {}
        }
    }
    if data.is_empty() && event.is_none() {
        return None;
    }
    Some(SseFrame {
        id,
        event,
        data: data.join("\n"),
    })
}

fn frame_to_event(namespace: &str, frame: SseFrame) -> RemoteEvent {
    let data = if frame.data.is_empty() {
        Value::Null
    } else {
        serde_json::from_str(&frame.data).unwrap_or(Value::String(frame.data))
    };
    RemoteEvent::Notification {
        namespace: namespace.to_string(),
        event: frame.event.unwrap_or_else(|| "message".to_string()),
        data,
        id: frame.id,
    }
}
