//! Acesso a um harness remoto.
//!
//! O `api/remote-access` do harness original é o ponto de entrada do
//! cliente para um harness remoto: abrir uma sessão, listar as sessões
//! remotas e encaminhar chamadas de namespace para o gateway remoto.
//!
//! O [`RemoteAccess`] encapsula um [`RemoteClient`] e oferece essas três
//! operações com o vocabulário de sessão do original:
//!
//! - [`RemoteAccess::open_session`] encaminha `session/create`;
//! - [`RemoteAccess::list_sessions`] encaminha `session/list` e normaliza o
//!   resultado em uma lista de resumos;
//! - [`RemoteAccess::call`] encaminha qualquer chamada de namespace.
//!
//! O controle de acesso por papel do original (`RemoteAccessService`) não é
//! portado aqui: ele depende do registro de `Principal` e das políticas por
//! pacote de negócio, que vivem no host, não no cliente.

use serde_json::Value;
use tokio::sync::mpsc::Receiver;

use crate::client::{RemoteClient, RemoteClientError};
use crate::protocol::{RemoteError, RemoteEvent};

/// Namespace de sessão do harness remoto.
pub const SESSION_NAMESPACE: &str = "session";

/// Cliente de acesso a um harness remoto.
#[derive(Clone, Debug)]
pub struct RemoteAccess {
    client: RemoteClient,
}

impl RemoteAccess {
    /// Cria um acesso a partir de um cliente já configurado.
    pub fn new(client: RemoteClient) -> Self {
        Self { client }
    }

    /// Cria um acesso para um host remoto com credencial.
    pub fn connect(
        url: impl Into<String>,
        credential: impl Into<String>,
    ) -> Result<Self, RemoteClientError> {
        Ok(Self::new(RemoteClient::new(url, credential)?))
    }

    /// O cliente HTTP usado nas chamadas.
    pub fn client(&self) -> &RemoteClient {
        &self.client
    }

    /// Abre uma sessão no harness remoto.
    ///
    /// Os parâmetros são encaminhados como estão para `session/create`.
    pub async fn open_session(&self, params: Value) -> Result<Value, RemoteError> {
        self.call(SESSION_NAMESPACE, "create", params).await
    }

    /// Lista as sessões do harness remoto.
    ///
    /// O host pode responder com um array puro ou com um objeto
    /// `{"sessions": [...]}`; as duas formas são normalizadas em uma lista.
    pub async fn list_sessions(&self) -> Result<Vec<Value>, RemoteError> {
        let result = self
            .call(SESSION_NAMESPACE, "list", Value::Object(Default::default()))
            .await?;
        match result {
            Value::Array(items) => Ok(items),
            Value::Object(mut object) => match object.remove("sessions") {
                Some(Value::Array(items)) => Ok(items),
                _ => Err(RemoteError::new(
                    "access/invalid-response",
                    "session list response carries no session array",
                )),
            },
            _ => Err(RemoteError::new(
                "access/invalid-response",
                "session list response is neither an array nor an object",
            )),
        }
    }

    /// Encaminha uma chamada de namespace para o harness remoto.
    pub async fn call(
        &self,
        namespace: &str,
        method: &str,
        params: Value,
    ) -> Result<Value, RemoteError> {
        self.client.call(namespace, method, params).await
    }

    /// Assina o stream de eventos de um namespace do harness remoto.
    pub fn subscribe(&self, namespace: &str) -> Receiver<RemoteEvent> {
        self.client.subscribe(namespace)
    }
}
