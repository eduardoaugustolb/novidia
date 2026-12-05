//! Provider dos entregáveis exposto por `GET /deliverables`.
//!
//! O runtime dos entregáveis é compartilhado entre a tool `present`, que
//! registra os arquivos entregues, e o host, que lista esse registro para a
//! UI nativa.

use std::sync::Arc;

use async_trait::async_trait;
use novidia_deliverables::DeliverablesRuntime;
use novidia_host::{DeliverableItem, DeliverableProvider, HostError};

/// Provider dos entregáveis alimentado pelo `DeliveryStore` do runtime.
pub struct RuntimeDeliverablesProvider {
    deliverables: Arc<DeliverablesRuntime>,
}

impl RuntimeDeliverablesProvider {
    /// Cria o provider sobre o runtime dos entregáveis informado.
    #[must_use]
    pub fn new(deliverables: Arc<DeliverablesRuntime>) -> Self {
        Self { deliverables }
    }
}

#[async_trait]
impl DeliverableProvider for RuntimeDeliverablesProvider {
    async fn list(&self) -> Result<Vec<DeliverableItem>, HostError> {
        Ok(self
            .deliverables
            .deliveries()
            .files()
            .into_iter()
            .map(|file| DeliverableItem {
                path: file.path.to_string_lossy().into_owned(),
                description: file.description,
            })
            .collect())
    }
}
