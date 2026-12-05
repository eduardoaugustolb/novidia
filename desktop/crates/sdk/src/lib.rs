//! Cliente, SDK de alto nivel e adaptador ACP para o NOVIDIA Harness.
//!
//! O crate nao conhece o processo interno do host: fala HTTP/SSE com o host
//! local e JSON-RPC sobre stdio com agentes ACP. Os contratos esperados do
//! host estao documentados em [`client`].

pub mod acp;
pub mod api;
pub mod client;
pub mod error;
pub mod sdk;
pub mod sse;

pub use api::{
    Event, Message, Model, PermissionRequest, Plugin, Session, SessionState, Skill, Tool,
};
pub use client::{CreateSessionRequest, HarnessClient, SendMessageRequest};
pub use error::{Result, SdkError};
pub use sdk::{Sdk, SessionHandle};

/// Versao do protocolo ACP implementada por este crate.
pub const ACP_PROTOCOL_VERSION: u32 = 1;

/// Versao wire do host local (prefixo de rotas herdado do harness original).
pub const HOST_API_VERSION: &str = "v1";
