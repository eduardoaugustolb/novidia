//! Seam de consulta: o provider sabe ler o corpus de sessões.

use async_trait::async_trait;
use novidia_session::SessionStore;

use crate::error::Result;
use crate::types::{SessionDetail, SessionMessage, SessionSummary};

/// Fonte de dados das tools de consulta de sessões.
///
/// O trait é o seam entre o crate e o runtime: o `novidia-runtime` implementa
/// o provider com o storage e o registry de workspaces que já possui, e o
/// crate cuida das tools, dos filtros, da ordenação e da paginação.
#[async_trait]
pub trait SessionQueryProvider: Send + Sync {
    /// Lista os resumos das sessões visíveis no workspace atual.
    ///
    /// A implementação não deve abrir o log das conversas: apenas metadados
    /// leves são lidos, como no harness original.
    async fn list_workspace(&self) -> Result<Vec<SessionSummary>>;

    /// Lê o detalhe de uma sessão, com suas mensagens.
    ///
    /// Devolve [`SessionQueryError::SessionNotFound`] quando a sessão não
    /// existe.
    async fn list_session(&self, id: &str) -> Result<SessionDetail>;
}

/// Provider sobre o [`SessionStore`] do `novidia-session`.
///
/// Serve como implementação de referência e cobre o caso simples em que o
/// workspace do runtime é o corpus inteiro do store. Sessões persistidas não
/// têm workspace nem arquivamento próprios: por isso o provider os reporta
/// como sem workspace e não arquivadas, e o runtime pode usar um provider
/// próprio quando precisar respeitar o registry de workspaces.
#[derive(Clone)]
pub struct SessionStoreProvider {
    store: SessionStore,
}

impl SessionStoreProvider {
    /// Cria um provider sobre o store informado.
    pub fn new(store: SessionStore) -> Self {
        Self { store }
    }

    /// Store usado pelo provider.
    pub fn store(&self) -> &SessionStore {
        &self.store
    }
}

#[async_trait]
impl SessionQueryProvider for SessionStoreProvider {
    async fn list_workspace(&self) -> Result<Vec<SessionSummary>> {
        let summaries = self.store.list_sessions().await?;
        let mut rows = Vec::with_capacity(summaries.len());
        for summary in summaries {
            rows.push(SessionSummary {
                session_id: summary.id,
                title: summary.title,
                workspace_id: None,
                archived: false,
                created_at: summary.created_at,
                updated_at: summary.last_activity_at,
            });
        }
        Ok(rows)
    }

    async fn list_session(&self, id: &str) -> Result<SessionDetail> {
        let session = self.store.open_session(id).await?;
        let messages = session
            .messages
            .iter()
            .map(|message| SessionMessage {
                message_id: message.id.clone(),
                role: message.role,
                created_at: message.created_at,
                blocks: message.blocks.clone(),
            })
            .collect();
        Ok(SessionDetail {
            session_id: session.id,
            title: session.title,
            state: session.state,
            model: session.model,
            working_directory: session
                .working_directory
                .as_ref()
                .map(|path| path.to_string_lossy().into_owned()),
            created_at: session.created_at,
            updated_at: session.updated_at,
            message_count: session.messages.len(),
            event_count: session.events.len(),
            messages,
        })
    }
}
