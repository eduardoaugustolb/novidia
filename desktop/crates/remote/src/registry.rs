//! Registro de namespaces e despacho de chamadas remotas.
//!
//! O harness original registra os serviços remotos por namespace
//! (`session`, `job`, `settings`, `terminal`, `workspace`, ...) e despacha
//! uma chamada pelo par `<namespace>/<method>`. O [`RemoteRegistry`] é o
//! equivalente Rust: um mapa de namespace para serviço, onde cada serviço
//! publica seus métodos e executa a chamada.
//!
//! O despacho devolve sempre um [`RemoteResponse`]: um namespace ou método
//! desconhecido, ou parâmetros que não casam com o schema do método, viram
//! erros tipados no envelope, nunca exceções.

use std::collections::BTreeMap;
use std::sync::Arc;

use async_trait::async_trait;
use serde_json::Value;

use crate::protocol::{RemoteError, RemoteMethod, RemoteRequest, RemoteResponse};

/// Um serviço remoto que atende chamadas de um namespace.
#[async_trait]
pub trait RemoteService: Send + Sync {
    /// Métodos publicados pelo serviço.
    fn methods(&self) -> Vec<RemoteMethod>;

    /// Executa um método do serviço com os parâmetros recebidos.
    async fn call(&self, method: &str, params: Value) -> Result<Value, RemoteError>;
}

/// Uma falha de registro de namespace.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum RegistryError {
    /// O namespace já está registrado.
    #[error("namespace already registered: {0}")]
    DuplicateNamespace(String),
    /// O namespace não é um segmento válido.
    #[error("invalid namespace: {0}")]
    InvalidNamespace(String),
}

/// Registro de namespaces -> serviços remotos.
#[derive(Clone, Default)]
pub struct RemoteRegistry {
    services: BTreeMap<String, Arc<dyn RemoteService>>,
}

impl RemoteRegistry {
    /// Cria um registro vazio.
    pub fn new() -> Self {
        Self {
            services: BTreeMap::new(),
        }
    }

    /// Registra um serviço sob um namespace.
    ///
    /// Falha quando o namespace já está registrado, como no registry original,
    /// que rejeita identidades duplicadas antes de committing qualquer
    /// alteração.
    pub fn register(
        &mut self,
        namespace: impl Into<String>,
        service: Arc<dyn RemoteService>,
    ) -> Result<(), RegistryError> {
        let namespace = namespace.into();
        if namespace.is_empty() || namespace.contains('/') {
            return Err(RegistryError::InvalidNamespace(namespace));
        }
        if self.services.contains_key(&namespace) {
            return Err(RegistryError::DuplicateNamespace(namespace));
        }
        self.services.insert(namespace, service);
        Ok(())
    }

    /// Registra um serviço concreto sob um namespace.
    pub fn register_service<S>(
        &mut self,
        namespace: impl Into<String>,
        service: S,
    ) -> Result<(), RegistryError>
    where
        S: RemoteService + 'static,
    {
        self.register(namespace, Arc::new(service))
    }

    /// Remove o serviço de um namespace.
    pub fn unregister(&mut self, namespace: &str) -> Option<Arc<dyn RemoteService>> {
        self.services.remove(namespace)
    }

    /// Namespaces registrados, em ordem alfabética.
    pub fn namespaces(&self) -> Vec<String> {
        self.services.keys().cloned().collect()
    }

    /// Verifica se um namespace está registrado.
    pub fn contains(&self, namespace: &str) -> bool {
        self.services.contains_key(namespace)
    }

    /// Métodos publicados por um namespace.
    pub fn methods_of(&self, namespace: &str) -> Option<Vec<RemoteMethod>> {
        self.services
            .get(namespace)
            .map(|service| service.methods())
    }

    /// Despacha uma chamada e devolve o envelope de resposta.
    pub async fn dispatch(&self, request: RemoteRequest) -> RemoteResponse {
        let id = request.id.clone();
        let Some(service) = self.services.get(&request.namespace) else {
            return RemoteResponse::error(
                id,
                RemoteError::new(
                    "namespace/not-found",
                    format!("unknown namespace: {}", request.namespace),
                ),
            );
        };

        let methods = service.methods();
        let Some(method) = methods.iter().find(|method| method.name == request.method) else {
            return RemoteResponse::error(
                id,
                RemoteError::new(
                    "method/not-found",
                    format!("unknown method `{}/{}`", request.namespace, request.method),
                ),
            );
        };

        if let Some(schema) = &method.params {
            if let Err(error) = schema.validate(&request.params) {
                return RemoteResponse::error(
                    id,
                    RemoteError::new("params/invalid", error.to_string()),
                );
            }
        }

        match service.call(&request.method, request.params).await {
            Ok(result) => RemoteResponse::ok(id, result),
            Err(error) => RemoteResponse::error(id, error),
        }
    }
}

impl std::fmt::Debug for RemoteRegistry {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("RemoteRegistry")
            .field("namespaces", &self.namespaces())
            .finish()
    }
}
