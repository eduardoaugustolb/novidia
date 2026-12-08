//! Serviços remotos do harness expostos pelo gateway do host.
//!
//! O protocolo remoto do harness (`crates/remote`) fala por namespaces. O
//! runtime registra dois serviços: `session` (ciclo de vida das sessões) e
//! `job` (jobs em background). Os eventos das sessões são republicados no
//! stream remoto para que um cliente externo acompanhe o agente em tempo real.

use std::sync::Arc;

use async_trait::async_trait;
use novidia_host::{HostError, RemoteEventProvider, RemoteEventStream, SessionProvider};
use novidia_jobs::JobRegistry;
use novidia_remote::{RemoteEvent, RemoteMethod, RemoteRegistry, RemoteSchema, RemoteService};
use serde_json::{Value, json};

/// Namespace das sessões.
pub const SESSION_NAMESPACE: &str = "session";
/// Namespace dos jobs em background.
pub const JOB_NAMESPACE: &str = "job";

/// Serviço remoto que expõe o ciclo de vida das sessões.
pub struct SessionRemoteService {
    provider: Arc<dyn SessionProvider>,
}

impl SessionRemoteService {
    pub fn new(provider: Arc<dyn SessionProvider>) -> Self {
        Self { provider }
    }
}

#[async_trait]
impl RemoteService for SessionRemoteService {
    fn methods(&self) -> Vec<RemoteMethod> {
        vec![
            RemoteMethod {
                name: "list".to_owned(),
                description: Some("Lista as sessões do harness.".to_owned()),
                params: Some(RemoteSchema::any(SESSION_NAMESPACE, "list")),
            },
            RemoteMethod {
                name: "create".to_owned(),
                description: Some("Cria uma sessão nova.".to_owned()),
                params: Some(RemoteSchema::new(
                    SESSION_NAMESPACE,
                    "create",
                    json!({
                        "type": "object",
                        "properties": {
                            "title": { "type": "string" },
                            "model": { "type": "string" },
                            "workspace": { "type": "string" }
                        },
                        "additionalProperties": false
                    }),
                )),
            },
            RemoteMethod {
                name: "get".to_owned(),
                description: Some("Devolve uma sessão com as suas mensagens.".to_owned()),
                params: Some(RemoteSchema::new(
                    SESSION_NAMESPACE,
                    "get",
                    json!({
                        "type": "object",
                        "properties": { "id": { "type": "string" } },
                        "required": ["id"],
                        "additionalProperties": false
                    }),
                )),
            },
            RemoteMethod {
                name: "cancel".to_owned(),
                description: Some("Cancela a execução de uma sessão.".to_owned()),
                params: Some(RemoteSchema::new(
                    SESSION_NAMESPACE,
                    "cancel",
                    json!({
                        "type": "object",
                        "properties": { "id": { "type": "string" } },
                        "required": ["id"],
                        "additionalProperties": false
                    }),
                )),
            },
        ]
    }

    async fn call(
        &self,
        method: &str,
        params: Value,
    ) -> Result<Value, novidia_remote::RemoteError> {
        match method {
            "list" => {
                let sessions = self.provider.list().await.map_err(|error| {
                    novidia_remote::RemoteError::new("session/list-failed", error.to_string())
                })?;
                Ok(json!({ "sessions": sessions }))
            }
            "create" => {
                let request = novidia_host::CreateSessionRequest {
                    title: params
                        .get("title")
                        .and_then(Value::as_str)
                        .map(str::to_owned),
                    model: params
                        .get("model")
                        .and_then(Value::as_str)
                        .map(str::to_owned),
                    workspace: params
                        .get("workspace")
                        .and_then(Value::as_str)
                        .map(str::to_owned),
                };
                let session = self.provider.create(request).await.map_err(|error| {
                    novidia_remote::RemoteError::new("session/create-failed", error.to_string())
                })?;
                Ok(json!({ "session": session }))
            }
            "get" => {
                let id = required_id(&params)?;
                let detail = self.provider.get(&id).await.map_err(|error| {
                    novidia_remote::RemoteError::new("session/get-failed", error.to_string())
                })?;
                Ok(json!({ "session": detail }))
            }
            "cancel" => {
                let id = required_id(&params)?;
                let summary = self.provider.cancel(&id).await.map_err(|error| {
                    novidia_remote::RemoteError::new("session/cancel-failed", error.to_string())
                })?;
                Ok(json!({ "session": summary }))
            }
            other => Err(novidia_remote::RemoteError::new(
                "method/not-found",
                format!("o método `{other}` não existe no namespace `session`"),
            )),
        }
    }
}

/// Serviço remoto que expõe os jobs em background.
pub struct JobRemoteService {
    jobs: Arc<JobRegistry>,
}

impl JobRemoteService {
    pub fn new(jobs: Arc<JobRegistry>) -> Self {
        Self { jobs }
    }
}

#[async_trait]
impl RemoteService for JobRemoteService {
    fn methods(&self) -> Vec<RemoteMethod> {
        vec![
            RemoteMethod {
                name: "list".to_owned(),
                description: Some("Lista os jobs em background.".to_owned()),
                params: Some(RemoteSchema::any(JOB_NAMESPACE, "list")),
            },
            RemoteMethod {
                name: "get".to_owned(),
                description: Some("Devolve o estado de um job.".to_owned()),
                params: Some(RemoteSchema::new(
                    JOB_NAMESPACE,
                    "get",
                    json!({
                        "type": "object",
                        "properties": { "id": { "type": "string" } },
                        "required": ["id"],
                        "additionalProperties": false
                    }),
                )),
            },
            RemoteMethod {
                name: "output".to_owned(),
                description: Some("Devolve a saída de um job a partir de um cursor.".to_owned()),
                params: Some(RemoteSchema::new(
                    JOB_NAMESPACE,
                    "output",
                    json!({
                        "type": "object",
                        "properties": {
                            "id": { "type": "string" },
                            "since": { "type": "integer" }
                        },
                        "required": ["id"],
                        "additionalProperties": false
                    }),
                )),
            },
            RemoteMethod {
                name: "kill".to_owned(),
                description: Some("Interrompe um job em background.".to_owned()),
                params: Some(RemoteSchema::new(
                    JOB_NAMESPACE,
                    "kill",
                    json!({
                        "type": "object",
                        "properties": { "id": { "type": "string" } },
                        "required": ["id"],
                        "additionalProperties": false
                    }),
                )),
            },
        ]
    }

    async fn call(
        &self,
        method: &str,
        params: Value,
    ) -> Result<Value, novidia_remote::RemoteError> {
        match method {
            "list" => {
                let jobs = self.jobs.list().await;
                Ok(json!({ "jobs": jobs }))
            }
            "get" => {
                let id = job_id(&params)?;
                let job = self.jobs.get(&id).await.ok_or_else(|| {
                    novidia_remote::RemoteError::new(
                        "job/not-found",
                        format!("o job `{}` não existe", id.as_str()),
                    )
                })?;
                Ok(json!({ "job": job }))
            }
            "output" => {
                let id = job_id(&params)?;
                let since = params.get("since").and_then(Value::as_u64).unwrap_or(0);
                let output = self.jobs.output(&id, since).await;
                Ok(json!({ "output": output }))
            }
            "kill" => {
                let id = job_id(&params)?;
                self.jobs.kill(&id).await.map_err(|error| {
                    novidia_remote::RemoteError::new("job/kill-failed", error.to_string())
                })?;
                Ok(json!({ "killed": id.as_str() }))
            }
            other => Err(novidia_remote::RemoteError::new(
                "method/not-found",
                format!("o método `{other}` não existe no namespace `job`"),
            )),
        }
    }
}

/// Provider dos eventos remotos, alimentado pelos eventos das sessões.
pub struct RuntimeRemoteEventProvider {
    receiver: tokio::sync::broadcast::Receiver<novidia_host::SessionEvent>,
}

impl RuntimeRemoteEventProvider {
    pub fn new(receiver: tokio::sync::broadcast::Receiver<novidia_host::SessionEvent>) -> Self {
        Self { receiver }
    }
}

#[async_trait]
impl RemoteEventProvider for RuntimeRemoteEventProvider {
    async fn subscribe<'a>(
        &'a self,
        namespace: Option<&'a str>,
    ) -> Result<RemoteEventStream, HostError> {
        let receiver = self.receiver.resubscribe();
        let namespace = namespace.map(str::to_owned);
        let filter = namespace.clone();
        let stream = futures::stream::unfold(
            (receiver, filter),
            move |(mut receiver, namespace)| async move {
                loop {
                    match receiver.recv().await {
                        Ok(event) => {
                            if let Some(wanted) = namespace.as_deref()
                                && wanted != SESSION_NAMESPACE
                            {
                                continue;
                            }
                            let remote = RemoteEvent::Notification {
                                namespace: SESSION_NAMESPACE.to_owned(),
                                event: event.kind.clone(),
                                data: event.data.clone(),
                                id: Some(event.id.to_string()),
                            };
                            return Some((remote, (receiver, namespace)));
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => return None,
                    }
                }
            },
        );
        Ok(Box::pin(stream))
    }
}

/// Monta o registro remoto do harness com os serviços de sessão e de jobs.
pub fn remote_registry(
    provider: Arc<dyn SessionProvider>,
    jobs: Arc<JobRegistry>,
) -> Result<Arc<RemoteRegistry>, novidia_remote::RegistryError> {
    let mut registry = RemoteRegistry::new();
    registry.register(
        SESSION_NAMESPACE,
        Arc::new(SessionRemoteService::new(provider)),
    )?;
    registry.register(JOB_NAMESPACE, Arc::new(JobRemoteService::new(jobs)))?;
    Ok(Arc::new(registry))
}

fn required_id(params: &Value) -> Result<String, novidia_remote::RemoteError> {
    params
        .get("id")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| {
            novidia_remote::RemoteError::new("params/invalid", "o campo `id` é obrigatório")
        })
}

fn job_id(params: &Value) -> Result<novidia_jobs::JobId, novidia_remote::RemoteError> {
    let id = required_id(params)?;
    Ok(novidia_jobs::JobId::new(id))
}
