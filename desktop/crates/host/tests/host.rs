use std::time::Duration;

use futures::StreamExt;
use novidia_host::{CREDENTIAL_HEADER, Host, HostConfig, HostDependencies};
use serde_json::Value;

#[derive(Clone)]
struct TestHost {
    base_url: String,
    credential: String,
    client: reqwest::Client,
}

impl TestHost {
    async fn start() -> TestHost {
        let host = Host::bind(HostConfig::default(), HostDependencies::in_memory())
            .await
            .expect("host deveria fazer bind");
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

async fn create_session(host: &TestHost) -> String {
    let response = host
        .request(reqwest::Method::POST, "/sessions")
        .json(&serde_json::json!({ "title": "Sessão de teste" }))
        .send()
        .await
        .expect("requisição de criação falhou");
    assert_eq!(response.status(), 201);
    let body: Value = response.json().await.expect("corpo inválido");
    body["id"].as_str().expect("sessão sem id").to_string()
}

async fn read_sse_until(
    host: &TestHost,
    path: &str,
    last_event_id: Option<&str>,
    needle: &str,
) -> String {
    let mut request = host.request(reqwest::Method::GET, path);
    if let Some(cursor) = last_event_id {
        request = request.header("last-event-id", cursor);
    }
    let response = request.send().await.expect("requisição SSE falhou");
    assert_eq!(response.status(), 200);
    assert_eq!(
        response
            .headers()
            .get("content-type")
            .and_then(|value| value.to_str().ok()),
        Some("text/event-stream")
    );
    let mut stream = response.bytes_stream();
    let mut buffer = String::new();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while tokio::time::Instant::now() < deadline {
        let chunk = tokio::time::timeout(Duration::from_secs(5), stream.next())
            .await
            .expect("timeout lendo SSE")
            .expect("stream SSE terminou")
            .expect("chunk inválido");
        buffer.push_str(&String::from_utf8_lossy(&chunk));
        if buffer.contains(needle) {
            return buffer;
        }
    }
    panic!("evento SSE {needle:?} não chegou: {buffer:?}");
}

#[tokio::test]
async fn health_responde_sem_credencial() {
    let host = TestHost::start().await;
    let response = host
        .client
        .get(format!("{}/health", host.base_url))
        .send()
        .await
        .expect("requisição de health falhou");
    assert_eq!(response.status(), 200);
    let body: Value = response.json().await.expect("corpo inválido");
    assert_eq!(body["status"], "ok");
}

#[tokio::test]
async fn rotas_internas_exigem_credencial() {
    let host = TestHost::start().await;
    for (method, path) in [
        (reqwest::Method::GET, "/sessions"),
        (reqwest::Method::POST, "/sessions"),
        (reqwest::Method::GET, "/models"),
    ] {
        let response = host
            .client
            .request(method, format!("{}{path}", host.base_url))
            .send()
            .await
            .expect("requisição sem credencial falhou");
        assert_eq!(response.status(), 401, "rota {path} não exigiu credencial");
    }
}

#[tokio::test]
async fn cria_e_lista_sessoes() {
    let host = TestHost::start().await;
    let id = create_session(&host).await;

    let response = host
        .request(reqwest::Method::GET, "/sessions")
        .send()
        .await
        .expect("listagem falhou");
    assert_eq!(response.status(), 200);
    let body: Value = response.json().await.expect("corpo inválido");
    let sessions = body["sessions"].as_array().expect("lista de sessões");
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0]["id"], id.as_str());
    assert_eq!(sessions[0]["title"], "Sessão de teste");

    let response = host
        .request(reqwest::Method::GET, &format!("/sessions/{id}"))
        .send()
        .await
        .expect("detalhe falhou");
    assert_eq!(response.status(), 200);
    let detail: Value = response.json().await.expect("corpo inválido");
    assert_eq!(detail["id"], id.as_str());
    assert_eq!(detail["state"], "idle");
}

#[tokio::test]
async fn streaming_sse_entrega_eventos_e_permite_reconexao() {
    let host = TestHost::start().await;
    let id = create_session(&host).await;
    let events_path = format!("/sessions/{id}/events");

    let sse = tokio::spawn({
        let host = TestHost::clone(&host);
        let path = events_path.clone();
        async move { read_sse_until(&host, &path, None, "agent.done").await }
    });

    let response = host
        .request(reqwest::Method::POST, &format!("/sessions/{id}/messages"))
        .json(&serde_json::json!({ "text": "Olá, harness" }))
        .send()
        .await
        .expect("envio de mensagem falhou");
    assert_eq!(response.status(), 200);
    let body: Value = response.json().await.expect("corpo inválido");
    assert_eq!(body["accepted"], true);

    let received = sse.await.expect("tarefa SSE falhou");
    assert!(received.contains("event: agent.started"), "{received}");
    assert!(received.contains("event: assistant.delta"), "{received}");
    assert!(received.contains("event: agent.done"), "{received}");
    assert!(received.contains("id: 1"), "{received}");

    // Reconexão com cursor: o host repõe apenas os eventos posteriores ao cursor.
    let replay = read_sse_until(&host, &events_path, Some("1"), "event: agent.done").await;
    assert!(!replay.contains("event: agent.started"), "{replay}");
    assert!(replay.contains("event: assistant.delta"), "{replay}");
}
