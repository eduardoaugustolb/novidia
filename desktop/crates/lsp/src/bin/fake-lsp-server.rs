use std::io::{BufRead, BufReader, Read, Write};

use serde_json::{Value, json};

fn read_message(reader: &mut BufReader<std::io::Stdin>) -> Option<Value> {
    let mut length = None;
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).ok()? == 0 {
            return None;
        }
        let line = line.trim_end_matches(['\r', '\n']);
        if line.is_empty() {
            break;
        }
        if let Some(value) = line.strip_prefix("Content-Length:") {
            length = value.trim().parse::<usize>().ok();
        }
    }
    let mut body = vec![0_u8; length?];
    reader.read_exact(&mut body).ok()?;
    serde_json::from_slice(&body).ok()
}

fn send(output: &mut impl Write, message: &Value) {
    let body = match serde_json::to_vec(message) {
        Ok(body) => body,
        Err(_) => return,
    };
    let _ = write!(output, "Content-Length: {}\r\n\r\n", body.len());
    let _ = output.write_all(&body);
    let _ = output.flush();
}

fn main() {
    let mut reader = BufReader::new(std::io::stdin());
    let mut output = std::io::stdout();
    while let Some(message) = read_message(&mut reader) {
        let method = message
            .get("method")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let id = message.get("id").cloned();
        let params = message.get("params").cloned().unwrap_or(Value::Null);
        match method {
            "initialize" => {
                send(
                    &mut output,
                    &json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": {"capabilities": {
                            "hoverProvider": true,
                            "definitionProvider": true,
                            "completionProvider": {"triggerCharacters": ["."]},
                            "textDocumentSync": 1
                        }}
                    }),
                );
            }
            "textDocument/didOpen" => {
                let uri = params
                    .pointer("/textDocument/uri")
                    .cloned()
                    .unwrap_or(Value::Null);
                send(
                    &mut output,
                    &json!({
                        "jsonrpc": "2.0",
                        "method": "textDocument/publishDiagnostics",
                        "params": {"uri": uri, "diagnostics": [{
                            "range": {"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 1}},
                            "severity": 2,
                            "source": "fake-lsp",
                            "message": "fake diagnostic"
                        }]}
                    }),
                );
            }
            "textDocument/didChange" => {
                let uri = params
                    .pointer("/textDocument/uri")
                    .cloned()
                    .unwrap_or(Value::Null);
                send(
                    &mut output,
                    &json!({
                        "jsonrpc": "2.0",
                        "method": "textDocument/publishDiagnostics",
                        "params": {"uri": uri, "diagnostics": []}
                    }),
                );
            }
            "textDocument/hover" => send(
                &mut output,
                &json!({
                    "jsonrpc": "2.0", "id": id,
                    "result": {"contents": {"kind": "markdown", "value": "fake hover"}}
                }),
            ),
            "textDocument/definition" => send(
                &mut output,
                &json!({
                    "jsonrpc": "2.0", "id": id,
                    "result": {"uri": "file:///fake.rs", "range": {"start": {"line": 1, "character": 2}, "end": {"line": 1, "character": 8}}}
                }),
            ),
            "textDocument/completion" => send(
                &mut output,
                &json!({
                    "jsonrpc": "2.0", "id": id,
                    "result": {"isIncomplete": false, "items": [{"label": "fake_completion"}]}
                }),
            ),
            "textDocument/diagnostic" => send(
                &mut output,
                &json!({
                    "jsonrpc": "2.0", "id": id, "result": {"kind": "full", "items": []}
                }),
            ),
            "shutdown" => send(
                &mut output,
                &json!({"jsonrpc": "2.0", "id": id, "result": Value::Null}),
            ),
            "exit" => break,
            _ => {
                if let Some(id) = id {
                    send(
                        &mut output,
                        &json!({"jsonrpc": "2.0", "id": id, "result": Value::Null}),
                    );
                }
            }
        }
    }
}
