//! A tiny MCP server used by the integration tests.
//!
//! The server speaks JSON-RPC over stdio and answers the operations the
//! tests exercise: `initialize`, `tools/list`, `tools/call`,
//! `resources/list`, `resources/read`, `prompts/list`, `prompts/get`, `ping`
//! and `completion/complete`. It also asks the client for its roots and for a
//! sampled message, so the client side callbacks can be tested end to end.
//!
//! The environment variable `FAKE_MCP_FRAMING` selects the framing:
//! `lines` (the default) writes one JSON message per line, `content-length`
//! writes LSP style frames.

use std::io::{BufRead, BufReader, Read, Write};

use serde_json::{Value, json};

fn content_length_framing() -> bool {
    std::env::var("FAKE_MCP_FRAMING")
        .map(|value| value.trim().eq_ignore_ascii_case("content-length"))
        .unwrap_or(false)
}

fn read_message(reader: &mut BufReader<std::io::Stdin>, framed: bool) -> Option<String> {
    if !framed {
        let mut line = String::new();
        let read = reader.read_line(&mut line).ok()?;
        if read == 0 {
            return None;
        }
        return Some(line);
    }
    let mut length: Option<usize> = None;
    loop {
        let mut line = Vec::new();
        let read = reader.read_until(b'\n', &mut line).ok()?;
        if read == 0 {
            return None;
        }
        let text = String::from_utf8_lossy(&line).trim().to_string();
        if text.is_empty() {
            break;
        }
        if let Some((name, value)) = text.split_once(':')
            && name.trim().eq_ignore_ascii_case("content-length")
        {
            length = value.trim().parse::<usize>().ok();
        }
    }
    let length = length?;
    let mut payload = vec![0_u8; length];
    reader.read_exact(&mut payload).ok()?;
    String::from_utf8(payload).ok()
}

fn write_message(writer: &mut impl Write, message: &Value, framed: bool) -> std::io::Result<()> {
    let payload = serde_json::to_string(message).unwrap_or_default();
    if framed {
        write!(writer, "Content-Length: {}\r\n\r\n{payload}", payload.len())?;
    } else {
        writeln!(writer, "{payload}")?;
    }
    writer.flush()
}

fn main() {
    // The tests use this to simulate a server that crashes on its first
    // start: the marker file is created on the way out, so the next start
    // serves normally.
    if let Ok(marker) = std::env::var("FAKE_MCP_CRASH_ONCE_FILE")
        && !std::path::Path::new(&marker).exists()
    {
        let _ = std::fs::write(&marker, b"crashed");
        std::process::exit(1);
    }
    let framed = content_length_framing();
    let mut reader = BufReader::new(std::io::stdin());
    let mut writer = std::io::stdout();
    let mut roots_answer: Option<Value> = None;
    let mut sampling_answer: Option<Value> = None;
    let mut next_server_id: i64 = 1000;

    while let Some(line) = read_message(&mut reader, framed) {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(message) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };
        let method = message.get("method").and_then(Value::as_str);
        let id = message.get("id").cloned();
        match (method, id) {
            (None, Some(_)) => {
                // A response to one of the requests this server sent.
                if message.get("result").is_some() {
                    if roots_answer.is_none() {
                        roots_answer = message.get("result").cloned();
                    } else if sampling_answer.is_none() {
                        sampling_answer = message.get("result").cloned();
                    }
                }
            }
            (Some(method), id) => {
                let result = match method {
                    "initialize" => Some(json!({
                        "protocolVersion": "2025-06-18",
                        "capabilities": {
                            "tools": { "listChanged": true },
                            "resources": { "subscribe": false, "listChanged": false },
                            "prompts": { "listChanged": false },
                            "sampling": {},
                            "completions": {}
                        },
                        "serverInfo": { "name": "fake-mcp-server", "version": "1.0.0" },
                        "instructions": "A fake server used by the tests."
                    })),
                    "ping" => Some(json!({})),
                    "tools/list" => Some(json!({
                        "tools": [{
                            "name": "echo",
                            "description": "Echoes the given value.",
                            "inputSchema": {
                                "type": "object",
                                "properties": { "value": { "type": "string" } },
                                "required": ["value"]
                            }
                        }]
                    })),
                    "tools/call" => {
                        let name = message
                            .get("params")
                            .and_then(|params| params.get("name"))
                            .and_then(Value::as_str)
                            .unwrap_or_default();
                        let arguments = message
                            .get("params")
                            .and_then(|params| params.get("arguments"))
                            .cloned()
                            .unwrap_or_else(|| json!({}));
                        Some(match name {
                            "echo" => json!({
                                "content": [{ "type": "text", "text": arguments.get("value").and_then(Value::as_str).unwrap_or_default() }],
                                "isError": false
                            }),
                            "roots" => json!({
                                "content": [{ "type": "text", "text": roots_answer.as_ref().map(Value::to_string).unwrap_or_default() }],
                                "isError": false
                            }),
                            "sample" => json!({
                                "content": [{ "type": "text", "text": sampling_answer.as_ref().map(Value::to_string).unwrap_or_default() }],
                                "isError": false
                            }),
                            _ => json!({
                                "content": [{ "type": "text", "text": "unknown tool" }],
                                "isError": true
                            }),
                        })
                    }
                    "resources/list" => Some(json!({
                        "resources": [{
                            "uri": "file:///fake/readme.md",
                            "name": "readme",
                            "description": "A fake resource.",
                            "mimeType": "text/plain"
                        }]
                    })),
                    "resources/read" => Some(json!({
                        "contents": [{
                            "uri": "file:///fake/readme.md",
                            "mimeType": "text/plain",
                            "text": "fake contents"
                        }]
                    })),
                    "prompts/list" => Some(json!({
                        "prompts": [{
                            "name": "greet",
                            "description": "Greets somebody.",
                            "arguments": [{ "name": "name", "required": true }]
                        }]
                    })),
                    "prompts/get" => Some(json!({
                        "description": "Greets somebody.",
                        "messages": [{
                            "role": "user",
                            "content": { "type": "text", "text": "hello" }
                        }]
                    })),
                    "completion/complete" => Some(json!({
                        "completion": { "values": ["alpha", "beta"], "hasMore": false }
                    })),
                    _ => None,
                };
                if let Some(result) = result {
                    let response = json!({ "jsonrpc": "2.0", "id": id, "result": result });
                    if write_message(&mut writer, &response, framed).is_err() {
                        break;
                    }
                    if method == "initialize" {
                        // Ask the client for its roots and for a sampled message.
                        let roots = json!({
                            "jsonrpc": "2.0",
                            "id": next_server_id,
                            "method": "roots/list"
                        });
                        next_server_id += 1;
                        let _ = write_message(&mut writer, &roots, framed);
                        let sampling = json!({
                            "jsonrpc": "2.0",
                            "id": next_server_id,
                            "method": "sampling/createMessage",
                            "params": {
                                "messages": [{
                                    "role": "user",
                                    "content": { "type": "text", "text": "say hello" }
                                }],
                                "maxTokens": 64
                            }
                        });
                        next_server_id += 1;
                        let _ = write_message(&mut writer, &sampling, framed);
                    }
                }
            }
            _ => {}
        }
    }
}
