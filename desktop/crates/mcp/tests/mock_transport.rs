//! Tests of the client on top of a custom transport.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use novidia_mcp::{McpClient, McpError, McpTransport};
use serde_json::{Value, json};
use tokio::sync::{Mutex, mpsc};

/// The scripted answer of the mock transport.
type Handler = Arc<dyn Fn(&Value) -> Option<Value> + Send + Sync>;

/// A transport that answers every request with a scripted response.
struct MockTransport {
    sent: Mutex<Vec<Value>>,
    inbox_tx: mpsc::UnboundedSender<Value>,
    inbox_rx: Mutex<mpsc::UnboundedReceiver<Value>>,
    closed: AtomicBool,
    handler: Handler,
}

impl MockTransport {
    fn new(handler: Handler) -> Self {
        let (inbox_tx, inbox_rx) = mpsc::unbounded_channel();
        MockTransport {
            sent: Mutex::new(Vec::new()),
            inbox_tx,
            inbox_rx: Mutex::new(inbox_rx),
            closed: AtomicBool::new(false),
            handler,
        }
    }

    async fn sent(&self) -> Vec<Value> {
        self.sent.lock().await.clone()
    }
}

#[async_trait]
impl McpTransport for MockTransport {
    async fn send(&self, message: &Value) -> novidia_mcp::McpResult<()> {
        self.sent.lock().await.push(message.clone());
        if let Some(answer) = (self.handler)(message) {
            let _ = self.inbox_tx.send(answer);
        }
        Ok(())
    }

    async fn recv(&self) -> novidia_mcp::McpResult<Option<Value>> {
        let mut inbox = self.inbox_rx.lock().await;
        Ok(inbox.recv().await)
    }

    async fn close(&self) -> novidia_mcp::McpResult<()> {
        self.closed.store(true, Ordering::Relaxed);
        Ok(())
    }

    fn description(&self) -> String {
        "mock".to_string()
    }
}

fn initialize_answer(message: &Value) -> Option<Value> {
    match message.get("method").and_then(Value::as_str) {
        Some("initialize") => Some(json!({
            "jsonrpc": "2.0",
            "id": message.get("id").cloned().unwrap_or(Value::Null),
            "result": {
                "protocolVersion": "2025-06-18",
                "capabilities": { "tools": {}, "completions": {} },
                "serverInfo": { "name": "mock-server", "version": "0.1.0" }
            }
        })),
        Some("ping") => Some(json!({
            "jsonrpc": "2.0",
            "id": message.get("id").cloned().unwrap_or(Value::Null),
            "result": {}
        })),
        _ => None,
    }
}

#[tokio::test]
async fn the_client_sends_monotonic_request_ids() {
    let transport = Arc::new(MockTransport::new(Arc::new(initialize_answer)));
    let client = McpClient::new(transport.clone());
    client.connect().await.expect("handshake");
    client.ping().await.expect("ping");
    client.ping().await.expect("ping");

    let sent = transport.sent().await;
    let ids: Vec<i64> = sent
        .iter()
        .filter(|message| message.get("method").and_then(Value::as_str) == Some("ping"))
        .filter_map(|message| message.get("id").and_then(Value::as_i64))
        .collect();
    assert_eq!(ids, vec![2, 3]);

    let initialized = sent
        .iter()
        .find(|message| {
            message.get("method").and_then(Value::as_str) == Some("notifications/initialized")
        })
        .expect("the initialized notification");
    assert!(initialized.get("id").is_none());
}

#[tokio::test]
async fn a_json_rpc_error_is_reported_with_its_code() {
    let handler = Arc::new(|message: &Value| -> Option<Value> {
        if message.get("method").and_then(Value::as_str) == Some("tools/list") {
            return Some(json!({
                "jsonrpc": "2.0",
                "id": message.get("id").cloned().unwrap_or(Value::Null),
                "error": { "code": -32601, "message": "method not found", "data": { "method": "tools/list" } }
            }));
        }
        initialize_answer(message)
    });
    let transport = Arc::new(MockTransport::new(handler));
    let client = McpClient::new(transport);
    client.connect().await.expect("handshake");
    let error = client.list_tools().await.expect_err("the server refuses");
    assert_eq!(error.rpc_code(), Some(-32601));
    assert_eq!(error.code(), "MCP_REQUEST_FAILED");
}

#[tokio::test]
async fn a_request_without_an_answer_times_out() {
    let transport = Arc::new(MockTransport::new(Arc::new(|_| None)));
    let client = McpClient::new(transport);
    client.set_request_timeout(Duration::from_millis(80)).await;
    client.start().await.expect("start");
    let error = client.ping().await.expect_err("the answer never arrives");
    assert_eq!(error.code(), "MCP_TIMEOUT");
}

#[tokio::test]
async fn the_client_answers_a_request_of_the_server() {
    let transport = Arc::new(MockTransport::new(Arc::new(initialize_answer)));
    let client = McpClient::new(transport.clone());
    client.connect().await.expect("handshake");

    let request = json!({
        "jsonrpc": "2.0",
        "id": 99,
        "method": "ping"
    });
    transport
        .inbox_tx
        .send(request)
        .expect("the request is delivered");
    tokio::time::sleep(Duration::from_millis(100)).await;

    let sent = transport.sent().await;
    let answer = sent
        .iter()
        .find(|message| message.get("id").and_then(Value::as_i64) == Some(99))
        .expect("the client answered the request");
    assert_eq!(answer.get("result"), Some(&json!({})));
}

#[tokio::test]
async fn a_closed_client_refuses_new_requests() {
    let transport = Arc::new(MockTransport::new(Arc::new(initialize_answer)));
    let client = McpClient::new(transport);
    client.connect().await.expect("handshake");
    client.close().await.expect("close");
    assert!(client.is_closed());
    let error = client.ping().await.expect_err("the client is closed");
    assert!(matches!(error, McpError::Closed(_)));
}

#[tokio::test]
async fn the_permission_check_can_refuse_a_tool_call() {
    let handler = Arc::new(|message: &Value| -> Option<Value> {
        match message.get("method").and_then(Value::as_str) {
            Some("initialize") => initialize_answer(message),
            Some("tools/call") => Some(json!({
                "jsonrpc": "2.0",
                "id": message.get("id").cloned().unwrap_or(Value::Null),
                "result": { "content": [{ "type": "text", "text": "called" }] }
            })),
            _ => None,
        }
    });
    let transport = Arc::new(MockTransport::new(handler));
    let client = McpClient::new(transport);
    client.connect().await.expect("handshake");
    client
        .set_permission_checker(Arc::new(|name: &str, _arguments: &Value| name != "danger"))
        .await;
    let result = client
        .call_tool("safe", json!({}))
        .await
        .expect("the call is allowed");
    assert_eq!(result.text(), "called");
    let error = client
        .call_tool("danger", json!({}))
        .await
        .expect_err("the call is refused");
    assert_eq!(error.code(), "MCP_PERMISSION_DENIED");
}
