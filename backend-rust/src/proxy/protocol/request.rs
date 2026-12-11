//! Tradução de requisições OpenAI/Claude — port de `openAIRequest` e
//! `claudeRequest` de `backend/proxy/protocol.ts`.

use super::object_value;
use serde_json::{json, Map, Value};

pub fn object(value: &Value, field: &str) -> Result<Map<String, Value>, String> {
    object_value(value, field)
}

fn blocks(value: &Value) -> Result<Vec<Value>, String> {
    match value {
        Value::String(s) => Ok(vec![json!({"type": "text", "text": s})]),
        Value::Array(items) => {
            let mut out = Vec::new();
            for block in items {
                let m = object(block, "content block")?;
                out.push(Value::Object(m));
            }
            Ok(out)
        }
        _ => Err("content deve ser texto ou uma lista de blocos.".to_string()),
    }
}

fn text_block(block: &Value) -> Result<String, String> {
    if block.get("type").and_then(|t| t.as_str()) != Some("text") {
        return Err("Bloco de texto inválido ou não suportado.".to_string());
    }
    match block.get("text") {
        Some(Value::String(s)) => Ok(s.clone()),
        _ => Err("Bloco de texto inválido ou não suportado.".to_string()),
    }
}

fn claude_image_block(block: &Value) -> Result<Value, String> {
    let source_val = block.get("source").cloned().unwrap_or(Value::Null);
    let source = object(&source_val, "image.source")?;
    let source = Value::Object(source);
    let ty = source.get("type").and_then(|t| t.as_str()).unwrap_or("");
    if ty == "base64" {
        let media_type = source.get("media_type").and_then(|v| v.as_str()).unwrap_or("").trim();
        let data = source.get("data").and_then(|v| v.as_str()).unwrap_or("").trim();
        if media_type.is_empty() || data.is_empty() {
            return Err("Bloco de imagem base64 inválido.".to_string());
        }
        return Ok(json!({
            "type": "image_url",
            "image_url": {"url": format!("data:{media_type};base64,{data}")}
        }));
    }
    if ty == "url" {
        let url = source.get("url").and_then(|v| v.as_str()).unwrap_or("").trim();
        if url.is_empty() {
            return Err("URL de imagem inválida.".to_string());
        }
        return Ok(json!({"type": "image_url", "image_url": {"url": url}}));
    }
    Err("Fonte de imagem não suportada.".to_string())
}

pub fn openai_request(input: &Value) -> Result<Value, String> {
    let input_obj = object(input, "input")?;
    let mut result = Map::new();
    for (k, v) in &input_obj {
        if !["reasoning", "include", "prompt_cache_key"].contains(&k.as_str()) {
            result.insert(k.clone(), v.clone());
        }
    }
    let reasoning = input_obj.get("reasoning");
    let Some(reasoning) = reasoning.filter(|v| !v.is_null()) else {
        return Ok(Value::Object(result));
    };
    let options = object(reasoning, "reasoning")?;
    let options = Value::Object(options);
    if let Some(effort) = options.get("effort").filter(|v| !v.is_null()) {
        let effort_str = effort.as_str().unwrap_or("");
        let model = result.get("model").and_then(|m| m.as_str()).unwrap_or("");
        let valid = ["none", "low", "medium", "high"].contains(&effort_str)
            || (model == "z-ai/glm-5.3-flash" && effort_str == "max");
        if !valid {
            return Err("reasoning.effort deve ser none, low, medium ou high.".to_string());
        }
        set_if_nullish(&mut result, "reasoning_effort", effort.clone());
    } else if options.get("enabled") == Some(&Value::Bool(false)) {
        set_if_nullish(&mut result, "reasoning_effort", Value::String("none".into()));
    }
    Ok(Value::Object(result))
}

fn set_if_nullish(map: &mut Map<String, Value>, key: &str, value: Value) {
    // `??=`: só atribui quando ausente ou null.
    match map.get(key) {
        None => {
            map.insert(key.to_string(), value);
        }
        Some(Value::Null) => {
            map.insert(key.to_string(), value);
        }
        Some(_) => {}
    }
}

pub fn claude_request(input: &Value) -> Result<Value, String> {
    let input_obj = object(input, "input")?;
    let get = |k: &str| input_obj.get(k).filter(|v| !v.is_null());
    let mut result = Map::new();
    for key in ["model", "max_tokens", "temperature", "top_p", "stream"] {
        if let Some(v) = get(key) {
            result.insert(key.to_string(), v.clone());
        }
    }
    if let Some(stop) = get("stop_sequences") {
        result.insert("stop".to_string(), stop.clone());
    }
    let mut messages_out: Vec<Value> = Vec::new();

    if let Some(system) = get("system") {
        let text = blocks(system)?.iter().map(text_block).collect::<Result<Vec<_>, _>>()?.join("\n");
        messages_out.push(json!({"role": "system", "content": text}));
    }

    let messages_val = get("messages").ok_or_else(|| "messages deve ser uma lista.".to_string())?;
    let messages = messages_val
        .as_array()
        .ok_or_else(|| "messages deve ser uma lista.".to_string())?;

    for item in messages {
        let item_obj = object(item, "message")?;
        let item_val = Value::Object(item_obj);
        let role = item_val.get("role").and_then(|r| r.as_str()).unwrap_or("");
        if role != "assistant" && role != "user" {
            return Err("role inválido.".to_string());
        }
        let content_val = item_val.get("content").cloned().unwrap_or(Value::Null);
        let parts = blocks(&content_val)?;
        let text: Vec<String> = Vec::new();
        let mut text = text;
        let mut content_parts: Vec<Value> = Vec::new();
        let mut has_image = false;
        let mut calls: Vec<Value> = Vec::new();
        let mut tool_images: Vec<Value> = Vec::new();
        for part in &parts {
            let ptype = part.get("type").and_then(|t| t.as_str()).unwrap_or("");
            if ptype == "tool_use" && role == "assistant" {
                let input_val = part.get("input").cloned().unwrap_or(Value::Null);
                let input_obj = object(&input_val, "tool input")?;
                calls.push(json!({
                    "id": part.get("id").cloned().unwrap_or(Value::Null),
                    "type": "function",
                    "function": {
                        "name": part.get("name").cloned().unwrap_or(Value::Null),
                        "arguments": serde_json::to_string(&Value::Object(input_obj)).unwrap_or_default()
                    }
                }));
            } else if ptype == "tool_result" && role == "user" {
                let tool_use_id = part
                    .get("tool_use_id")
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| "tool_use_id inválido.".to_string())?;
                let tool_blocks: Vec<Value> = match part.get("content") {
                    None => Vec::new(),
                    Some(c) if c.is_null() => blocks(c)?,
                    Some(c) => blocks(c)?,
                };
                let mut tool_text: Vec<String> = Vec::new();
                for sub in &tool_blocks {
                    if sub.get("type").and_then(|t| t.as_str()) == Some("image") {
                        tool_images.push(claude_image_block(sub)?);
                    } else {
                        tool_text.push(text_block(sub)?);
                    }
                }
                let output = tool_text.join("\n");
                let is_error = part.get("is_error").map(crate::proxy::types::is_truthy).unwrap_or(false);
                messages_out.push(json!({
                    "role": "tool",
                    "tool_call_id": tool_use_id,
                    "content": if is_error { format!("Error: {output}") } else { output }
                }));
            } else if ptype == "image" {
                has_image = true;
                content_parts.push(claude_image_block(part)?);
            } else {
                let line = text_block(part)?;
                text.push(line.clone());
                content_parts.push(json!({"type": "text", "text": line}));
            }
        }
        if !text.is_empty() || has_image || !calls.is_empty() {
            let mut msg = Map::new();
            msg.insert("role".to_string(), Value::String(role.to_string()));
            let content: Value = if has_image {
                Value::Array(content_parts)
            } else if !text.is_empty() {
                Value::String(text.join("\n"))
            } else {
                Value::Null
            };
            msg.insert("content".to_string(), content);
            if !calls.is_empty() {
                msg.insert("tool_calls".to_string(), Value::Array(calls));
            }
            messages_out.push(Value::Object(msg));
        }
        if !tool_images.is_empty() {
            let mut content: Vec<Value> = vec![json!({"type": "text", "text": "Imagens retornadas pela ferramenta:"})];
            content.extend(tool_images);
            messages_out.push(json!({"role": "user", "content": content}));
        }
    }

    result.insert("messages".to_string(), Value::Array(messages_out));

    if let Some(tools) = get("tools") {
        let tools_arr = tools.as_array().ok_or_else(|| "tools deve ser uma lista.".to_string())?;
        let mut mapped = Vec::new();
        for item in tools_arr {
            let tool = object(item, "tool")?;
            let tool_val = Value::Object(tool);
            let has_wrong_type = tool_val
                .get("type")
                .filter(|t| !t.is_null())
                .map(|t| t.as_str() != Some("custom"))
                .unwrap_or(false);
            let name = tool_val.get("name").and_then(|n| n.as_str()).unwrap_or("");
            if has_wrong_type || name.is_empty() {
                return Err("Use ferramentas personalizadas com nome e input_schema.".to_string());
            }
            let schema_val = tool_val.get("input_schema").cloned().unwrap_or(Value::Null);
            let parameters = object(&schema_val, "input_schema")?;
            let mut function = Map::new();
            function.insert("name".to_string(), Value::String(name.to_string()));
            if let Some(desc) = tool_val.get("description").filter(|d| !d.is_null()) {
                function.insert("description".to_string(), desc.clone());
            }
            function.insert("parameters".to_string(), Value::Object(parameters));
            let mut entry = Map::new();
            entry.insert("type".to_string(), Value::String("function".to_string()));
            entry.insert("function".to_string(), Value::Object(function));
            mapped.push(Value::Object(entry));
        }
        result.insert("tools".to_string(), Value::Array(mapped));
    }

    if let Some(choice_val) = get("tool_choice") {
        let choice = object(choice_val, "tool_choice")?;
        let choice_val = Value::Object(choice);
        let ctype = choice_val.get("type").and_then(|t| t.as_str()).unwrap_or("");
        if ctype == "tool" {
            if let Some(name) = choice_val.get("name").and_then(|n| n.as_str()) {
                result.insert(
                    "tool_choice".to_string(),
                    json!({"type": "function", "function": {"name": name}}),
                );
            } else {
                return Err("tool_choice inválido.".to_string());
            }
        } else if ["auto", "any", "none"].contains(&ctype) {
            let mapped = if ctype == "any" { "required" } else { ctype };
            result.insert("tool_choice".to_string(), Value::String(mapped.to_string()));
        } else {
            return Err("tool_choice inválido.".to_string());
        }
        let disable = choice_val.get("disable_parallel_tool_use").and_then(|v| v.as_bool()) == Some(true);
        if disable {
            result.insert("parallel_tool_calls".to_string(), Value::Bool(false));
        }
    }

    Ok(Value::Object(result))
}
