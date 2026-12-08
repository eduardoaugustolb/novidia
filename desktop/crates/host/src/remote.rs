//! Integração do host com o protocolo remoto (`novidia-remote`).
//!
//! O host expõe duas rotas do gateway remoto:
//!
//! - `POST /remote/call`: recebe um [`RemoteRequest`] e devolve um
//!   [`RemoteResponse`], despachado pelo [`RemoteServiceRegistry`] plugado;
//! - `GET /remote/events`: abre um stream SSE com os [`RemoteEvent`] do
//!   harness, produzidos pelo [`RemoteEventProvider`] plugado.
//!
//! As duas traits têm implementações default vazias, de modo que o host
//! continua funcionando sem integração e o runtime pode plugar os serviços
//! e eventos reais sem alterar [`HostDependencies`](crate::HostDependencies).

use std::pin::Pin;
use std::sync::Arc;

use async_trait::async_trait;
use futures::Stream;
use novidia_remote::{RemoteError, RemoteEvent, RemoteRegistry, RemoteRequest, RemoteResponse};

use crate::error::HostError;

/// Fluxo de eventos remotos entregue pelo host ao stream SSE.
pub type RemoteEventStream = Pin<Box<dyn Stream<Item = RemoteEvent> + Send + 'static>>;

/// Despacha chamadas remotas para os serviços registrados.
///
/// A implementação default do host é o registro vazio
/// ([`EmptyRemoteServiceRegistry`]), que responde `namespace/not-found` para
/// qualquer chamada. O runtime pluga o registro real (por exemplo, um
/// [`RemoteRegistry`] do crate `novidia-remote`) sem alterar a construção de
/// [`HostDependencies`](crate::HostDependencies).
#[async_trait]
pub trait RemoteServiceRegistry: Send + Sync + 'static {
    /// Despacha uma chamada e devolve o envelope de resposta.
    async fn dispatch(&self, request: RemoteRequest) -> RemoteResponse;

    /// Namespaces registrados, em ordem alfabética.
    fn namespaces(&self) -> Vec<String> {
        Vec::new()
    }
}

/// Produz os eventos remotos publicados pelo harness.
///
/// A implementação default do host é o provider vazio
/// ([`EmptyRemoteEventProvider`]), que abre um stream sem eventos. O runtime
/// pluga o provider real para expor os eventos das sessões.
#[async_trait]
pub trait RemoteEventProvider: Send + Sync + 'static {
    /// Abre o stream de eventos do namespace informado.
    ///
    /// `namespace` é `None` quando o cliente não informa um namespace, o que
    /// significa "todos os eventos disponíveis".
    async fn subscribe<'a>(
        &'a self,
        namespace: Option<&'a str>,
    ) -> Result<RemoteEventStream, HostError>;
}

/// Registro remoto vazio, usado como implementação default.
#[derive(Clone, Copy, Debug, Default)]
pub struct EmptyRemoteServiceRegistry;

#[async_trait]
impl RemoteServiceRegistry for EmptyRemoteServiceRegistry {
    async fn dispatch(&self, request: RemoteRequest) -> RemoteResponse {
        RemoteResponse::error(
            request.id,
            RemoteError::new(
                "namespace/not-found",
                format!("unknown namespace: {}", request.namespace),
            ),
        )
    }
}

/// Provider de eventos remoto vazio, usado como implementação default.
#[derive(Clone, Copy, Debug, Default)]
pub struct EmptyRemoteEventProvider;

#[async_trait]
impl RemoteEventProvider for EmptyRemoteEventProvider {
    async fn subscribe<'a>(
        &'a self,
        _namespace: Option<&'a str>,
    ) -> Result<RemoteEventStream, HostError> {
        Ok(Box::pin(futures::stream::empty::<RemoteEvent>()))
    }
}

#[async_trait]
impl RemoteServiceRegistry for RemoteRegistry {
    async fn dispatch(&self, request: RemoteRequest) -> RemoteResponse {
        RemoteRegistry::dispatch(self, request).await
    }

    fn namespaces(&self) -> Vec<String> {
        RemoteRegistry::namespaces(self)
    }
}

/// Conjunto plugável do gateway remoto do host.
#[derive(Clone)]
pub struct RemoteGateway {
    registry: Arc<dyn RemoteServiceRegistry>,
    events: Arc<dyn RemoteEventProvider>,
}

impl RemoteGateway {
    /// Monta o gateway com o registry e o provider informados.
    pub fn new(
        registry: Arc<dyn RemoteServiceRegistry>,
        events: Arc<dyn RemoteEventProvider>,
    ) -> Self {
        RemoteGateway { registry, events }
    }

    /// Registry usado para despachar as chamadas.
    pub fn registry(&self) -> Arc<dyn RemoteServiceRegistry> {
        self.registry.clone()
    }

    /// Provider usado para abrir os streams de eventos.
    pub fn events(&self) -> Arc<dyn RemoteEventProvider> {
        self.events.clone()
    }

    /// Substitui o registry mantendo o provider atual.
    pub fn with_registry(mut self, registry: Arc<dyn RemoteServiceRegistry>) -> Self {
        self.registry = registry;
        self
    }

    /// Substitui o provider mantendo o registry atual.
    pub fn with_events(mut self, events: Arc<dyn RemoteEventProvider>) -> Self {
        self.events = events;
        self
    }
}

impl Default for RemoteGateway {
    fn default() -> Self {
        RemoteGateway::new(
            Arc::new(EmptyRemoteServiceRegistry),
            Arc::new(EmptyRemoteEventProvider),
        )
    }
}

impl std::fmt::Debug for RemoteGateway {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("RemoteGateway")
            .field("namespaces", &self.registry.namespaces())
            .finish()
    }
}
