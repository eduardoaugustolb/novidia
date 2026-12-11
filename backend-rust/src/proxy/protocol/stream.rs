//! Stream no protocolo Claude — port da classe `ClaudeStream`.

use crate::models::ModelId;
use serde_json::{json, Map, Value};

pub type ClaudeSink = Box<dyn FnMut(&str, Value) + Send>;

/// Emite eventos do protocolo Claude conforme os chunks chegam.
pub struct ClaudeStream {
    started: bool,
    index: i64,
    text_open: bool,
    model: ModelId,
    send: ClaudeSink,
}

impl ClaudeStream {
    pub fn new(model: ModelId, send: ClaudeSink) -> Self {
        ClaudeStream { started: false, index: 0, text_open: false, model, send }
    }

    fn start(&mut self, message: &Value) {
        if self.started {
            return;
        }
        self.started = true;
        let mut msg = message.as_object().cloned().unwrap_or_default();
        msg.insert("content".to_string(), Value::Array(Vec::new()));
        msg.insert("stop_reason".to_string(), Value::Null);
        msg.insert("stop_sequence".to_string(), Value::Null);
        let mut usage = msg.get("usage").and_then(|u| u.as_object()).cloned().unwrap_or_default();
        usage.insert("output_tokens".to_string(), Value::from(0));
        msg.insert("usage".to_string(), Value::Object(usage));
        (self.send)("message_start", json!({"message": Value::Object(msg)}));
    }

    pub fn chunk(&mut self, event: &Value) {
        let delta = event
            .get("choices")
            .and_then(|c| c.as_array())
            .and_then(|a| a.first())
            .and_then(|c| c.get("delta"));
        let Some(text) = delta.and_then(|d| d.get("content")).and_then(|c| c.as_str()) else {
            return;
        };
        if text.is_empty() {
            return;
        }
        let start_msg = json!({
            "id": event.get("id").cloned().unwrap_or(Value::Null),
            "type": "message",
            "role": "assistant",
            "model": self.model.as_str(),
            "content": [],
            "stop_reason": Value::Null,
            "stop_sequence": Value::Null,
            "usage": {"input_tokens": 0, "output_tokens": 0}
        });
        self.start(&start_msg);
        if !self.text_open {
            (self.send)(
                "content_block_start",
                json!({"index": self.index, "content_block": {"type": "text", "text": ""}}),
            );
            self.text_open = true;
        }
        (self.send)(
            "content_block_delta",
            json!({"index": self.index, "delta": {"type": "text_delta", "text": text}}),
        );
    }

    pub fn finish(&mut self, message: &Value) {
        if self.text_open {
            (self.send)("content_block_stop", json!({"index": self.index}));
            self.text_open = false;
            self.index += 1;
        }
        let already = self.index > 0;
        self.start(message);
        let empty: Vec<Value> = Vec::new();
        let blocks = message.get("content").and_then(|c| c.as_array()).unwrap_or(&empty);
        for block in blocks.iter().cloned().collect::<Vec<_>>() {
            let btype = block.get("type").and_then(|t| t.as_str()).unwrap_or("");
            if already && btype == "text" {
                continue;
            }
            let is_tool = btype == "tool_use";
            let content_block: Value = if is_tool {
                let mut b = block.as_object().cloned().unwrap_or_default();
                b.insert("input".to_string(), Value::Object(Map::new()));
                Value::Object(b)
            } else {
                let mut b = block.as_object().cloned().unwrap_or_default();
                b.insert("text".to_string(), Value::String(String::new()));
                Value::Object(b)
            };
            (self.send)(
                "content_block_start",
                json!({"index": self.index, "content_block": content_block}),
            );
            let delta: Value = if is_tool {
                json!({
                    "type": "input_json_delta",
                    "partial_json": serde_json::to_string(block.get("input").unwrap_or(&Value::Null)).unwrap_or_default()
                })
            } else {
                json!({
                    "type": "text_delta",
                    "text": block.get("text").cloned().unwrap_or(Value::Null)
                })
            };
            (self.send)("content_block_delta", json!({"index": self.index, "delta": delta}));
            (self.send)("content_block_stop", json!({"index": self.index}));
            self.index += 1;
        }
        (self.send)(
            "message_delta",
            json!({
                "delta": {
                    "stop_reason": message.get("stop_reason").cloned().unwrap_or(Value::Null),
                    "stop_sequence": message.get("stop_sequence").cloned().unwrap_or(Value::Null)
                },
                "usage": message.get("usage").cloned().unwrap_or(Value::Null)
            }),
        );
        (self.send)("message_stop", json!({}));
    }
}
