//! Parsing of the JSON-RPC fixtures.

use novidia_mcp::{
    CallToolResult, ContentBlock, ErrorPayload, Implementation, IncomingMessage, InitializeResult,
    JsonSchema, McpToolSchema, Request, RequestId, RequestIdGenerator, Response, Tool,
};
use serde_json::Value;

fn fixture(name: &str) -> Value {
    serde_json::from_str(fixture_text(name)).expect("the fixture is valid JSON")
}

fn fixture_text(name: &str) -> &'static str {
    match name {
        "request" => include_str!("fixtures/request.json"),
        "notification" => include_str!("fixtures/notification.json"),
        "response-ok" => include_str!("fixtures/response-ok.json"),
        "response-error" => include_str!("fixtures/response-error.json"),
        "initialize-result" => include_str!("fixtures/initialize-result.json"),
        "tools-list" => include_str!("fixtures/tools-list.json"),
        other => panic!("unknown fixture {other}"),
    }
}

#[test]
fn a_request_fixture_is_parsed() {
    let message = fixture("request");
    let incoming = IncomingMessage::parse(message).expect("a request");
    match incoming {
        IncomingMessage::Request(request) => {
            assert_eq!(request.jsonrpc, "2.0");
            assert_eq!(request.id, RequestId::Number(7));
            assert_eq!(request.method, "tools/call");
            assert_eq!(
                request
                    .params
                    .as_ref()
                    .and_then(|params| params.get("name")),
                Some(&Value::String("echo".to_string()))
            );
        }
        other => panic!("expected a request, got {other:?}"),
    }
}

#[test]
fn a_notification_fixture_is_parsed() {
    let incoming = IncomingMessage::parse(fixture("notification")).expect("a notification");
    match incoming {
        IncomingMessage::Notification(notification) => {
            assert_eq!(notification.method, "notifications/tools/list_changed");
            assert!(notification.params.is_none());
        }
        other => panic!("expected a notification, got {other:?}"),
    }
}

#[test]
fn a_successful_response_fixture_is_parsed() {
    let incoming = IncomingMessage::parse(fixture("response-ok")).expect("a response");
    match incoming {
        IncomingMessage::Response(response) => {
            assert!(!response.is_error());
            let result = response.into_result().expect("a result");
            let call: CallToolResult = serde_json::from_value(result).expect("a tool result");
            assert!(!call.is_error);
            assert_eq!(call.text(), "hi");
            assert!(matches!(call.content[0], ContentBlock::Text { .. }));
        }
        other => panic!("expected a response, got {other:?}"),
    }
}

#[test]
fn a_failed_response_fixture_carries_its_code() {
    let incoming = IncomingMessage::parse(fixture("response-error")).expect("a response");
    match incoming {
        IncomingMessage::Response(response) => {
            assert!(response.is_error());
            let error = response.into_result().expect_err("the server refused");
            assert_eq!(error.rpc_code(), Some(-32602));
            assert!(error.to_string().contains("invalid params"));
        }
        other => panic!("expected a response, got {other:?}"),
    }
}

#[test]
fn the_initialize_fixture_describes_the_server() {
    let incoming = IncomingMessage::parse(fixture("initialize-result")).expect("a response");
    let IncomingMessage::Response(response) = incoming else {
        panic!("expected a response");
    };
    let result = response.into_result().expect("a result");
    let initialize: InitializeResult =
        serde_json::from_value(result).expect("an initialize result");
    assert_eq!(initialize.protocol_version, "2025-06-18");
    assert_eq!(
        initialize.server_info,
        Implementation {
            name: "fixture-server".to_string(),
            version: "2.1.0".to_string(),
            title: None,
        }
    );
    assert!(initialize.capabilities.supports_tools());
    assert!(initialize.capabilities.supports_completions());
    assert_eq!(
        initialize.instructions.as_deref(),
        Some("Read the fixtures.")
    );
}

#[test]
fn the_tools_fixture_maps_to_a_json_schema() {
    let incoming = IncomingMessage::parse(fixture("tools-list")).expect("a response");
    let IncomingMessage::Response(response) = incoming else {
        panic!("expected a response");
    };
    let result = response.into_result().expect("a result");
    let tools: Vec<Tool> = serde_json::from_value(result["tools"].clone()).expect("tools");
    assert_eq!(tools.len(), 1);
    let schema = McpToolSchema::from_tool("docs", &tools[0]);
    assert_eq!(schema.name, "echo");
    assert_eq!(schema.public_name, "mcp__docs__echo");
    assert_eq!(schema.input_schema.schema_type.as_deref(), Some("object"));
    assert_eq!(schema.input_schema.required, vec!["value".to_string()]);
    let value = schema
        .input_schema
        .properties
        .get("value")
        .expect("the value property");
    assert_eq!(value.schema_type.as_deref(), Some("string"));
    let output = schema.output_schema.expect("an output schema");
    assert_eq!(output.required, vec!["echoed".to_string()]);
    let rendered = JsonSchema::from_value(&schema.input_schema.to_value());
    assert_eq!(rendered, schema.input_schema);
}

#[test]
fn the_request_id_generator_is_monotonic() {
    let generator = RequestIdGenerator::new();
    assert_eq!(generator.next_id(), RequestId::Number(1));
    assert_eq!(generator.next_id(), RequestId::Number(2));
    assert_eq!(generator.next_id(), RequestId::Number(3));
}

#[test]
fn a_request_is_serialized_with_its_parameters() {
    let request = Request::new(
        RequestId::String("abc".to_string()),
        "ping",
        Some(serde_json::json!({})),
    );
    let value = serde_json::to_value(&request).expect("a request");
    assert_eq!(value["jsonrpc"], "2.0");
    assert_eq!(value["id"], "abc");
    assert_eq!(value["method"], "ping");
}

#[test]
fn a_response_without_a_result_is_an_error() {
    let response = Response::failure(
        Some(RequestId::Number(1)),
        ErrorPayload {
            code: -32601,
            message: "method not found".to_string(),
            data: None,
        },
    );
    assert!(response.is_error());
    let error = response.into_result().expect_err("the error");
    assert_eq!(error.rpc_code(), Some(-32601));
}
