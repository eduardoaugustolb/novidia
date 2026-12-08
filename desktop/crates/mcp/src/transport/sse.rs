//! Server-sent events parsing, shared by the HTTP transports.

use serde_json::Value;

use crate::error::{McpError, McpResult};

/// One server-sent event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SseEvent {
    /// The `event:` field, when the server sent one.
    pub event: Option<String>,
    /// The concatenated `data:` lines.
    pub data: String,
    /// The `id:` field, when the server sent one.
    pub id: Option<String>,
}

/// Parse a whole SSE stream into its events.
///
/// Events are separated by a blank line; `data:` lines are concatenated with
/// a newline, as the SSE specification requires.
pub fn parse_sse_events(text: &str) -> Vec<SseEvent> {
    let mut events = Vec::new();
    let mut event_name: Option<String> = None;
    let mut id: Option<String> = None;
    let mut data: Vec<String> = Vec::new();

    let flush = |event_name: &mut Option<String>,
                 id: &mut Option<String>,
                 data: &mut Vec<String>,
                 events: &mut Vec<SseEvent>| {
        if data.is_empty() && event_name.is_none() && id.is_none() {
            return;
        }
        events.push(SseEvent {
            event: event_name.take(),
            data: data.join("\n"),
            id: id.take(),
        });
        data.clear();
    };

    for line in text.split('\n') {
        let line = line.strip_suffix('\r').unwrap_or(line);
        if line.is_empty() {
            flush(&mut event_name, &mut id, &mut data, &mut events);
            continue;
        }
        if let Some(comment) = line.strip_prefix(':') {
            let _ = comment;
            continue;
        }
        let (field, raw_value) = match line.split_once(':') {
            Some((field, value)) => (field, value.strip_prefix(' ').unwrap_or(value)),
            None => (line, ""),
        };
        match field {
            "event" => event_name = Some(raw_value.to_string()),
            "id" => id = Some(raw_value.to_string()),
            "data" => data.push(raw_value.to_string()),
            _ => {}
        }
    }
    flush(&mut event_name, &mut id, &mut data, &mut events);
    events
}

/// Parse the JSON-RPC message carried by an SSE stream.
///
/// The first event whose payload parses as JSON wins; servers label protocol
/// messages `event: message`, but plain data events are accepted too.
pub fn message_from_sse(text: &str) -> McpResult<Value> {
    let events = parse_sse_events(text);
    for event in events {
        let trimmed = event.data.trim();
        if trimmed.is_empty() {
            continue;
        }
        match serde_json::from_str::<Value>(trimmed) {
            Ok(value) => return Ok(value),
            Err(error) => {
                if event.event.as_deref() == Some("message") {
                    return Err(McpError::Protocol(format!(
                        "SSE message event carries invalid JSON: {error}"
                    )));
                }
            }
        }
    }
    Err(McpError::Protocol(
        "SSE response carries no JSON-RPC message".to_string(),
    ))
}

#[cfg(test)]
mod tests {
    use super::{message_from_sse, parse_sse_events};

    #[test]
    fn the_events_of_a_stream_are_read() {
        let events = parse_sse_events(
            "event: endpoint\ndata: /messages?sessionId=1\n\nevent: message\ndata: {\"jsonrpc\":\"2.0\"}\n\n",
        );
        assert_eq!(events.len(), 2);
        assert_eq!(events[0].event.as_deref(), Some("endpoint"));
        assert_eq!(events[0].data, "/messages?sessionId=1");
        assert_eq!(events[1].event.as_deref(), Some("message"));
    }

    #[test]
    fn the_message_of_a_stream_is_parsed() {
        let value = message_from_sse(
            "event: message\ndata: {\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{}}\n\n",
        )
        .expect("a message");
        assert_eq!(value["id"], 1);
    }

    #[test]
    fn a_stream_without_a_message_is_refused() {
        let error = message_from_sse("event: ping\ndata: hello\n\n").expect_err("no message");
        assert_eq!(error.code(), "MCP_INVALID_RESULT");
    }
}
