//! Resposta no formato Claude — port de `claudeUsage`/`claudeMessage`.

use crate::models::ModelId;
use serde_json::{json, Map, Value};

/// Traduz o `usage` do upstream (formato OpenAI) para o formato da Anthropic.
///
/// O Playground/NVIDIA já faz cache automático de prefixo e informa os tokens
/// reaproveitados em `prompt_tokens_details.cached_tokens`. A Anthropic conta
/// esses tokens à parte (`cache_read_input_tokens`) e não os inclui em
/// `input_tokens`, então é preciso separar os dois.
pub fn claude_usage(usage: Option<&Value>) -> Value {
    let prompt = usage.and_then(|u| u.get("prompt_tokens")).and_then(number_i64).unwrap_or(0);
    let cached = usage
        .and_then(|u| u.get("prompt_tokens_details"))
        .filter(|d| d.is_object())
        .and_then(|d| d.get("cached_tokens"))
        .and_then(number_i64)
        .unwrap_or(0);
    let read = if cached > 0 { cached } else { 0 };
    let prompt_val = usage.and_then(|u| u.get("prompt_tokens")).and_then(number_i64).unwrap_or(0);
    let input_tokens = if prompt >= 0 { (prompt_val - read).max(0) } else { 0 };
    let output_tokens = usage.and_then(|u| u.get("completion_tokens")).and_then(number_i64).unwrap_or(0);
    json!({
        "input_tokens": input_tokens,
        "cache_read_input_tokens": read,
        "cache_creation_input_tokens": 0,
        "output_tokens": output_tokens
    })
}

fn number_i64(v: &Value) -> Option<i64> {
    // `Number(value)` do JS quando ausente vira 0 nos chamadores; aqui só
    // aceitamos números (e strings numéricas, como o JS aceitaria via Number).
    match v {
        Value::Number(n) => n.as_i64().or_else(|| n.as_f64().map(|f| f as i64)),
        Value::String(s) => s.trim().parse::<f64>().ok().map(|f| f as i64),
        _ => None,
    }
}

pub fn claude_message<F: FnOnce() -> String>(result: &Value, model: ModelId, new_uuid: F) -> Result<Value, String> {
    let choice = result.get("choices").and_then(|c| c.as_array()).and_then(|a| a.first());
    let Some(choice) = choice.filter(|c| !c.is_null()) else {
        return Err("Resposta de geração incompleta.".to_string());
    };
    let message = choice.get("message");
    let finish_reason = choice.get("finish_reason").and_then(|f| f.as_str()).unwrap_or("");
    if message.map(|m| m.is_null()).unwrap_or(true) || finish_reason.is_empty() {
        return Err("Resposta de geração incompleta.".to_string());
    }
    let message = message.unwrap();
    let mut content: Vec<Value> = Vec::new();
    if let Some(text) = message.get("content").and_then(|c| c.as_str()) {
        if !text.is_empty() {
            content.push(json!({"type": "text", "text": text}));
        }
    }
    if let Some(calls) = message.get("tool_calls").and_then(|t| t.as_array()) {
        for tool in calls {
            let args = tool
                .get("function")
                .and_then(|f| f.get("arguments"))
                .and_then(|a| a.as_str())
                .unwrap_or("");
            let mut input: Map<String, Value> = Map::new();
            let parsed: Result<Value, _> = serde_json::from_str(if args.is_empty() { "{}" } else { args });
            match parsed {
                Ok(v) => {
                    match v {
                        Value::Object(m) => input = m,
                        _ => {
                            if finish_reason != "length" {
                                return Err(format!("tool input deve ser um objeto."));
                            }
                        }
                    }
                }
                Err(e) => {
                    if finish_reason != "length" {
                        return Err(e.to_string());
                    }
                }
            }
            content.push(json!({
                "type": "tool_use",
                "id": tool.get("id").cloned().unwrap_or(Value::Null),
                "name": tool.get("function").and_then(|f| f.get("name")).cloned().unwrap_or(Value::Null),
                "input": Value::Object(input)
            }));
        }
    }
    let stop_reason_val = choice.get("stop_reason").and_then(|s| s.as_str()).unwrap_or("");
    let sequence: Option<String> = if finish_reason == "stop" && !stop_reason_val.is_empty() {
        Some(stop_reason_val.to_string())
    } else {
        None
    };
    let reason = match finish_reason {
        "stop" => "end_turn",
        "length" => "max_tokens",
        "tool_calls" => "tool_use",
        "content_filter" => "refusal",
        _ => "end_turn",
    };
    let id = match result.get("id").filter(|v| !v.is_null()) {
        Some(v) => v.clone(),
        None => Value::String(format!("msg_{}", new_uuid())),
    };
    Ok(json!({
        "id": id,
        "type": "message",
        "role": "assistant",
        "model": model.as_str(),
        "content": content,
        "stop_reason": if sequence.is_some() { "stop_sequence" } else { reason },
        "stop_sequence": sequence,
        "usage": claude_usage(result.get("usage"))
    }))
}
