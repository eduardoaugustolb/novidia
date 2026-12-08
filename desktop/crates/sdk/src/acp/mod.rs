//! Implementacao do Agent Client Protocol (ACP) para integracao com editores.
//!
//! O modulo oferece o lado do cliente: o editor inicia a sessao ACP com um
//! agente, envia prompts, consome chunks de output por notificacoes
//! `session/update`, responde pedidos de permissao e cancela turnos.
//!
//! ```no_run
//! # async fn run() -> anyhow::Result<()> {
//! use novidia_sdk::acp::{AcpClient, ChannelTransport, ContentBlock};
//!
//! let (editor_side, _agent_side) = ChannelTransport::pair();
//! let client = AcpClient::connect(std::sync::Arc::new(editor_side))?;
//! client.initialize().await?;
//! let session_id = client.new_session("/tmp/projeto").await?;
//! let prompt = client.prompt(session_id, vec![ContentBlock::text("ola")]).await?;
//! println!("{}", prompt.stop_reason);
//! # Ok(())
//! # }
//! ```

pub mod client;
pub mod protocol;
pub mod transport;

pub use client::{AcpClient, DenyAllPermissions, PermissionHandler};
pub use protocol::{
    AgentInfo, ContentBlock, InitializeRequest, InitializeResponse, METHOD_AUTHENTICATE,
    METHOD_INITIALIZE, METHOD_SESSION_CANCEL, METHOD_SESSION_CLOSE, METHOD_SESSION_LIST,
    METHOD_SESSION_NEW, METHOD_SESSION_PROMPT, METHOD_SESSION_REQUEST_PERMISSION,
    METHOD_SESSION_RESUME, METHOD_SESSION_SET_CONFIG_OPTION, METHOD_SESSION_UPDATE,
    NewSessionRequest, NewSessionResponse, PROTOCOL_VERSION, PermissionDecision, PermissionOption,
    PermissionRequest, PromptRequest, PromptResponse, SessionNotification, SessionUpdate,
};
pub use transport::{AcpTransport, ChannelTransport, SharedTransport, StdioTransport};
