//! Telemetria local — port de `backend/telemetry.ts`.
//!
//! O proxy enxerga apenas o tráfego do LLM. Para recuperar o máximo de
//! informação possível sem inventar números, o classificador usa três fontes:
//! definições de ferramentas, mensagens e o relato do cliente.
//! Tokens do provedor (`usage`) têm prioridade; sem ele, usa-se a estimativa
//! explícita de [`estimate_tokens`].

use serde_json::Value;
use std::collections::HashMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ItemKind {
    Tool,
    Mcp,
    Skill,
}

impl ItemKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            ItemKind::Tool => "tool",
            ItemKind::Mcp => "mcp",
            ItemKind::Skill => "skill",
        }
    }
    pub fn from_str(s: &str) -> Option<ItemKind> {
        match s {
            "tool" => Some(ItemKind::Tool),
            "mcp" => Some(ItemKind::Mcp),
            "skill" => Some(ItemKind::Skill),
            _ => None,
        }
    }
}

/// `ItemKind | "prompt"` do TS.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum NamedKind {
    Tool,
    Mcp,
    Skill,
    Prompt,
}

impl NamedKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            NamedKind::Tool => "tool",
            NamedKind::Mcp => "mcp",
            NamedKind::Skill => "skill",
            NamedKind::Prompt => "prompt",
        }
    }
}

impl From<ItemKind> for NamedKind {
    fn from(k: ItemKind) -> Self {
        match k {
            ItemKind::Tool => NamedKind::Tool,
            ItemKind::Mcp => NamedKind::Mcp,
            ItemKind::Skill => NamedKind::Skill,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct NamedItem {
    pub kind: NamedKind,
    pub name: String,
    pub tokens: i64,
}

/// Estimativa de tokens: palavras ascii + caracteres densos.
pub fn estimate_tokens_str(text: &str) -> i64 {
    if text.is_empty() {
        return 0;
    }
    let mut ascii: i64 = 0;
    let mut dense: i64 = 0;
    for ch in text.chars() {
        if (ch as u32) < 128 {
            ascii += 1;
        } else {
            dense += 1;
        }
    }
    let words = count_words(text) as i64;
    let punctuation = (ascii - words).max(0);
    let est = (words as f64 * 1.3 + punctuation as f64 * 0.35 + dense as f64 * 0.9).ceil();
    (est as i64).max(1)
}

/// `[A-Za-z0-9_'-]+` global, como no TS.
fn count_words(text: &str) -> usize {
    let mut count = 0usize;
    let mut in_word = false;
    for ch in text.chars() {
        let word_char = ch.is_ascii_alphanumeric() || ch == '_' || ch == '\'' || ch == '-';
        if word_char && !in_word {
            count += 1;
            in_word = true;
        } else if !word_char {
            in_word = false;
        }
    }
    count
}

pub fn estimate_tokens(value: &Value) -> i64 {
    match value {
        Value::String(s) => estimate_tokens_str(s),
        // `JSON.stringify(value ?? "")`: null/undefined viram `""` serializado.
        Value::Null => estimate_tokens_str("\"\""),
        other => {
            let text = serde_json::to_string(other).unwrap_or_default();
            estimate_tokens_str(&text)
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ClassifiedName {
    pub kind: ItemKind,
    pub name: String,
}

/// `mcp__servidor__ferramenta` vira servidor MCP; `skill__x` vira skill.
pub fn classify_name(name: &str) -> ClassifiedName {
    let clean = name.trim();
    if has_prefix_ci(clean, "mcp__") {
        let parts: Vec<&str> = clean.split("__").collect();
        let server = parts.get(1).copied().filter(|s| !s.is_empty()).unwrap_or(clean);
        return ClassifiedName { kind: ItemKind::Mcp, name: server.to_string() };
    }
    if is_skill_name(clean) {
        let parts = split_skill(clean);
        let name_part = parts.get(1).map(|s| s.as_str()).filter(|s| !s.is_empty()).unwrap_or(clean);
        return ClassifiedName { kind: ItemKind::Skill, name: name_part.to_string() };
    }
    ClassifiedName { kind: ItemKind::Tool, name: clean.to_string() }
}

fn has_prefix_ci(s: &str, prefix: &str) -> bool {
    s.len() >= prefix.len() && s[..prefix.len()].eq_ignore_ascii_case(prefix)
}

fn is_skill_name(clean: &str) -> bool {
    // /^skills?(__|[-_:.]|$)/i
    let lower = clean.to_ascii_lowercase();
    let rest = if let Some(r) = lower.strip_prefix("skills") {
        r
    } else if let Some(r) = lower.strip_prefix("skill") {
        r
    } else {
        return false;
    };
    if rest.is_empty() {
        return true;
    }
    rest.starts_with("__") || "-_:.".contains(rest.chars().next().unwrap())
}

fn split_skill(clean: &str) -> Vec<String> {
    // split(/__|[-_:.]/)
    let mut parts = Vec::new();
    let mut cur = String::new();
    let chars: Vec<char> = clean.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '_' && i + 1 < chars.len() && chars[i + 1] == '_' {
            parts.push(std::mem::take(&mut cur));
            i += 2;
        } else if "-_:.".contains(chars[i]) {
            parts.push(std::mem::take(&mut cur));
            i += 1;
        } else {
            cur.push(chars[i]);
            i += 1;
        }
    }
    parts.push(cur);
    parts
}

/// Nomes de skills injetados no prompt de sistema.
pub fn detect_skills(text: &str) -> Vec<String> {
    let patterns: Vec<regex::Regex> = vec![
        regex::Regex::new(r#"(?i)<skill(?:-loaded)?\s+name=["']([^"']+)["'][^>]*>"#).unwrap(),
        regex::Regex::new(r"(?im)^#{1,4}\s*skill\s*:\s*(.+)$").unwrap(),
        regex::Regex::new(r"(?im)^skill\s+tool\s+loaded\s*:\s*(.+)$").unwrap(),
        regex::Regex::new(r"(?im)^\s*skill:\s*(.+)$").unwrap(),
    ];
    let mut names: Vec<String> = Vec::new();
    for pattern in &patterns {
        for mat in pattern.captures_iter(text) {
            let name = mat.get(1).map(|m| m.as_str()).unwrap_or("").trim();
            if !name.is_empty() {
                let first_line = name.split('\n').next().unwrap_or("");
                let truncated: String = first_line.chars().take(80).collect();
                if !names.contains(&truncated) {
                    names.push(truncated);
                }
            }
        }
    }
    names
}

fn message_text(content: &Value) -> String {
    match content {
        Value::String(s) => s.clone(),
        Value::Array(parts) => parts
            .iter()
            .map(|part| match part {
                Value::String(s) => s.clone(),
                Value::Object(_) => part.get("text").and_then(|t| t.as_str()).unwrap_or("").to_string(),
                _ => String::new(),
            })
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

fn tool_name(tool: &Value) -> String {
    let raw = tool
        .get("function")
        .and_then(|f| f.get("name"))
        .or_else(|| tool.get("name"))
        .unwrap_or(&Value::Null);
    raw.as_str().unwrap_or("").to_string()
}

fn tool_result_name(message: &Value) -> String {
    let direct = message.get("name").or_else(|| message.get("tool_name"));
    if let Some(s) = direct.and_then(|v| v.as_str()) {
        if !s.is_empty() {
            return s.to_string();
        }
    }
    message
        .get("tool_call_id")
        .or_else(|| message.get("tool_use_id"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string()
}

#[derive(Debug, Clone, PartialEq)]
pub struct PromptItem {
    pub role: String,
    pub name: String,
    pub tokens: i64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CallItem {
    pub id: String,
    pub kind: ItemKind,
    pub name: String,
    pub tokens: i64,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct RequestAnalysis {
    pub declared: Vec<NamedItem>,
    pub prompts: Vec<PromptItem>,
    pub results: Vec<NamedItem>,
    pub calls: Vec<CallItem>,
    pub estimated_input: i64,
    pub skills: Vec<NamedItem>,
}

/// Lê a requisição normalizada (formato OpenAI) e devolve tudo que dá para
/// atribuir sem depender do provedor.
pub fn analyze_request(input: &Value) -> RequestAnalysis {
    let mut declared: Vec<NamedItem> = Vec::new();
    let mut prompts: Vec<PromptItem> = Vec::new();
    let mut results: Vec<NamedItem> = Vec::new();
    let mut calls: Vec<CallItem> = Vec::new();
    let mut skills: Vec<(String, i64)> = Vec::new();

    if let Some(tools) = input.get("tools").and_then(|t| t.as_array()) {
        for tool in tools {
            let raw = tool_name(tool);
            if raw.is_empty() {
                continue;
            }
            let classified = classify_name(&raw);
            declared.push(NamedItem {
                kind: classified.kind.into(),
                name: classified.name,
                tokens: estimate_tokens(tool),
            });
        }
    }

    let empty: Vec<Value> = Vec::new();
    let messages = input.get("messages").and_then(|m| m.as_array()).unwrap_or(&empty);
    /* O resultado costuma trazer só o id da chamada; o nome real vem da chamada. */
    let mut names_by_id: HashMap<String, String> = HashMap::new();
    for message in messages {
        if let Some(tc) = message.get("tool_calls").and_then(|t| t.as_array()) {
            for call in tc {
                if let (Some(id), Some(name)) = (
                    call.get("id").and_then(|v| v.as_str()),
                    call.get("function").and_then(|f| f.get("name")).and_then(|n| n.as_str()),
                ) {
                    names_by_id.insert(id.to_string(), name.to_string());
                }
            }
        }
    }
    for message in messages {
        let role = message.get("role").and_then(|r| r.as_str()).unwrap_or("");
        if role == "tool" {
            let id = message.get("tool_call_id").or_else(|| message.get("tool_use_id"));
            let raw = id
                .and_then(|v| v.as_str())
                .and_then(|s| names_by_id.get(s))
                .cloned()
                .unwrap_or_else(|| tool_result_name(message));
            let classified = classify_name(&raw);
            let content = message.get("content").cloned().unwrap_or(Value::Null);
            results.push(NamedItem {
                kind: classified.kind.into(),
                name: classified.name,
                tokens: estimate_tokens_str(&message_text(&content)),
            });
            continue;
        }
        if role == "assistant" {
            if let Some(tc) = message.get("tool_calls").and_then(|t| t.as_array()) {
                for call in tc {
                    let raw = call
                        .get("function")
                        .and_then(|f| f.get("name"))
                        .or_else(|| call.get("name"))
                        .and_then(|n| n.as_str())
                        .unwrap_or("");
                    if raw.is_empty() {
                        continue;
                    }
                    let classified = classify_name(raw);
                    let arg_val = call
                        .get("function")
                        .and_then(|f| f.get("arguments"))
                        .or_else(|| call.get("input"))
                        .cloned()
                        .unwrap_or(Value::String(String::new()));
                    calls.push(CallItem {
                        id: call.get("id").and_then(|v| v.as_str()).unwrap_or("").to_string(),
                        kind: classified.kind,
                        name: classified.name,
                        tokens: estimate_tokens(&arg_val),
                    });
                }
                continue;
            }
        }
        if !["system", "developer", "user"].contains(&role) {
            continue;
        }
        let content = message.get("content").cloned().unwrap_or(Value::Null);
        let text = message_text(&content);
        let tokens = estimate_tokens_str(&text);
        let found: Vec<String> = if role == "user" { Vec::new() } else { detect_skills(&text) };
        if !found.is_empty() {
            let share = ((tokens as f64) / found.len() as f64).ceil() as i64;
            for name in &found {
                if let Some(entry) = skills.iter_mut().find(|(n, _)| n == name) {
                    entry.1 += share;
                } else {
                    skills.push((name.clone(), share));
                }
            }
            continue;
        }
        prompts.push(PromptItem {
            role: role.to_string(),
            name: match role {
                "system" => "system".to_string(),
                "developer" => "developer".to_string(),
                _ => "user".to_string(),
            },
            tokens,
        });
    }

    let skill_items: Vec<NamedItem> = skills
        .into_iter()
        .map(|(name, tokens)| NamedItem { kind: NamedKind::Skill, name, tokens })
        .collect();
    let estimated_input = declared.iter().map(|i| i.tokens).sum::<i64>()
        + prompts.iter().map(|i| i.tokens).sum::<i64>()
        + results.iter().map(|i| i.tokens).sum::<i64>()
        + skill_items.iter().map(|i| i.tokens).sum::<i64>();

    RequestAnalysis {
        declared,
        prompts,
        results,
        calls,
        estimated_input,
        skills: skill_items,
    }
}

/// Escala as categorias estimadas para bater com o total informado pelo provedor.
pub fn scale_to_measured(categories: &[NamedItem], measured: i64, estimated: i64) -> Vec<NamedItem> {
    let total: i64 = categories.iter().map(|i| i.tokens).sum();
    if measured == 0 || total == 0 || estimated == 0 {
        return categories.to_vec();
    }
    let factor = measured as f64 / total as f64;
    let mut scaled: Vec<NamedItem> = categories
        .iter()
        .map(|i| NamedItem { tokens: (i.tokens as f64 * factor).round() as i64, ..i.clone() })
        .collect();
    let drift = measured - scaled.iter().map(|i| i.tokens).sum::<i64>();
    if drift != 0 {
        if let Some(first) = scaled.first_mut() {
            first.tokens = (first.tokens + drift).max(0);
        }
    }
    scaled
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct TelemetryEvent {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub at: Option<String>,
    pub model: String,
    pub account: String,
    pub transport: String,
    pub duration_ms: i64,
    pub measured: bool,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub total_tokens: i64,
    pub prompt_tokens: i64,
    pub tool_tokens: i64,
    pub skill_tokens: i64,
    pub mcp_tokens: i64,
    pub declared_tools: i64,
    pub declared_mcps: i64,
    pub declared_skills: i64,
    pub tool_calls: i64,
    pub mcp_calls: i64,
    pub skill_calls: i64,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct TelemetryRun {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub at: Option<String>,
    pub model: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    pub kind: ItemKind,
    pub name: String,
    pub duration_ms: i64,
    pub tokens: i64,
    pub source: String,
    /// Quantas chamadas o item representa. Observações do proxy não repetem a chamada.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub calls: Option<i64>,
}

impl serde::Serialize for ItemKind {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(self.as_str())
    }
}
impl<'de> serde::Deserialize<'de> for ItemKind {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        ItemKind::from_str(&s).ok_or_else(|| serde::de::Error::unknown_variant(&s, &["tool", "mcp", "skill"]))
    }
}
