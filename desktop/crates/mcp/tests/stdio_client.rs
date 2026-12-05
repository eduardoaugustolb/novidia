//! End to end tests of the stdio transport against the fake MCP server.

use std::sync::Arc;

use novidia_mcp::{
    CompletionArgument, CompletionReference, McpClient, Root, SamplingRequest, SamplingResponse,
    ServerConfig, StdioConfig, StdioFraming,
};
use serde_json::json;

fn fake_server(framing: StdioFraming) -> ServerConfig {
    let mut env = std::collections::BTreeMap::new();
    if framing == StdioFraming::ContentLength {
        env.insert("FAKE_MCP_FRAMING".to_string(), "content-length".to_string());
    }
    ServerConfig::Stdio(StdioConfig {
        command: env!("CARGO_BIN_EXE_fake-mcp-server").to_string(),
        env,
        framing,
        ..StdioConfig::default()
    })
}

async fn connect(framing: StdioFraming) -> McpClient {
    let transport = fake_server(framing).build_transport().expect("transport");
    let client = McpClient::new(transport);
    client
        .set_sampling_handler(Arc::new(|_request: SamplingRequest| {
            Box::pin(async move { Ok(SamplingResponse::text("sampled")) })
        }))
        .await;
    client
        .set_roots(vec![Root {
            uri: "file:///workspace".to_string(),
            name: Some("workspace".to_string()),
        }])
        .await
        .expect("the roots are stored");
    client.connect().await.expect("handshake");
    client
}

/// Wait until the server received the answer of one of its own requests.
async fn wait_for_answer(client: &McpClient, tool: &str) -> String {
    for _ in 0..40 {
        let result = client
            .call_tool(tool, json!({}))
            .await
            .expect("the tool call succeeds");
        let text = result.text();
        if !text.is_empty() {
            return text;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    panic!("the server never received the answer of its own request");
}

#[tokio::test]
async fn the_stdio_client_completes_the_handshake() {
    let client = connect(StdioFraming::Lines).await;
    let info = client.server_info().await.expect("server info");
    assert_eq!(info.name, "fake-mcp-server");
    assert_eq!(info.version, "1.0.0");
    let capabilities = client.server_capabilities().await;
    assert!(capabilities.supports_tools());
    assert!(capabilities.supports_resources());
    assert!(capabilities.supports_prompts());
    assert!(capabilities.supports_completions());
    assert_eq!(
        client.protocol_version().await.as_deref(),
        Some("2025-06-18")
    );
    assert!(client.is_connected().await);
    client.close().await.expect("close");
}

#[tokio::test]
async fn the_stdio_client_lists_and_calls_tools() {
    let client = connect(StdioFraming::Lines).await;
    let tools = client.list_tools().await.expect("tools");
    assert_eq!(tools.len(), 1);
    assert_eq!(tools[0].name, "echo");
    assert_eq!(
        tools[0].input_schema["properties"]["value"]["type"],
        json!("string")
    );

    let result = client
        .call_tool("echo", json!({ "value": "hello" }))
        .await
        .expect("call");
    assert!(!result.is_error);
    assert_eq!(result.text(), "hello");
    client.close().await.expect("close");
}

#[tokio::test]
async fn the_stdio_client_reads_resources_and_prompts() {
    let client = connect(StdioFraming::Lines).await;
    let resources = client.list_resources().await.expect("resources");
    assert_eq!(resources.len(), 1);
    assert_eq!(resources[0].uri, "file:///fake/readme.md");

    let read = client
        .read_resource("file:///fake/readme.md")
        .await
        .expect("read");
    assert_eq!(read.contents.len(), 1);
    assert_eq!(read.contents[0].text.as_deref(), Some("fake contents"));

    let prompts = client.list_prompts().await.expect("prompts");
    assert_eq!(prompts.len(), 1);
    assert_eq!(prompts[0].name, "greet");

    let prompt = client
        .get_prompt("greet", Some(json!({ "name": "world" })))
        .await
        .expect("prompt");
    assert_eq!(prompt.messages.len(), 1);
    assert_eq!(prompt.messages[0].content.as_text(), "hello");
    client.close().await.expect("close");
}

#[tokio::test]
async fn the_stdio_client_pings_and_completes() {
    let client = connect(StdioFraming::Lines).await;
    client.ping().await.expect("ping");
    let completion = client
        .complete(
            &CompletionReference::prompt("greet"),
            &CompletionArgument {
                name: "name".to_string(),
                value: "a".to_string(),
            },
        )
        .await
        .expect("complete");
    assert_eq!(completion.completion.values, vec!["alpha", "beta"]);
    client.close().await.expect("close");
}

#[tokio::test]
async fn the_client_answers_the_roots_and_sampling_requests() {
    let client = connect(StdioFraming::Lines).await;
    let roots = wait_for_answer(&client, "roots").await;
    assert!(
        roots.contains("file:///workspace"),
        "the server did not receive the roots: {roots}"
    );

    let sampled = wait_for_answer(&client, "sample").await;
    assert!(
        sampled.contains("sampled"),
        "the server did not receive the sampled message: {sampled}"
    );
    client.close().await.expect("close");
}

#[tokio::test]
async fn the_content_length_framing_works_too() {
    let client = connect(StdioFraming::ContentLength).await;
    let tools = client.list_tools().await.expect("tools");
    assert_eq!(tools.len(), 1);
    let result = client
        .call_tool("echo", json!({ "value": "framed" }))
        .await
        .expect("call");
    assert_eq!(result.text(), "framed");
    client.close().await.expect("close");
}

#[tokio::test]
async fn a_missing_server_fails_with_a_typed_error() {
    let transport = ServerConfig::Stdio(StdioConfig {
        command: "novidia-mcp-does-not-exist".to_string(),
        ..StdioConfig::default()
    })
    .build_transport()
    .expect("transport");
    let client = McpClient::new(transport);
    let error = client.connect().await;
    let error = error.expect_err("the server cannot start");
    assert_eq!(error.code(), "MCP_TRANSPORT_FAILED");
}
