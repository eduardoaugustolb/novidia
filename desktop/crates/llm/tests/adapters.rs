use std::time::Duration;

use futures::StreamExt;
use novidia_llm::{
    AdapterConfig, AnthropicAdapter, ChatRequest, LlmAdapter, LlmError, Message,
    NvidiaPlaygroundAdapter, OpenAiAdapter, RetryPolicy, StreamEvent, ToolCall,
};
use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

struct ScriptedResponse {
    status: u16,
    reason: &'static str,
    headers: Vec<(&'static str, String)>,
    body: Vec<Vec<u8>>,
    hang: bool,
}

impl ScriptedResponse {
    fn json(status: u16, reason: &'static str, body: serde_json::Value) -> Self {
        Self {
            status,
            reason,
            headers: vec![("content-type", "application/json".to_owned())],
            body: vec![body.to_string().into_bytes()],
            hang: false,
        }
    }

    fn sse(chunks: Vec<Vec<u8>>) -> Self {
        Self {
            status: 200,
            reason: "OK",
            headers: vec![("content-type", "text/event-stream".to_owned())],
            body: chunks,
            hang: false,
        }
    }

    /// Accepts the request and never answers, so the client hits its timeout.
    fn hanging() -> Self {
        Self {
            status: 200,
            reason: "OK",
            headers: Vec::new(),
            body: Vec::new(),
            hang: true,
        }
    }
}

/// Starts a tiny HTTP/1.1 server that answers one scripted response per connection.
async fn spawn_server(responses: Vec<ScriptedResponse>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let address = listener.local_addr().expect("addr");
    tokio::spawn(async move {
        for response in responses {
            let Ok((mut socket, _)) = listener.accept().await else {
                break;
            };
            read_request(&mut socket).await;
            if response.hang {
                std::future::pending::<()>().await;
            }
            let mut head = format!("HTTP/1.1 {} {}\r\n", response.status, response.reason);
            for (name, value) in &response.headers {
                head.push_str(&format!("{name}: {value}\r\n"));
            }
            head.push_str("Connection: close\r\n\r\n");
            if socket.write_all(head.as_bytes()).await.is_err() {
                continue;
            }
            for chunk in response.body {
                if socket.write_all(&chunk).await.is_err() {
                    break;
                }
                let _ = socket.flush().await;
            }
            let _ = socket.shutdown().await;
        }
    });
    format!("http://{address}")
}

async fn read_request(socket: &mut tokio::net::TcpStream) {
    let mut buffer = Vec::new();
    let mut scratch = [0u8; 2048];
    let header_end = loop {
        let Ok(read) = socket.read(&mut scratch).await else {
            return;
        };
        if read == 0 {
            return;
        }
        buffer.extend_from_slice(&scratch[..read]);
        if let Some(position) = buffer.windows(4).position(|window| window == b"\r\n\r\n") {
            break position + 4;
        }
    };
    let headers = String::from_utf8_lossy(&buffer[..header_end]).to_lowercase();
    let length = headers
        .lines()
        .find_map(|line| line.strip_prefix("content-length:"))
        .and_then(|value| value.trim().parse::<usize>().ok())
        .unwrap_or(0);
    while buffer.len() < header_end + length {
        let Ok(read) = socket.read(&mut scratch).await else {
            return;
        };
        if read == 0 {
            return;
        }
        buffer.extend_from_slice(&scratch[..read]);
    }
}

fn openai_adapter(base_url: &str) -> OpenAiAdapter {
    OpenAiAdapter::new(base_url, Some("test-key".to_owned())).expect("adapter")
}

fn fast_retry() -> AdapterConfig {
    AdapterConfig::default().with_retry(
        RetryPolicy::default()
            .with_max_retries(2)
            .with_initial_delay(Duration::from_millis(1)),
    )
}

#[tokio::test]
async fn streams_text_deltas_and_usage() {
    let body = concat!(
        "data: {\"choices\":[{\"delta\":{\"content\":\"Hello\"},\"finish_reason\":null}]}\n\n",
        "data: {\"choices\":[{\"delta\":{\"content\":\", world\"},\"finish_reason\":null}]}\n\n",
        "data: {\"choices\":[],\"usage\":{\"prompt_tokens\":3,\"completion_tokens\":2,\"total_tokens\":5}}\n\n",
        "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
        "data: [DONE]\n\n",
    );
    let base_url = spawn_server(vec![ScriptedResponse::sse(vec![body.as_bytes().to_vec()])]).await;
    let adapter = openai_adapter(&base_url);

    let request = ChatRequest::new("gpt-test").with_messages(vec![Message::user("hi")]);
    let events: Vec<StreamEvent> = adapter
        .stream(request)
        .await
        .expect("stream")
        .collect()
        .await;

    assert_eq!(
        events[0],
        StreamEvent::TextDelta("Hello".to_owned()),
        "first delta"
    );
    assert_eq!(events[1], StreamEvent::TextDelta(", world".to_owned()));
    assert!(
        events
            .iter()
            .any(|event| matches!(event, StreamEvent::Usage(usage) if usage.total_tokens == 5))
    );
    assert_eq!(
        events.last(),
        Some(&StreamEvent::Done {
            finish_reason: Some("stop".to_owned())
        })
    );
}

#[tokio::test]
async fn streams_tool_calls_accumulating_arguments() {
    let body = concat!(
        "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_1\",\"function\":{\"name\":\"lookup\",\"arguments\":\"{\\\"q\\\":\"}}]},\"finish_reason\":null}]}\n\n",
        "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"\\\"rust\\\"}\"}}]},\"finish_reason\":null}]}\n\n",
        "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"tool_calls\"}]}\n\n",
        "data: [DONE]\n\n",
    );
    let base_url = spawn_server(vec![ScriptedResponse::sse(vec![body.as_bytes().to_vec()])]).await;
    let adapter = openai_adapter(&base_url);

    let events: Vec<StreamEvent> = adapter
        .stream(ChatRequest::new("gpt-test"))
        .await
        .expect("stream")
        .collect()
        .await;

    let call = events
        .iter()
        .find_map(|event| match event {
            StreamEvent::ToolCall(call) => Some(call),
            _ => None,
        })
        .expect("tool call");
    assert_eq!(
        call,
        &ToolCall::new("call_1", "lookup", json!({ "q": "rust" }))
    );
}

#[tokio::test]
async fn maps_upstream_http_error() {
    let base_url = spawn_server(vec![ScriptedResponse::json(
        500,
        "Internal Server Error",
        json!({"error": {"message": "upstream exploded"}}),
    )])
    .await;
    let adapter = openai_adapter(&base_url);

    let error = match adapter.stream(ChatRequest::new("gpt-test")).await {
        Ok(_) => panic!("expected an upstream failure"),
        Err(error) => error,
    };

    match error {
        LlmError::HttpStatus {
            status, message, ..
        } => {
            assert_eq!(status, 500);
            assert_eq!(message, "upstream exploded");
        }
        other => panic!("unexpected error: {other}"),
    }
}

#[tokio::test]
async fn retries_rate_limited_requests() {
    let ok_body = concat!(
        "data: {\"choices\":[{\"delta\":{\"content\":\"recovered\"},\"finish_reason\":null}]}\n\n",
        "data: [DONE]\n\n",
    );
    let base_url = spawn_server(vec![
        ScriptedResponse::json(
            429,
            "Too Many Requests",
            json!({"error": {"message": "slow down"}}),
        ),
        ScriptedResponse::sse(vec![ok_body.as_bytes().to_vec()]),
    ])
    .await;
    let adapter = OpenAiAdapter::with_config(base_url, None, fast_retry()).expect("adapter");

    let events: Vec<StreamEvent> = adapter
        .stream(ChatRequest::new("gpt-test"))
        .await
        .expect("stream")
        .collect()
        .await;

    assert_eq!(
        events[0],
        StreamEvent::TextDelta("recovered".to_owned()),
        "retry answered with the second response"
    );
}

#[tokio::test]
async fn parses_fragmented_sse_payloads() {
    let payload = "data: {\"choices\":[{\"delta\":{\"content\":\"olá\"}}]}\n\ndata: [DONE]\n\n";
    let bytes = payload.as_bytes();
    let middle = bytes.len() / 2;
    let base_url = spawn_server(vec![ScriptedResponse::sse(vec![
        bytes[..middle].to_vec(),
        bytes[middle..].to_vec(),
    ])])
    .await;
    let adapter = openai_adapter(&base_url);

    let events: Vec<StreamEvent> = adapter
        .stream(ChatRequest::new("gpt-test"))
        .await
        .expect("stream")
        .collect()
        .await;

    assert_eq!(
        events[0],
        StreamEvent::TextDelta("olá".to_owned()),
        "UTF-8 split across chunks is decoded"
    );
    assert_eq!(
        events.last(),
        Some(&StreamEvent::Done {
            finish_reason: None
        })
    );
}

#[tokio::test]
async fn anthropic_streams_text_and_tool_use() {
    let body = concat!(
        "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"usage\":{\"input_tokens\":7,\"output_tokens\":0}}}\n\n",
        "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
        "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"Hi\"}}\n\n",
        "event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
        "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":1,\"content_block\":{\"type\":\"tool_use\",\"id\":\"toolu_1\",\"name\":\"search\",\"input\":{}}}\n\n",
        "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":1,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"{\\\"q\\\":\"}}\n\n",
        "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":1,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"\\\"rust\\\"}\"}}\n\n",
        "event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":1}\n\n",
        "event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"tool_use\"},\"usage\":{\"output_tokens\":9}}\n\n",
        "event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n",
    );
    let base_url = spawn_server(vec![ScriptedResponse::sse(vec![body.as_bytes().to_vec()])]).await;
    let adapter = AnthropicAdapter::new(base_url, Some("key".to_owned())).expect("adapter");

    let events: Vec<StreamEvent> = adapter
        .stream(ChatRequest::new("claude-test"))
        .await
        .expect("stream")
        .collect()
        .await;

    assert_eq!(events[0], StreamEvent::TextDelta("Hi".to_owned()));
    let call = events
        .iter()
        .find_map(|event| match event {
            StreamEvent::ToolCall(call) => Some(call),
            _ => None,
        })
        .expect("tool call");
    assert_eq!(
        call,
        &ToolCall::new("toolu_1", "search", json!({ "q": "rust" }))
    );
    assert!(events
        .iter()
        .any(|event| matches!(event, StreamEvent::Usage(usage) if usage.prompt_tokens == 7 && usage.completion_tokens == 9)));
    assert_eq!(
        events.last(),
        Some(&StreamEvent::Done {
            finish_reason: Some("tool_use".to_owned())
        })
    );
}

#[tokio::test]
async fn lists_models_from_openai_compatible_endpoint() {
    let base_url = spawn_server(vec![ScriptedResponse::json(
        200,
        "OK",
        json!({"data": [{"id": "model-a", "context_length": 4096, "owned_by": "local"}]}),
    )])
    .await;
    let adapter = openai_adapter(&base_url);

    let models = adapter.models().await.expect("models");

    assert_eq!(models.len(), 1);
    assert_eq!(models[0].id, "model-a");
    assert_eq!(models[0].context_length, Some(4096));
    assert_eq!(models[0].owned_by.as_deref(), Some("local"));
}

#[tokio::test]
async fn nvidia_adapter_uses_local_proxy_paths() {
    let body = concat!(
        "data: {\"choices\":[{\"delta\":{\"content\":\"local\"},\"finish_reason\":null}]}\n\n",
        "data: [DONE]\n\n",
    );
    let base_url = spawn_server(vec![ScriptedResponse::sse(vec![body.as_bytes().to_vec()])]).await;
    let adapter = NvidiaPlaygroundAdapter::with_config(base_url, None, AdapterConfig::default())
        .expect("adapter");

    assert_eq!(adapter.id(), "nvidia-playground");
    let events: Vec<StreamEvent> = adapter
        .stream(ChatRequest::new("playground-model"))
        .await
        .expect("stream")
        .collect()
        .await;
    assert_eq!(events[0], StreamEvent::TextDelta("local".to_owned()));
}

#[tokio::test]
async fn reports_upstream_failure_inside_the_stream() {
    let body = "data: {\"error\":{\"message\":\"stream failed\"}}\n\n";
    let base_url = spawn_server(vec![ScriptedResponse::sse(vec![body.as_bytes().to_vec()])]).await;
    let adapter = openai_adapter(&base_url);

    let events: Vec<StreamEvent> = adapter
        .stream(ChatRequest::new("gpt-test"))
        .await
        .expect("stream")
        .collect()
        .await;

    assert_eq!(events[0], StreamEvent::Error("stream failed".to_owned()));
}

#[tokio::test]
async fn honours_request_timeout() {
    let base_url = spawn_server(vec![ScriptedResponse::hanging()]).await;
    let config = AdapterConfig::default().with_timeout(Duration::from_millis(50));
    let adapter = OpenAiAdapter::with_config(base_url, None, config).expect("adapter");

    let error = match adapter.stream(ChatRequest::new("gpt-test")).await {
        Ok(_) => panic!("expected a timeout"),
        Err(error) => error,
    };

    assert!(
        matches!(error, LlmError::Timeout { .. }),
        "unexpected error: {error}"
    );
}

#[tokio::test]
async fn premature_eof_after_text_reports_stream_failure() {
    let chunk = b"data: {\"choices\":[{\"delta\":{\"content\":\"partial\"}}]}\n\n";
    let base_url = spawn_server(vec![ScriptedResponse::sse(vec![chunk.to_vec()])]).await;
    let events: Vec<_> = openai_adapter(&base_url).stream(ChatRequest::new("test"))
        .await.expect("stream").collect().await;
    assert!(matches!(events.as_slice(), [StreamEvent::TextDelta(_), StreamEvent::Error(_)]));
}
