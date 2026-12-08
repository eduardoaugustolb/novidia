//! Testes de integracao do cliente HTTP contra um host mock em thread async.

use std::sync::{Arc, Mutex};

use novidia_sdk::api::Session;
use novidia_sdk::client::{CreateSessionRequest, HarnessClient};
use novidia_sdk::sse::decode_session_event;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};

const CREDENTIAL: &str = "token-de-teste";

struct MockHost {
    base_url: String,
    requests: Arc<Mutex<Vec<String>>>,
}

async fn spawn_mock_host() -> MockHost {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind do host mock");
    let address = listener.local_addr().expect("endereco do host mock");
    let requests = Arc::new(Mutex::new(Vec::new()));

    let recorded = requests.clone();
    tokio::spawn(async move {
        loop {
            let Ok((stream, _)) = listener.accept().await else {
                break;
            };
            let recorded = recorded.clone();
            tokio::spawn(async move {
                let _ = handle_connection(stream, recorded).await;
            });
        }
    });

    MockHost {
        base_url: format!("http://{address}"),
        requests,
    }
}

async fn handle_connection(
    stream: TcpStream,
    recorded: Arc<Mutex<Vec<String>>>,
) -> std::io::Result<()> {
    let mut reader = BufReader::new(stream);
    let mut request_line = String::new();
    reader.read_line(&mut request_line).await?;
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or_default().to_string();
    let target = parts.next().unwrap_or_default().to_string();

    let mut content_length = 0usize;
    let mut authorized = false;
    loop {
        let mut header = String::new();
        let read = reader.read_line(&mut header).await?;
        if read == 0 || header.trim().is_empty() {
            break;
        }
        let lower = header.to_ascii_lowercase();
        if lower.starts_with("content-length:") {
            content_length = lower
                .split(':')
                .nth(1)
                .and_then(|value| value.trim().parse().ok())
                .unwrap_or(0);
        }
        if lower.starts_with("x-novidia-host-token:") {
            authorized = lower.contains(CREDENTIAL);
        }
    }
    let mut body = vec![0_u8; content_length];
    if content_length > 0 {
        reader.read_exact(&mut body).await?;
    }
    let body = String::from_utf8_lossy(&body).to_string();
    let path = target.split('?').next().unwrap_or_default().to_string();
    recorded
        .lock()
        .expect("log do host mock")
        .push(format!("{method} {path} {body} auth={authorized}"));

    let mut stream = reader.into_inner();

    if !authorized {
        let payload = br#"{"error":"unauthorized"}"#;
        let header = format!(
            "HTTP/1.1 401 Unauthorized\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
            payload.len()
        );
        stream.write_all(header.as_bytes()).await?;
        stream.write_all(payload).await?;
        return stream.shutdown().await;
    }

    match (method.as_str(), path.as_str()) {
        ("POST", "/sessions") => {
            let payload = serde_json::json!({
                "id": "sess-1",
                "title": "Sessao de teste",
                "model": "model-a",
                "workspace": "/tmp",
                "state": "idle",
                "createdAt": "2026-01-01T00:00:00.000Z",
                "updatedAt": "2026-01-01T00:00:00.000Z",
                "messageCount": 0,
                "messages": []
            });
            write_json(&mut stream, 201, &payload).await?;
        }
        ("GET", "/sessions") => {
            let payload = serde_json::json!({ "sessions": [session_json()] });
            write_json(&mut stream, 200, &payload).await?;
        }
        ("GET", "/sessions/sess-1") => {
            write_json(&mut stream, 200, &session_json()).await?;
        }
        ("POST", "/sessions/sess-1/messages") => {
            let payload = serde_json::json!({ "accepted": true, "messageId": "msg-1" });
            write_json(&mut stream, 200, &payload).await?;
        }
        ("POST", "/sessions/sess-1/cancel") => {
            let mut session = session_json();
            session["state"] = serde_json::json!("cancelled");
            write_json(&mut stream, 200, &session).await?;
        }
        ("GET", "/sessions/sess-1/events") => {
            let header = "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncache-control: no-cache\r\nconnection: close\r\n\r\n";
            stream.write_all(header.as_bytes()).await?;
            stream
                .write_all(b"id: 1\nevent: assistant.delta\ndata: {\"id\":1,\"sessionId\":\"sess-1\",\"type\":\"assistant.delta\",\"data\":{\"text\":\"ola\"}}\n\n")
                .await?;
            stream.write_all(b": keepalive\n\n").await?;
            stream
                .write_all(b"id: 2\nevent: agent.done\ndata: {\"id\":2,\"sessionId\":\"sess-1\",\"type\":\"agent.done\",\"data\":{}}\n\n")
                .await?;
            stream.flush().await?;
            let _ = stream.shutdown().await;
            return Ok(());
        }
        ("GET", "/models") => {
            let payload = serde_json::json!({ "models": [{
                "id": "model-a",
                "name": "Modelo A",
                "provider": "nvidia",
                "defaultModel": true
            }]});
            write_json(&mut stream, 200, &payload).await?;
        }
        ("POST", "/tools/shell/approve") => {
            let payload = serde_json::json!({ "tool": "shell", "approved": true });
            write_json(&mut stream, 200, &payload).await?;
        }
        _ => {
            write_json(
                &mut stream,
                404,
                &serde_json::json!({ "error": "not found" }),
            )
            .await?;
        }
    }
    let _ = stream.shutdown().await;
    Ok(())
}

fn session_json() -> serde_json::Value {
    serde_json::json!({
        "id": "sess-1",
        "title": "Sessao de teste",
        "model": "model-a",
        "workspace": "/tmp",
        "state": "idle",
        "createdAt": "2026-01-01T00:00:00.000Z",
        "updatedAt": "2026-01-01T00:00:00.000Z",
        "messageCount": 1,
        "messages": [{
            "id": "msg-1",
            "role": "user",
            "text": "ola",
            "createdAt": "2026-01-01T00:00:00.000Z"
        }]
    })
}

async fn write_json(
    stream: &mut TcpStream,
    status: u16,
    payload: &serde_json::Value,
) -> std::io::Result<()> {
    let body = serde_json::to_vec(payload).expect("payload json do mock");
    let reason = if status == 201 { "Created" } else { "OK" };
    let header = format!(
        "HTTP/1.1 {status} {reason}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
        body.len()
    );
    stream.write_all(header.as_bytes()).await?;
    stream.write_all(&body).await?;
    stream.flush().await
}

#[tokio::test]
async fn cria_sessao_envia_mensagem_e_consome_stream() {
    let host = spawn_mock_host().await;
    let client = HarnessClient::new(&host.base_url, CREDENTIAL).expect("cliente");

    let session: Session = client
        .create_session(CreateSessionRequest {
            title: Some("Sessao de teste".to_string()),
            ..CreateSessionRequest::default()
        })
        .await
        .expect("cria sessao");
    assert_eq!(session.id, "sess-1");
    assert_eq!(session.message_count, 0);

    let listed = client.get_session("sess-1").await.expect("le sessao");
    assert_eq!(listed.message_count, 1);
    assert_eq!(listed.messages.expect("mensagens").len(), 1);

    let response = client
        .send_message("sess-1", "ola", Some("model-a".to_string()))
        .await
        .expect("envia mensagem");
    assert!(response.accepted);
    assert_eq!(response.message_id, "msg-1");

    let mut stream = client
        .stream_events("sess-1", None)
        .await
        .expect("abre stream");
    let mut kinds = Vec::new();
    while let Some(item) = stream.next().await.expect("lê stream") {
        if let Some(event) = decode_session_event(&item).expect("decodifica evento") {
            kinds.push(event.kind);
        }
    }
    assert_eq!(kinds, vec!["assistant.delta", "agent.done"]);
    assert_eq!(stream.last_event_id(), Some("2"));

    let requests = host.requests.lock().expect("log do mock").clone();
    assert!(requests.iter().any(|line| line.contains("POST /sessions ")));
    assert!(requests.iter().any(|line| line.contains("auth=true")));
}

#[tokio::test]
async fn credencial_invalida_resulta_em_erro_de_status() {
    let host = spawn_mock_host().await;
    let client = HarnessClient::new(&host.base_url, "token-errado").expect("cliente");
    let error = client.list_sessions().await.expect_err("deve falhar");
    match error {
        novidia_sdk::SdkError::Status { status, .. } => assert_eq!(status, 401),
        other => panic!("erro inesperado: {other}"),
    }
}

#[tokio::test]
async fn lista_modelos_e_aprova_tool() {
    let host = spawn_mock_host().await;
    let client = HarnessClient::new(&host.base_url, CREDENTIAL).expect("cliente");

    let models = client.list_models().await.expect("lista modelos");
    assert_eq!(models.len(), 1);
    assert_eq!(models[0].id, "model-a");
    assert!(models[0].default_model);

    let outcome = client
        .approve_tool(
            "shell",
            &novidia_sdk::client::ToolApproval::allow(
                Some("sess-1".to_string()),
                Some("ap-1".to_string()),
            ),
        )
        .await
        .expect("aprova tool");
    assert_eq!(outcome["approved"], serde_json::json!(true));
}
