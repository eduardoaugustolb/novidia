//! Tests of the HTTP transports against a local test server.

use std::sync::Arc;

use novidia_mcp::{HttpConfig, HttpTransport, HttpTransportMode, McpClient, ServerConfig};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;

async fn read_request(stream: &mut TcpStream) -> Option<(String, String)> {
    let mut buffer = Vec::new();
    let mut chunk = [0_u8; 1024];
    loop {
        let read = stream.read(&mut chunk).await.ok()?;
        if read == 0 {
            return None;
        }
        buffer.extend_from_slice(&chunk[..read]);
        let text = String::from_utf8_lossy(&buffer).to_string();
        if let Some(position) = text.find("\r\n\r\n") {
            let headers = text[..position].to_string();
            let mut body = text[position + 4..].to_string();
            let length = headers
                .lines()
                .find_map(|line| {
                    let (name, value) = line.split_once(':')?;
                    if name.trim().eq_ignore_ascii_case("content-length") {
                        value.trim().parse::<usize>().ok()
                    } else {
                        None
                    }
                })
                .unwrap_or(0);
            while body.len() < length {
                let read = stream.read(&mut chunk).await.ok()?;
                if read == 0 {
                    break;
                }
                body.push_str(&String::from_utf8_lossy(&chunk[..read]));
            }
            let path = headers
                .lines()
                .next()
                .and_then(|line| line.split_whitespace().nth(1))
                .unwrap_or_default()
                .to_string();
            return Some((path, body));
        }
    }
}

async fn write_response(stream: &mut TcpStream, status: &str, content_type: &str, body: &str) {
    let response = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nMcp-Session-Id: test-session\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.write_all(response.as_bytes()).await;
    let _ = stream.flush().await;
}

fn answer(method: &str, id: Option<Value>) -> Option<Value> {
    let result = match method {
        "initialize" => json!({
            "protocolVersion": "2025-06-18",
            "capabilities": { "tools": {} },
            "serverInfo": { "name": "http-server", "version": "1.0.0" }
        }),
        "tools/list" => json!({
            "tools": [{ "name": "echo", "inputSchema": { "type": "object" } }]
        }),
        "ping" => json!({}),
        _ => json!({}),
    };
    id.map(|id| json!({ "jsonrpc": "2.0", "id": id, "result": result }))
}

/// A Streamable HTTP server: every POST is answered in the body of the
/// response, either as JSON or as a one-shot SSE stream.
async fn spawn_streamable_server(sse_answer: bool) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("a listener");
    let address = listener.local_addr().expect("an address");
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            tokio::spawn(async move {
                let Some((_path, body)) = read_request(&mut stream).await else {
                    return;
                };
                let Ok(message) = serde_json::from_str::<Value>(&body) else {
                    return;
                };
                let method = message
                    .get("method")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                if message.get("id").is_none() {
                    write_response(&mut stream, "202 Accepted", "application/json", "").await;
                    return;
                }
                let answer =
                    answer(method, message.get("id").cloned()).expect("the request carries an id");
                if sse_answer {
                    let frame = format!("event: message\ndata: {answer}\n\n");
                    write_response(&mut stream, "200 OK", "text/event-stream", &frame).await;
                } else {
                    write_response(
                        &mut stream,
                        "200 OK",
                        "application/json",
                        &answer.to_string(),
                    )
                    .await;
                }
            });
        }
    });
    format!("http://{address}/mcp")
}

/// A legacy HTTP+SSE server: the client opens an event stream and posts its
/// messages to the announced endpoint.
async fn spawn_sse_server() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("a listener");
    let address = listener.local_addr().expect("an address");
    let (sender, receiver) = mpsc::unbounded_channel::<String>();
    let sender = Arc::new(sender);
    let sender_for_loop = Arc::clone(&sender);
    let receiver = Arc::new(tokio::sync::Mutex::new(Some(receiver)));
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let Some((path, body)) = read_request(&mut stream).await else {
                continue;
            };
            if path.starts_with("/sse") {
                let header = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\n";
                let _ = stream.write_all(header.as_bytes()).await;
                let _ = stream
                    .write_all(b"event: endpoint\ndata: /messages\n\n")
                    .await;
                let _ = stream.flush().await;
                let mut guard = receiver.lock().await;
                let Some(mut frames) = guard.take() else {
                    continue;
                };
                drop(guard);
                tokio::spawn(async move {
                    while let Some(frame) = frames.recv().await {
                        if stream.write_all(frame.as_bytes()).await.is_err() {
                            break;
                        }
                        let _ = stream.flush().await;
                    }
                });
                continue;
            }
            let Ok(message) = serde_json::from_str::<Value>(&body) else {
                continue;
            };
            let method = message
                .get("method")
                .and_then(Value::as_str)
                .unwrap_or_default();
            if let Some(answer) = answer(method, message.get("id").cloned()) {
                let _ = sender_for_loop.send(format!("event: message\ndata: {answer}\n\n"));
            }
            write_response(&mut stream, "202 Accepted", "application/json", "").await;
        }
    });
    format!("http://{address}/sse")
}

fn http_config(url: &str, mode: HttpTransportMode) -> ServerConfig {
    ServerConfig::Http(HttpConfig {
        url: url.to_string(),
        headers: Default::default(),
        mode,
    })
}

#[tokio::test]
async fn the_streamable_http_transport_answers_in_json() {
    let url = spawn_streamable_server(false).await;
    let transport = http_config(&url, HttpTransportMode::Streamable)
        .build_transport()
        .expect("a transport");
    let client = McpClient::new(transport);
    client.connect().await.expect("handshake");
    let info = client.server_info().await.expect("server info");
    assert_eq!(info.name, "http-server");
    let tools = client.list_tools().await.expect("tools");
    assert_eq!(tools.len(), 1);
    client.close().await.expect("close");
}

#[tokio::test]
async fn the_streamable_http_transport_answers_in_sse() {
    let url = spawn_streamable_server(true).await;
    let transport = http_config(&url, HttpTransportMode::Streamable)
        .build_transport()
        .expect("a transport");
    let client = McpClient::new(transport);
    client.connect().await.expect("handshake");
    let tools = client.list_tools().await.expect("tools");
    assert_eq!(tools.len(), 1);
    client.close().await.expect("close");
}

#[tokio::test]
async fn the_legacy_sse_transport_works() {
    let url = spawn_sse_server().await;
    let transport = http_config(&url, HttpTransportMode::Sse)
        .build_transport()
        .expect("a transport");
    let client = McpClient::new(transport);
    client.connect().await.expect("handshake");
    let tools = client.list_tools().await.expect("tools");
    assert_eq!(tools.len(), 1);
    client.close().await.expect("close");
}

#[tokio::test]
async fn a_missing_endpoint_is_refused() {
    let error = match HttpTransport::new(HttpConfig {
        url: "not a url".to_string(),
        headers: Default::default(),
        mode: HttpTransportMode::Streamable,
    }) {
        Ok(_) => panic!("the url is invalid"),
        Err(error) => error,
    };
    assert_eq!(error.code(), "MCP_CONFIG_INVALID");
}
