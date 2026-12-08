//! Testes de integração do gateway remoto do host.

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use novidia_host::{
    CREDENTIAL_HEADER, Host, HostConfig, HostDependencies, HostError, RemoteEventProvider,
    RemoteEventStream,
};
use novidia_remote::{
    RemoteClient, RemoteError, RemoteEvent, RemoteMethod, RemoteRegistry, RemoteRequest,
    RemoteResponse, RemoteSchema, RemoteService,
};
use serde_json::{Value, json};

/// Serviço remoto fake com um método `echo` validado por schema.
struct FakeService;

#[async_trait]
impl RemoteService for FakeService {
    fn methods(&self) -> Vec<RemoteMethod> {
        vec![RemoteMethod::with_schema(
            "echo",
            RemoteSchema::new(
                "demo",
                "echo",
                json!({
                    "type": "object",
                    "properties": { "value": { "type": "string" } },
                    "required": ["value"],
                    "additionalProperties": false
                }),
            ),
        )]
    }

    async fn call(&self, method: &str, params: Value) -> Result<Value, RemoteError> {
        match method {
            "echo" => Ok(json!({ "echoed": params["value"] })),
            other => Err(RemoteError::new(
                "method/not-found",
                format!("unknown method `{other}`"),
            )),
        }
    }
}

/// Provider de eventos fake que entrega um único evento e encerra o stream.
struct FakeEventProvider;

#[async_trait]
impl RemoteEventProvider for FakeEventProvider {
    async fn subscribe<'a>(
        &'a self,
        _namespace: Option<&'a str>,
    ) -> Result<RemoteEventStream, HostError> {
        let event = RemoteEvent::Notification {
            namespace: "demo".to_string(),
            event: "agent.started".to_string(),
            data: json!({ "messageId": "m1" }),
            id: Some("evt-1".to_string()),
        };
        Ok(Box::pin(futures::stream::iter(vec![event])))
    }
}

struct TestHost {
    base_url: String,
    credential: String,
    client: reqwest::Client,
}

impl TestHost {
    async fn start() -> TestHost {
        let config = HostConfig {
            credential: Some("token-de-teste".to_string()),
            ..HostConfig::default()
        };
        let host = Host::bind(config, HostDependencies::in_memory())
            .await
            .expect("host deveria fazer bind");

        let mut registry = RemoteRegistry::new();
        registry
            .register_service("demo", FakeService)
            .expect("namespace demo deveria ser registrado");
        host.set_remote_registry(Arc::new(registry));
        host.set_remote_event_provider(Arc::new(FakeEventProvider));

        let base_url = host.base_url();
        let credential = host.credential().to_string();
        host.spawn();
        TestHost {
            base_url,
            credential,
            client: reqwest::Client::new(),
        }
    }

    fn request(&self, method: reqwest::Method, path: &str) -> reqwest::RequestBuilder {
        self.client
            .request(method, format!("{}{path}", self.base_url))
            .header(CREDENTIAL_HEADER, &self.credential)
    }
}

async fn call_remote(host: &TestHost, request: &RemoteRequest) -> (u16, RemoteResponse) {
    let response = host
        .request(reqwest::Method::POST, "/remote/call")
        .json(request)
        .send()
        .await
        .expect("chamada remota falhou");
    let status = response.status().as_u16();
    let body = response
        .json::<RemoteResponse>()
        .await
        .expect("corpo inválido");
    (status, body)
}

#[tokio::test]
async fn remote_call_despacha_uma_chamada_valida() {
    let host = TestHost::start().await;
    let request = RemoteRequest::new("req-1", "demo", "echo", json!({ "value": "oi" }));

    let (status, response) = call_remote(&host, &request).await;

    assert_eq!(status, 200);
    assert!(response.ok, "{response:?}");
    assert_eq!(response.id, "req-1");
    assert_eq!(response.error, None);
    assert_eq!(response.result, Some(json!({ "echoed": "oi" })));
}

#[tokio::test]
async fn remote_call_reporta_namespace_desconhecido() {
    let host = TestHost::start().await;
    let request = RemoteRequest::new("req-2", "inexistente", "echo", json!({}));

    let (status, response) = call_remote(&host, &request).await;

    assert_eq!(status, 200);
    assert!(!response.ok);
    assert_eq!(response.id, "req-2");
    let error = response.error.expect("erro ausente");
    assert_eq!(error.code, "namespace/not-found");
    assert!(!error.retryable);
}

#[tokio::test]
async fn remote_call_reporta_metodo_desconhecido() {
    let host = TestHost::start().await;
    let request = RemoteRequest::new("req-3", "demo", "inexistente", json!({}));

    let (status, response) = call_remote(&host, &request).await;

    assert_eq!(status, 200);
    assert!(!response.ok);
    let error = response.error.expect("erro ausente");
    assert_eq!(error.code, "method/not-found");
}

#[tokio::test]
async fn remote_call_rejeita_params_invalidos() {
    let host = TestHost::start().await;
    let request = RemoteRequest::new("req-4", "demo", "echo", json!({ "value": 42 }));

    let (status, response) = call_remote(&host, &request).await;

    assert_eq!(status, 200);
    assert!(!response.ok);
    let error = response.error.expect("erro ausente");
    assert_eq!(error.code, "params/invalid");
}

#[tokio::test]
async fn remote_call_rejeita_envelope_malformado() {
    let host = TestHost::start().await;

    let response = host
        .request(reqwest::Method::POST, "/remote/call")
        .header("content-type", "application/json")
        .body("{\"id\": 42, \"namespace\": \"demo\"}")
        .send()
        .await
        .expect("requisição falhou");

    assert_eq!(response.status(), 400);
    let body = response
        .json::<RemoteResponse>()
        .await
        .expect("corpo inválido");
    assert!(!body.ok);
    let error = body.error.expect("erro ausente");
    assert_eq!(error.code, "request/invalid");
}

#[tokio::test]
async fn remote_events_publica_o_stream_sse() {
    let host = TestHost::start().await;

    let mut response = host
        .request(reqwest::Method::GET, "/remote/events?namespace=demo")
        .send()
        .await
        .expect("abertura do stream falhou");

    assert_eq!(response.status(), 200);
    let content_type = response
        .headers()
        .get("content-type")
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_string();
    assert!(
        content_type.starts_with("text/event-stream"),
        "content-type inesperado: {content_type}"
    );

    let mut buffer = String::new();
    let event: RemoteEvent = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if let Some(data) = buffer.lines().find_map(|line| line.strip_prefix("data: "))
                && let Ok(event) = serde_json::from_str::<RemoteEvent>(data)
            {
                return event;
            }
            let chunk = response
                .chunk()
                .await
                .expect("leitura do stream falhou")
                .expect("stream encerrado antes do evento");
            buffer.push_str(&String::from_utf8_lossy(&chunk));
        }
    })
    .await
    .expect("timeout esperando o evento remoto");

    assert!(buffer.contains("event: agent.started"), "{buffer}");
    assert!(buffer.contains("id: evt-1"), "{buffer}");
    match event {
        RemoteEvent::Notification {
            namespace,
            event,
            data,
            id,
        } => {
            assert_eq!(namespace, "demo");
            assert_eq!(event, "agent.started");
            assert_eq!(data, json!({ "messageId": "m1" }));
            assert_eq!(id.as_deref(), Some("evt-1"));
        }
        other => panic!("evento inesperado: {other:?}"),
    }
}

#[tokio::test]
async fn remote_events_sao_lidos_pelo_cliente_remoto() {
    let host = TestHost::start().await;
    let client = RemoteClient::new(host.base_url.clone(), host.credential.clone())
        .expect("cliente remoto deveria ser criado");
    let mut receiver = client.subscribe("demo");

    let event = tokio::time::timeout(Duration::from_secs(10), receiver.recv())
        .await
        .expect("timeout esperando o evento")
        .expect("stream remoto encerrado");

    match event {
        RemoteEvent::Notification {
            namespace,
            event,
            data,
            id,
        } => {
            assert_eq!(namespace, "demo");
            assert_eq!(event, "agent.started");
            assert_eq!(id.as_deref(), Some("evt-1"));
            let inner: RemoteEvent =
                serde_json::from_value(data).expect("data não é um RemoteEvent serializado");
            match inner {
                RemoteEvent::Notification {
                    namespace,
                    event,
                    data,
                    ..
                } => {
                    assert_eq!(namespace, "demo");
                    assert_eq!(event, "agent.started");
                    assert_eq!(data, json!({ "messageId": "m1" }));
                }
                other => panic!("evento inesperado: {other:?}"),
            }
        }
        other => panic!("evento inesperado: {other:?}"),
    }
}

#[tokio::test]
async fn gateway_vazio_responde_sem_servicos_registrados() {
    let config = HostConfig {
        credential: Some("token-de-teste".to_string()),
        ..HostConfig::default()
    };
    let host = Host::bind(config, HostDependencies::in_memory())
        .await
        .expect("host deveria fazer bind");
    let base_url = host.base_url();
    let credential = host.credential().to_string();
    host.spawn();

    let response = reqwest::Client::new()
        .post(format!("{base_url}/remote/call"))
        .header(CREDENTIAL_HEADER, &credential)
        .json(&RemoteRequest::new("req-6", "demo", "echo", json!({})))
        .send()
        .await
        .expect("chamada remota falhou");
    assert_eq!(response.status(), 200);
    let body = response
        .json::<RemoteResponse>()
        .await
        .expect("corpo inválido");
    assert!(!body.ok);
    assert_eq!(
        body.error.expect("erro ausente").code,
        "namespace/not-found"
    );

    let response = reqwest::Client::new()
        .get(format!("{base_url}/remote/events"))
        .header(CREDENTIAL_HEADER, &credential)
        .send()
        .await
        .expect("abertura do stream falhou");
    assert_eq!(response.status(), 200);
    let content_type = response
        .headers()
        .get("content-type")
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_string();
    assert!(
        content_type.starts_with("text/event-stream"),
        "content-type inesperado: {content_type}"
    );
}

#[tokio::test]
async fn rotas_remotas_exigem_credencial() {
    let host = TestHost::start().await;

    let response = host
        .client
        .post(format!("{}/remote/call", host.base_url))
        .json(&RemoteRequest::new(
            "req-5",
            "demo",
            "echo",
            json!({ "value": "oi" }),
        ))
        .send()
        .await
        .expect("requisição falhou");
    assert_eq!(response.status(), 401);

    let response = host
        .client
        .get(format!("{}/remote/events", host.base_url))
        .send()
        .await
        .expect("requisição falhou");
    assert_eq!(response.status(), 401);
}
