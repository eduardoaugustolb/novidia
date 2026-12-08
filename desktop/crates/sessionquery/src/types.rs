//! Tipos públicos da consulta de sessões.

use chrono::{DateTime, Utc};
use novidia_session::{MessageBlock, MessageRole, SessionState};
use serde::{Deserialize, Serialize};

/// Resumo leve de uma sessão, sem abrir o log da conversa.
///
/// Espelha a linha produzida pela tool `list_session` do harness original:
/// identificador, título disponível e tempos de criação e atualização.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionSummary {
    /// Identificador da sessão.
    pub session_id: String,
    /// Título da sessão, quando conhecido.
    pub title: Option<String>,
    /// Workspace ao qual a sessão pertence, quando ela pertence a algum.
    pub workspace_id: Option<String>,
    /// Indica se a sessão está arquivada.
    pub archived: bool,
    /// Momento de criação da sessão.
    pub created_at: DateTime<Utc>,
    /// Momento da última atividade conhecida da sessão.
    pub updated_at: DateTime<Utc>,
}

/// Uma mensagem dentro do detalhe de uma sessão.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SessionMessage {
    /// Identificador da mensagem.
    pub message_id: String,
    /// Autor da mensagem.
    pub role: MessageRole,
    /// Momento de criação da mensagem.
    pub created_at: DateTime<Utc>,
    /// Conteúdo da mensagem, dividido em blocos tipados.
    pub blocks: Vec<MessageBlock>,
}

/// Detalhe de uma sessão: metadados e mensagens.
///
/// A listagem (`list_workspace`) nunca abre o log da conversa; a leitura do
/// detalhe (`list_session`) abre a sessão e entrega as mensagens na ordem em
/// que foram gravadas.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SessionDetail {
    /// Identificador da sessão.
    pub session_id: String,
    /// Título da sessão, quando conhecido.
    pub title: Option<String>,
    /// Estado atual da sessão.
    pub state: SessionState,
    /// Modelo usado pela sessão, quando conhecido.
    pub model: Option<String>,
    /// Diretório de trabalho da sessão, quando conhecido.
    pub working_directory: Option<String>,
    /// Momento de criação da sessão.
    pub created_at: DateTime<Utc>,
    /// Momento da última atualização da sessão.
    pub updated_at: DateTime<Utc>,
    /// Total de mensagens da sessão, antes da paginação.
    pub message_count: usize,
    /// Total de eventos da sessão, antes da paginação.
    pub event_count: usize,
    /// Mensagens da sessão, na ordem de gravação.
    pub messages: Vec<SessionMessage>,
}
