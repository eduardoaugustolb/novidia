//! Camada de alto nivel: sessao, mensagens, stream de eventos e aprovacoes.
//!
//! Exemplo:
//!
//! ```no_run
//! # async fn run() -> anyhow::Result<()> {
//! use novidia_sdk::{CreateSessionRequest, Sdk};
//!
//! let sdk = Sdk::new("http://127.0.0.1:8787", "token-local")?;
//! let session = sdk.open_session(CreateSessionRequest::default()).await?;
//! session.send_message("Explique este repositorio", None).await?;
//! let mut events = session.events(None).await?;
//! while let Some(item) = events.next().await? {
//!     if let Some(event) = novidia_sdk::sse::decode_session_event(&item)? {
//!         println!("{} {}", event.kind, event.data);
//!     }
//! }
//! # Ok(())
//! # }
//! ```

use crate::api::{Model, Plugin, Session, Skill, Tool};
use crate::client::{
    CreateSessionRequest, HarnessClient, SendMessageRequest, SendMessageResponse, ToolApproval,
};
use crate::error::Result;
use crate::sse::EventStream;

/// SDK de alto nivel sobre o [`HarnessClient`].
#[derive(Clone, Debug)]
pub struct Sdk {
    client: HarnessClient,
}

impl Sdk {
    /// Cria um SDK com credencial.
    pub fn new(base_url: impl Into<String>, credential: impl Into<String>) -> Result<Self> {
        Ok(Self {
            client: HarnessClient::new(base_url, credential)?,
        })
    }

    /// Cria um SDK para host sem autenticacao.
    pub fn without_credentials(base_url: impl Into<String>) -> Result<Self> {
        Ok(Self {
            client: HarnessClient::without_credentials(base_url)?,
        })
    }

    /// Cliente HTTP subjacente.
    pub fn client(&self) -> &HarnessClient {
        &self.client
    }

    /// Abre uma sessao no host.
    pub async fn open_session(&self, request: CreateSessionRequest) -> Result<SessionHandle> {
        let session = self.client.create_session(request).await?;
        Ok(SessionHandle {
            client: self.client.clone(),
            id: session.id,
        })
    }

    /// Adota uma sessao existente sem criar outra.
    pub fn session(&self, session_id: impl Into<String>) -> SessionHandle {
        SessionHandle {
            client: self.client.clone(),
            id: session_id.into(),
        }
    }

    /// Lista as sessoes do host.
    pub async fn list_sessions(&self) -> Result<Vec<Session>> {
        self.client.list_sessions().await
    }

    /// Lista os modelos do host.
    pub async fn list_models(&self) -> Result<Vec<Model>> {
        self.client.list_models().await
    }

    /// Lista as skills do host.
    pub async fn list_skills(&self) -> Result<Vec<Skill>> {
        self.client.list_skills().await
    }

    /// Lista os plugins do host.
    pub async fn list_plugins(&self) -> Result<Vec<Plugin>> {
        self.client.list_plugins().await
    }

    /// Lista as tools do host.
    pub async fn list_tools(&self) -> Result<Vec<Tool>> {
        self.client.list_tools().await
    }

    /// Aprova ou rejeita uma chamada de tool.
    pub async fn approve_tool_call(
        &self,
        tool_name: &str,
        session_id: Option<String>,
        approval_id: Option<String>,
        approved: bool,
    ) -> Result<serde_json::Value> {
        let approval = ToolApproval {
            session_id,
            approval_id,
            approved,
        };
        self.client.approve_tool(tool_name, &approval).await
    }

    /// Executa um prompt em modo headless.
    pub async fn run_headless(
        &self,
        prompt: impl Into<String>,
        model: Option<String>,
    ) -> Result<crate::api::HeadlessResult> {
        self.client.execute_headless(prompt, model, None).await
    }
}

/// Handle de uma sessao aberta.
#[derive(Clone, Debug)]
pub struct SessionHandle {
    client: HarnessClient,
    id: String,
}

impl SessionHandle {
    /// Identificador da sessao.
    pub fn id(&self) -> &str {
        &self.id
    }

    /// Le a projecao completa da sessao.
    pub async fn get(&self) -> Result<Session> {
        self.client.get_session(&self.id).await
    }

    /// Envia uma mensagem para a sessao.
    pub async fn send_message(
        &self,
        text: impl Into<String>,
        model: Option<String>,
    ) -> Result<SendMessageResponse> {
        self.client.send_message(&self.id, text, model).await
    }

    /// Abre o stream de eventos da sessao, opcionalmente retomando de um cursor.
    pub async fn events(&self, cursor: Option<u64>) -> Result<EventStream> {
        self.client.stream_events(&self.id, cursor).await
    }

    /// Cancela a sessao.
    pub async fn cancel(&self) -> Result<Session> {
        self.client.cancel_session(&self.id).await
    }

    /// Corpo usado pelo envio de mensagem (util para integracoes que
    /// precisam reutilizar a mesma forma de request).
    pub fn message_request(text: impl Into<String>, model: Option<String>) -> SendMessageRequest {
        SendMessageRequest {
            text: text.into(),
            model,
        }
    }
}

/// Exemplo minimo de uso do SDK, retorna o texto do primeiro evento textual.
pub async fn example(base_url: &str, credential: &str, prompt: &str) -> anyhow::Result<String> {
    let sdk = Sdk::new(base_url, credential)?;
    let session = sdk.open_session(CreateSessionRequest::default()).await?;
    session.send_message(prompt, None).await?;
    let mut events = session.events(None).await?;
    while let Some(item) = events.next().await? {
        if let Some(event) = crate::sse::decode_session_event(&item)?
            && event.kind == "assistant.delta"
        {
            if let Some(text) = event.data.get("text").and_then(|value| value.as_str()) {
                return Ok(text.to_string());
            }
        }
    }
    Ok(String::new())
}
