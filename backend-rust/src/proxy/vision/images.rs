//! Extração e movimentação de imagens nas mensagens — port das funções
//! puras de `backend/proxy/vision.ts`.

use serde_json::{json, Value};

pub fn extract_image_url(part: &Value) -> Option<String> {
    if !part.is_object() {
        return None;
    }
    let ty = part.get("type").and_then(|t| t.as_str()).unwrap_or("");
    let trimmed_str = |v: &Value| -> Option<String> {
        v.as_str().map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
    };
    let from_image_url = |p: &Value| -> Option<String> {
        let iu = p.get("image_url")?;
        trimmed_str(iu).or_else(|| {
            iu.get("url")
                .and_then(|u| u.as_str())
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
        })
    };
    if ty == "image_url" {
        return from_image_url(part);
    }
    if ty == "input_image" {
        return from_image_url(part).or_else(|| part.get("url").and_then(trimmed_str));
    }
    None
}

pub fn count_images_in_messages(messages: &Value) -> usize {
    let Some(items) = messages.as_array() else {
        return 0;
    };
    let mut count = 0;
    for msg in items {
        let Some(content) = msg.get("content").and_then(|c| c.as_array()) else {
            continue;
        };
        for part in content {
            if extract_image_url(part).is_some() {
                count += 1;
            }
        }
    }
    count
}

pub fn has_images_in_messages(messages: &Value) -> bool {
    count_images_in_messages(messages) > 0
}

pub fn move_tool_images_to_user(messages: &[Value]) -> Vec<Value> {
    let mut normalized: Vec<Value> = Vec::new();
    let mut images: Vec<Value> = Vec::new();
    for (index, message) in messages.iter().enumerate() {
        let is_tool = message.get("role").and_then(|r| r.as_str()) == Some("tool");
        if is_tool {
            if let Some(content) = message.get("content").and_then(|c| c.as_array()) {
                let original_len = content.len();
                let mut remaining: Vec<Value> = Vec::new();
                for part in content {
                    match extract_image_url(part) {
                        Some(url) => images.push(json!({"type": "image_url", "image_url": {"url": url}})),
                        None => remaining.push(part.clone()),
                    }
                }
                let new_content: Value = if remaining.len() == original_len {
                    Value::Array(content.clone())
                } else if remaining
                    .iter()
                    .all(|p| p.get("type").and_then(|t| t.as_str()) == Some("text") && p.get("text").and_then(|t| t.as_str()).is_some())
                {
                    let joined = remaining
                        .iter()
                        .map(|p| p.get("text").and_then(|t| t.as_str()).unwrap_or(""))
                        .collect::<Vec<_>>()
                        .join("\n");
                    Value::String(if joined.is_empty() {
                        "Imagem anexada após os resultados das ferramentas.".to_string()
                    } else {
                        joined
                    })
                } else {
                    Value::Array(remaining)
                };
                let mut msg = message.as_object().cloned().unwrap_or_default();
                msg.insert("content".to_string(), new_content);
                normalized.push(Value::Object(msg));
            } else {
                normalized.push(message.clone());
            }
        } else {
            normalized.push(message.clone());
        }
        let next_is_tool = messages.get(index + 1).and_then(|m| m.get("role")).and_then(|r| r.as_str()) == Some("tool");
        if !images.is_empty() && !next_is_tool {
            let mut content: Vec<Value> = vec![json!({"type": "text", "text": "Imagens retornadas pelas ferramentas:"})];
            content.extend(images.drain(..));
            normalized.push(json!({"role": "user", "content": content}));
        }
    }
    normalized
}

#[derive(Debug, Clone, PartialEq)]
pub struct ParsedDataUrl {
    pub mime_type: String,
    pub base64: String,
    pub approx_bytes: i64,
}

pub fn parse_data_url(url: &str) -> Option<ParsedDataUrl> {
    // /^data:([^;,]+);base64,(.+)$/s
    let rest = url.strip_prefix("data:")?;
    let comma = rest.find(';')?;
    let mime = &rest[..comma];
    if mime.is_empty() || mime.contains(',') {
        return None;
    }
    let after = &rest[comma..];
    let payload = after.strip_prefix(";base64,")?;
    if payload.is_empty() {
        return None;
    }
    let base64 = payload.trim().to_string();
    Some(ParsedDataUrl {
        mime_type: mime.trim().to_lowercase(),
        approx_bytes: (base64.encode_utf16().count() as i64 * 3) / 4,
        base64,
    })
}
