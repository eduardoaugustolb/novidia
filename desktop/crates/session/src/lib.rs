//! Modelo e persistência de sessões do NOVIDIA Harness.
//!
//! O crate oferece:
//!
//! - o modelo de sessão (`Session`, `Message`, `SessionEvent`);
//! - um store persistente em SQLite com migrações versionadas;
//! - projeções para a UI (status, contadores, uso de tokens, lista de sessões);
//! - busca textual simples sobre o conteúdo das mensagens.

mod error;
mod model;
mod projection;
mod store;

pub use error::{Result, SessionError};
pub use model::{
    CreateSessionOptions, Message, MessageBlock, MessageRole, Session, SessionEvent,
    SessionEventKind, SessionState, TokenUsage, UpdateSessionOptions,
};
pub use projection::{SessionProjection, SessionSummary, pending_approvals, project};
pub use store::{APPLICATION_ID, SCHEMA_MIGRATIONS, SCHEMA_VERSION, SearchHit, SessionStore};
