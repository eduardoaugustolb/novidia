//! Agregação de chunks em uma completion — port da classe `Completion`
//! de `backend/proxy/protocol.ts`.

use serde_json::{json, Map, Value};

#[derive(Debug, Clone, Default)]
pub struct Completion {
    id: Option<Value>,
    created: Option<Value>,
    model: Option<Value>,
    usage: Option<Value>,
    choices: Vec<Value>,
}

fn is_nullish(v: &Option<Value>) -> bool {
    matches!(v, None) || matches!(v, Some(Value::Null))
}

impl Completion {
    pub fn apply(&mut self, chunk: &Value) {
        if !chunk.is_object() {
            return;
        }
        if is_nullish(&self.id) {
            if let Some(v) = chunk.get("id") {
                self.id = Some(v.clone());
            }
        }
        if is_nullish(&self.created) {
            if let Some(v) = chunk.get("created") {
                self.created = Some(v.clone());
            }
        }
        if is_nullish(&self.model) {
            if let Some(v) = chunk.get("model") {
                self.model = Some(v.clone());
            }
        }
        if let Some(usage) = chunk.get("usage") {
            self.usage = Some(usage.clone());
        }
        let empty: Vec<Value> = Vec::new();
        let parts = chunk.get("choices").and_then(|c| c.as_array()).unwrap_or(&empty);
        for part in parts {
            let index = part.get("index").and_then(|i| i.as_i64()).unwrap_or(0);
            let idx = index.max(0) as usize;
            if self.choices.len() <= idx {
                self.choices.resize(idx + 1, Value::Null);
            }
            if self.choices[idx].is_null() {
                self.choices[idx] = json!({
                    "index": index,
                    "finish_reason": Value::Null,
                    "message": {"role": "assistant", "content": Value::Null}
                });
            }
            apply_part(&mut self.choices[idx], part);
        }
    }

    pub fn complete(&self) -> bool {
        !self.choices.is_empty()
            && self.choices.iter().all(|c| {
                c.get("finish_reason")
                    .map(|v| !matches!(v, Value::Null))
                    .unwrap_or(false)
                    && c.get("finish_reason")
                        .and_then(|v| v.as_str())
                        .map(|s| !s.is_empty())
                        .unwrap_or(false)
            })
    }

    pub fn truncated_without_answer(&self) -> bool {
        if self.choices.is_empty() {
            return false;
        }
        self.choices.iter().all(|choice| {
            let finish = choice.get("finish_reason").and_then(|f| f.as_str());
            let message = choice.get("message");
            let content_empty = match message.and_then(|m| m.get("content")) {
                Some(Value::String(s)) => s.trim().is_empty(),
                _ => true,
            };
            let no_tools = match message.and_then(|m| m.get("tool_calls")) {
                Some(Value::Array(a)) => a.is_empty(),
                _ => true,
            };
            let no_refusal = match message.and_then(|m| m.get("refusal")) {
                Some(Value::String(s)) => s.is_empty(),
                Some(v) => v.is_null(),
                None => true,
            };
            finish == Some("length") && content_empty && no_tools && no_refusal
        })
    }

    pub fn result(&self) -> Value {
        let mut map = Map::new();
        map.insert("object".to_string(), Value::String("chat.completion".into()));
        if !is_nullish(&self.id) {
            map.insert("id".to_string(), self.id.clone().unwrap());
        }
        if !is_nullish(&self.created) {
            map.insert("created".to_string(), self.created.clone().unwrap());
        }
        if !is_nullish(&self.model) {
            map.insert("model".to_string(), self.model.clone().unwrap());
        }
        map.insert("choices".to_string(), Value::Array(self.choices.clone()));
        if let Some(usage) = &self.usage {
            map.insert("usage".to_string(), usage.clone());
        }
        Value::Object(map)
    }

    pub fn set_model(&mut self, model: &str) {
        self.model = Some(Value::String(model.to_string()));
    }
    pub fn id(&self) -> Option<&Value> {
        self.id.as_ref()
    }
    pub fn model(&self) -> Option<&Value> {
        self.model.as_ref()
    }

    pub fn choices(&self) -> &[Value] {
        &self.choices
    }
    pub fn usage(&self) -> Option<&Value> {
        self.usage.as_ref()
    }
}

fn apply_part(choice: &mut Value, part: &Value) {
    let Some(choice_obj) = choice.as_object_mut() else { return };
    if let Some(fr) = part.get("finish_reason") {
        if crate::proxy::types::is_truthy(fr) {
            choice_obj.insert("finish_reason".to_string(), fr.clone());
        }
    }
    if let Some(sr) = part.get("stop_reason") {
        if !sr.is_null() {
            choice_obj.insert("stop_reason".to_string(), sr.clone());
        }
    }
    let Some(message) = choice_obj.get_mut("message") else { return };
    let Some(delta) = part.get("delta") else { return };
    append_str(message, "content", delta.get("content"));
    append_str(message, "refusal", delta.get("refusal"));
    append_str(message, "reasoning_content", delta.get("reasoning_content"));
    if let Some(calls) = delta.get("tool_calls").and_then(|c| c.as_array()) {
        for call_delta in calls {
            apply_tool_delta(message, call_delta);
        }
    }
}

fn append_str(message: &mut Value, key: &str, delta_val: Option<&Value>) {
    let Some(v) = delta_val.and_then(|x| x.as_str()) else { return };
    if v.is_empty() {
        return;
    }
    let Some(obj) = message.as_object_mut() else { return };
    let current = obj.get(key).and_then(|c| c.as_str()).unwrap_or("").to_string();
    obj.insert(key.to_string(), Value::String(format!("{current}{v}")));
}

fn apply_tool_delta(message: &mut Value, delta: &Value) {
    let Some(obj) = message.as_object_mut() else { return };
    let calls = obj
        .entry("tool_calls".to_string())
        .or_insert_with(|| Value::Array(Vec::new()));
    let Value::Array(arr) = calls else { return };
    let index = delta.get("index").and_then(|i| i.as_i64()).unwrap_or(0).max(0) as usize;
    if arr.len() <= index {
        arr.resize(index + 1, Value::Null);
    }
    if arr[index].is_null() {
        arr[index] = json!({"type": "function", "function": {"name": "", "arguments": ""}});
    }
    let tool = &mut arr[index];
    let Some(tool_obj) = tool.as_object_mut() else { return };
    let id_nullish = matches!(tool_obj.get("id"), None | Some(Value::Null));
    if id_nullish {
        if let Some(id) = delta.get("id") {
            if !id.is_null() {
                tool_obj.insert("id".to_string(), id.clone());
            }
        }
    }
    let fn_delta = delta.get("function").cloned().unwrap_or(Value::Null);
    let name_add = fn_delta.get("name").and_then(|n| n.as_str()).unwrap_or("");
    let args_add = fn_delta.get("arguments").and_then(|a| a.as_str()).unwrap_or("");
    if let Some(fn_obj) = tool_obj.get_mut("function").and_then(|f| f.as_object_mut()) {
        let name_cur = fn_obj.get("name").and_then(|n| n.as_str()).unwrap_or("").to_string();
        fn_obj.insert("name".to_string(), Value::String(format!("{name_cur}{name_add}")));
        let args_cur = fn_obj.get("arguments").and_then(|a| a.as_str()).unwrap_or("").to_string();
        fn_obj.insert("arguments".to_string(), Value::String(format!("{args_cur}{args_add}")));
    }
}
