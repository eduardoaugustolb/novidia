//! Ponte entre as mensagens persistidas (`novidia-session`) e o histórico de
//! conversa do agente (`novidia-agent`).
//!
//! O runtime persiste a conversa em `novidia-session::Message`; a
//! compactação opera sobre `novidia_agent::ChatMessage`. Este módulo traduz
//! entre as duas representações sem duplicar o vocabulário de mensagens.

use novidia_agent::{ChatMessage, ContentBlock, Role, ToolCall, ToolCallResult};
use novidia_session::{Message, MessageBlock, MessageRole};

/// Converte uma mensagem persistida em mensagem de conversa.
#[must_use]
pub fn chat_message_from_session(message: &Message) -> ChatMessage {
    let role = match message.role {
        MessageRole::System => Role::System,
        MessageRole::User => Role::User,
        MessageRole::Assistant => Role::Assistant,
        MessageRole::Tool => Role::Tool,
    };
    let content = message
        .blocks
        .iter()
        .map(content_block_from_session)
        .collect();
    ChatMessage::new(role, content)
}

/// Converte uma mensagem persistida em mensagem de conversa.
#[must_use]
pub fn chat_messages_from_session(messages: &[Message]) -> Vec<ChatMessage> {
    messages.iter().map(chat_message_from_session).collect()
}

/// Converte um bloco persistido em bloco de conteúdo.
#[must_use]
pub fn content_block_from_session(block: &MessageBlock) -> ContentBlock {
    match block {
        MessageBlock::Text { text } | MessageBlock::Reasoning { text } => {
            ContentBlock::text(text.clone())
        }
        MessageBlock::ToolCall {
            call_id,
            name,
            arguments,
        } => ContentBlock::ToolCall {
            call: ToolCall::new(call_id.clone(), name.clone(), arguments.clone()),
        },
        MessageBlock::ToolResult {
            call_id,
            content,
            is_error,
        } => ContentBlock::ToolResult {
            result: ToolCallResult {
                call_id: call_id.clone(),
                content: vec![ContentBlock::text(content.clone())],
                is_error: *is_error,
                metadata: serde_json::Map::new(),
            },
        },
    }
}

/// Converte uma mensagem de conversa em mensagem persistida.
///
/// O identificador e o instante de criação são fornecidos pelo chamador,
/// porque pertencem ao store da sessão.
#[must_use]
pub fn session_message_from_chat(
    id: impl Into<String>,
    message: &ChatMessage,
    created_at: chrono::DateTime<chrono::Utc>,
) -> Message {
    let role = match message.role {
        Role::System => MessageRole::System,
        Role::User => MessageRole::User,
        Role::Assistant => MessageRole::Assistant,
        Role::Tool => MessageRole::Tool,
    };
    let blocks = message
        .content
        .iter()
        .map(content_block_to_session)
        .collect();
    Message {
        id: id.into(),
        role,
        blocks,
        created_at,
        usage: None,
    }
}

/// Converte um bloco de conteúdo em bloco persistido.
#[must_use]
pub fn content_block_to_session(block: &ContentBlock) -> MessageBlock {
    match block {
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
    }
}
