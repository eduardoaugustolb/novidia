//! Protocolos OpenAI/Anthropic — port de `backend/proxy/protocol.ts`,
//! dividido por responsabilidade: request, completion, resposta Claude,
//! stream Claude e erros.

pub mod completion;
pub mod errors;
pub mod request;
pub mod response;
pub mod stream;

pub use completion::Completion;
pub use errors::*;
pub use request::{claude_request, object, openai_request};
pub use response::{claude_message, claude_usage};
pub use stream::ClaudeStream;

use serde_json::{Map, Value};

/// `object(value, field)` do TS.
pub fn object_value(value: &Value, field: &str) -> Result<Map<String, Value>, String> {
    match value {
        Value::Object(m) => Ok(m.clone()),
        _ => Err(format!("{field} deve ser um objeto.")),
    }
}
