use std::time::Duration;

use futures::StreamExt;
use ivvo_host::{CREDENTIAL_HEADER, Host, HostConfig, HostDependencies};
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
    let legacy = host.client.get(format!("{}/sessions", host.base_url))
        .header("x-novidia-host-token", &host.credential);
    assert_eq!(legacy.send().await.expect("legacy credential").status(), 200);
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

#[tokio::test]
async fn continue_reenvia_turno_sem_nova_mensagem() {
    let host = TestHost::start().await;
    let id = create_session(&host).await;
    let events_path = format!("/sessions/{id}/events");

    let first = tokio::spawn({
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
    first.await.expect("tarefa SSE falhou");

    // Turno concluído: continue deve disparar um novo ciclo sem anexar mensagem.
    let second = tokio::spawn({
        let host = TestHost::clone(&host);
        let path = events_path.clone();
        async move { read_sse_until(&host, &path, None, "agent.done").await }
    });
    // Pequena espera para o leitor SSE conectar antes do continue publicar.
    tokio::time::sleep(Duration::from_millis(50)).await;
    let response = host
        .request(reqwest::Method::POST, &format!("/sessions/{id}/continue"))
        .json(&serde_json::json!({}))
        .send()
        .await
        .expect("continue falhou");
    assert_eq!(response.status(), 200);
    let body: Value = response.json().await.expect("corpo inválido");
    assert_eq!(body["accepted"], true);
    let received = second.await.expect("tarefa SSE falhou");
    assert!(received.contains("event: agent.started"), "{received}");
    assert!(received.contains("event: agent.done"), "{received}");

    // Nenhuma mensagem nova foi anexada: continua só a do usuário.
    let response = host
        .request(reqwest::Method::GET, &format!("/sessions/{id}"))
        .send()
        .await
        .expect("detalhe falhou");
    assert_eq!(response.status(), 200);
    let detail: Value = response.json().await.expect("corpo inválido");
    let messages = detail["messages"].as_array().expect("mensagens");
    assert_eq!(messages.len(), 1, "{detail}");
    assert_eq!(messages[0]["role"], "user");

    let response = host
        .request(reqwest::Method::POST, "/sessions/inexistente/continue")
        .json(&serde_json::json!({}))
        .send()
        .await
        .expect("continue de sessão inexistente falhou");
    assert_eq!(response.status(), 404);
}

#[tokio::test]
async fn host_identity_exige_credencial_e_retorna_metadados() {
    let host = TestHost::start().await;
    let unauth = host
        .client
        .get(format!("{}/host/identity", host.base_url))
        .send()
        .await
        .expect("requisição sem token falhou");
    assert_eq!(unauth.status(), 401);

    let response = host
        .request(reqwest::Method::GET, "/host/identity")
        .send()
        .await
        .expect("requisição de identidade falhou");
    assert_eq!(response.status(), 200);
    assert_eq!(
        response
            .headers()
            .get("x-content-type-options")
            .and_then(|v| v.to_str().ok()),
        Some("nosniff")
    );
    let identity: ivvo_host::HostIdentity = response.json().await.expect("JSON inválido");
    assert!(!identity.instance_id.is_empty());
    assert_eq!(
        identity.protocol_version,
        ivvo_host::HOST_PROTOCOL_VERSION
    );
    assert_eq!(identity.pid, std::process::id());
}

#[tokio::test]
async fn rejeita_dns_rebinding_e_cross_origin() {
    let host = TestHost::start().await;
    let bad_host = host
        .request(reqwest::Method::GET, "/health")
        .header("host", "evil.example:8798")
        .send()
        .await
        .expect("requisição com Host inválido falhou");
    assert_eq!(bad_host.status(), 403);

    let bad_origin = host
        .request(reqwest::Method::GET, "/health")
        .header("origin", "https://evil.example")
        .send()
        .await
        .expect("requisição com Origin falhou");
    assert_eq!(bad_origin.status(), 403);
}

#[tokio::test]
async fn host_shutdown_exige_credencial_e_encerra_servidor() {
    let host = Host::bind(HostConfig::default(), HostDependencies::in_memory())
        .await
        .expect("host deveria fazer bind");
    let base_url = host.base_url();
    let credential = host.credential().to_string();
    let handle =
        tokio::spawn(async move { host.serve_with_shutdown(std::future::pending::<()>()).await });

    let client = reqwest::Client::new();
    let unauth = client
        .post(format!("{base_url}/host/shutdown"))
        .send()
        .await
        .expect("POST shutdown sem token falhou");
    assert_eq!(unauth.status(), 401);

    let auth = client
        .post(format!("{base_url}/host/shutdown"))
        .header(CREDENTIAL_HEADER, credential)
        .send()
        .await
        .expect("POST shutdown autorizado falhou");
    assert_eq!(auth.status(), 200);

    let result = tokio::time::timeout(Duration::from_secs(3), handle)
        .await
        .expect("host não encerrou após shutdown")
        .expect("task falhou");
    assert!(result.is_ok());
}
