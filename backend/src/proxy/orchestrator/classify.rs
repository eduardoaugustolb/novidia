//! Classificação de tarefas para o waiter — port de
//! `classifyRequestTask` de `backend/proxy/orchestrator.ts`.

use super::types::WaiterTaskKind;
use crate::proxy::vision::has_images_in_messages;
use regex::Regex;
use serde_json::Value;
use std::collections::HashSet;
use std::sync::OnceLock;

#[derive(Debug, Clone, PartialEq)]
pub struct RequestTaskClassification {
    pub task: WaiterTaskKind,
    pub reason: String,
    pub has_images: bool,
}

struct Patterns {
    error: Regex,
    extreme_marker: Regex,
    code_block: Regex,
    diff_hunk: Regex,
    file_path: Regex,
    coding_verb: Regex,
    coding_keyword: Regex,
    planning_intent: Regex,
    hard_failure: Regex,
    slash_plan: Regex,
}

fn patterns() -> &'static Patterns {
    static P: OnceLock<Patterns> = OnceLock::new();
    P.get_or_init(|| Patterns {
        error: Regex::new(r"(?i)\b(error|exception|traceback|panic|failed|stack trace|segfault|enoent|econnrefused|syntaxerror|typeerror|referenceerror|exit code [1-9]\d*|compilation failed|cargo error|test failed|rust_backtrace)\b").unwrap(),
        extreme_marker: Regex::new(r"(?i)\b(deep debug(ging)?|security audit|auditoria de seguran[çc]a|reverse engineer(ing)?|engenharia reversa|complex concurrency|concorr[êe]ncia complexa|algorithmic design|design algor[íi]tmico|multi-file[\w\s-]*refactor|refator[aã][çc][ãa]o[\w\s-]*m[úu]ltiplos arquivos|deadlock|race condition|memory leak|exploit|vulnerability scan)\b").unwrap(),
        code_block: Regex::new(r"```[\s\S]*?```").unwrap(),
        diff_hunk: Regex::new(r"(?m)^(?:@@\s*-\d+|\+\+\+\s+\S|---\s+\S|diff --git )").unwrap(),
        file_path: Regex::new(r#"(?i)(?:^|[\s`'"(])(?:(?:[\w.-]+\/)+[\w.-]+\.[a-z0-9]{1,8}|[\w-]+\.(?:ts|tsx|js|jsx|rs|py|go|toml|sql|sh|css|html|json|ya?ml|c|cpp|h))\b"#).unwrap(),
        coding_verb: Regex::new(r"(?i)\b(implement|implementar|fix|corrigir|consertar|editar|edit|refactor|refatorar|compilar|compile|debug|patch|escrever c[óo]digo|write code|add method|adicionar m[ée]todo)\b").unwrap(),
        coding_keyword: Regex::new(r"(?i)\b(implement|implementar|fix|corrigir|consertar|criar|create|editar|edit|refactor|refatorar|test|testar|bug|fun[çc][ãa]o|function|endpoint|compilar|compile|cargo|typescript|rust|patch|debug)\b").unwrap(),
        planning_intent: Regex::new(r"(?i)\b(plan|planej\w*|architecture|arquitetura|brainstorm\w*|design|explain|explicar|explique|summarize|resumir|review|revisar|docs|documenta[çc][ãa]o|compare|comparar|what is|o que [ée]|how does|como funciona)\b").unwrap(),
        hard_failure: Regex::new(r"(?i)\b(traceback|panic|rust_backtrace|exit code [1-9]\d*|compilation failed)\b").unwrap(),
        slash_plan: Regex::new(r"(?i)^/plan\b").unwrap(),
    })
}

fn coding_tools() -> HashSet<&'static str> {
    ["edit_file", "write_file", "run_command", "bash", "delete_file", "move_file", "apply_patch", "create_directory", "edit", "write"]
        .into_iter()
        .collect()
}

fn header_ci<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
    headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(name))
        .map(|(_, v)| v.as_str())
}

pub fn extract_message_text(content: &Value) -> String {
    match content {
        Value::String(s) => s.clone(),
        Value::Array(parts) => {
            let mut out: Vec<String> = Vec::new();
            for part in parts {
                match part {
                    Value::String(s) => out.push(s.clone()),
                    Value::Object(_) => {
                        if let Some(t) = part.get("text").and_then(|v| v.as_str()) {
                            out.push(t.to_string());
                        } else if let Some(c) = part.get("content").and_then(|v| v.as_str()) {
                            out.push(c.to_string());
                        }
                    }
                    _ => {}
                }
            }
            out.join("\n")
        }
        _ => String::new(),
    }
}

fn detect_images(messages: &[Value]) -> bool {
    if has_images_in_messages(&Value::Array(messages.to_vec())) {
        return true;
    }
    for item in messages {
        let Some(content) = item.get("content").and_then(|c| c.as_array()) else { continue };
        for part in content {
            let ty = part.get("type").map(|t| match t {
                Value::String(s) => s.to_lowercase(),
                other => other.to_string().to_lowercase(),
            }).unwrap_or_default();
            if ty == "image" || ty == "input_image" || ty == "image_url" {
                return true;
            }
        }
    }
    false
}

fn extract_tool_names(msg: &Value) -> Vec<String> {
    let mut names = Vec::new();
    if let Some(name) = msg.get("name").and_then(|v| v.as_str()) {
        if !name.trim().is_empty() {
            names.push(name.trim().to_lowercase());
        }
    }
    if let Some(calls) = msg.get("tool_calls").and_then(|t| t.as_array()) {
        for call in calls {
            if !call.is_object() {
                continue;
            }
            let fn_name = call.get("function").and_then(|f| f.get("name")).and_then(|n| n.as_str());
            let name = fn_name.or_else(|| call.get("name").and_then(|n| n.as_str())).unwrap_or("");
            if !name.trim().is_empty() {
                names.push(name.trim().to_lowercase());
            }
        }
    }
    if let Some(content) = msg.get("content").and_then(|c| c.as_array()) {
        for part in content {
            if part.get("type").and_then(|t| t.as_str()) == Some("tool_use") {
                if let Some(name) = part.get("name").and_then(|n| n.as_str()) {
                    if !name.trim().is_empty() {
                        names.push(name.trim().to_lowercase());
                    }
                }
            }
        }
    }
    names
}

fn message_has_tool_error(msg: &Value) -> bool {
    if msg.get("is_error") == Some(&Value::Bool(true)) {
        return true;
    }
    if let Some(content) = msg.get("content").and_then(|c| c.as_array()) {
        for part in content {
            if part.get("type").and_then(|t| t.as_str()) == Some("tool_result") {
                if part.get("is_error") == Some(&Value::Bool(true)) {
                    return true;
                }
                if patterns().error.is_match(&extract_message_text(part.get("content").unwrap_or(&Value::Null))) {
                    return true;
                }
            }
        }
    }
    let role = msg.get("role").map(|r| match r {
        Value::String(s) => s.to_lowercase(),
        _ => String::new(),
    }).unwrap_or_default();
    if role == "tool" || role == "assistant" {
        return patterns().error.is_match(&extract_message_text(msg.get("content").unwrap_or(&Value::Null)));
    }
    false
}

fn utf16_len(s: &str) -> usize {
    s.encode_utf16().count()
}

pub fn classify_request_task(
    body: &Value,
    headers: &[(String, String)],
    extreme_context_chars: i64,
    auto_escalate_on_error: bool,
) -> RequestTaskClassification {
    let empty_body = Value::Object(serde_json::Map::new());
    let body_obj = if body.is_object() { body } else { &empty_body };
    let messages: Vec<Value> = body_obj.get("messages").and_then(|m| m.as_array()).cloned().unwrap_or_default();
    let has_images = detect_images(&messages);

    if let Some(header_task) = header_ci(headers, "x-ivvo-task-kind").or_else(|| header_ci(headers, "x-novidia-task-kind")) {
        let normalized = header_task.trim().to_lowercase();
        if let Some(task) = WaiterTaskKind::from_str(&normalized) {
            return RequestTaskClassification {
                task,
                reason: "header:x-ivvo-task-kind".to_string(),
                has_images,
            };
        }
    }

    let messages_json_len = utf16_len(&serde_json::to_string(&messages).unwrap_or_default());
    let system_len = match body_obj.get("system") {
        Some(Value::String(s)) => utf16_len(s),
        Some(other) if !other.is_null() => utf16_len(&serde_json::to_string(other).unwrap_or_default()),
        _ => 0,
    };
    if (messages_json_len + system_len) as i64 >= extreme_context_chars {
        return RequestTaskClassification { task: WaiterTaskKind::Extreme, reason: "context_chars".into(), has_images };
    }

    if messages.len() >= 16 {
        return RequestTaskClassification { task: WaiterTaskKind::Extreme, reason: "conversation_depth".into(), has_images };
    }

    let recent_tail: &[Value] = if messages.len() > 8 { &messages[messages.len() - 8..] } else { &messages };
    if auto_escalate_on_error {
        let mut error_turns = 0;
        let mut tool_or_assistant_turns = 0;
        let mut has_hard_tool_failure = false;
        for item in recent_tail {
            if !item.is_object() {
                continue;
            }
            let role = item.get("role").map(|r| match r {
                Value::String(s) => s.to_lowercase(),
                _ => String::new(),
            }).unwrap_or_default();
            if role == "tool" || role == "assistant" {
                tool_or_assistant_turns += 1;
            }
            if message_has_tool_error(item) {
                error_turns += 1;
                let text = extract_message_text(item.get("content").unwrap_or(&Value::Null));
                if item.get("is_error") == Some(&Value::Bool(true)) || patterns().hard_failure.is_match(&text) {
                    has_hard_tool_failure = true;
                }
            }
        }
        if error_turns >= 2 || (has_hard_tool_failure && tool_or_assistant_turns >= 2) {
            return RequestTaskClassification { task: WaiterTaskKind::Extreme, reason: "error_retry_loop".into(), has_images };
        }
    }

    let user_messages: Vec<&Value> = messages
        .iter()
        .filter(|m| m.is_object() && m.get("role").and_then(|r| r.as_str()) == Some("user"))
        .collect();
    let latest_user_text = user_messages
        .last()
        .map(|m| extract_message_text(m.get("content").unwrap_or(&Value::Null)).trim().to_string())
        .unwrap_or_default();
    let recent_user_text = user_messages
        .iter()
        .rev()
        .take(2)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .map(|m| extract_message_text(m.get("content").unwrap_or(&Value::Null)))
        .collect::<Vec<_>>()
        .join("\n");

    let p = patterns();
    if p.extreme_marker.is_match(&recent_user_text) {
        return RequestTaskClassification { task: WaiterTaskKind::Extreme, reason: "extreme_complexity".into(), has_images };
    }

    let tools = coding_tools();
    let tail10: &[Value] = if messages.len() > 10 { &messages[messages.len() - 10..] } else { &messages };
    for item in tail10 {
        if !item.is_object() {
            continue;
        }
        let names = extract_tool_names(item);
        if names.iter().any(|n| tools.contains(n.as_str())) {
            return RequestTaskClassification { task: WaiterTaskKind::Coding, reason: "recent_coding_tool".into(), has_images };
        }
    }

    if p.slash_plan.is_match(&latest_user_text) {
        return RequestTaskClassification { task: WaiterTaskKind::Planning, reason: "slash_plan".into(), has_images };
    }

    let has_code_or_diff = p.code_block.is_match(&latest_user_text)
        || p.diff_hunk.is_match(&latest_user_text)
        || p.file_path.is_match(&latest_user_text);
    if has_code_or_diff {
        return RequestTaskClassification { task: WaiterTaskKind::Coding, reason: "code_or_file_context".into(), has_images };
    }

    let has_active_coding_verb = p.coding_verb.is_match(&latest_user_text);
    let has_planning_intent = p.planning_intent.is_match(&latest_user_text);
    if has_planning_intent && !has_active_coding_verb {
        return RequestTaskClassification { task: WaiterTaskKind::Planning, reason: "planning_intent".into(), has_images };
    }

    if p.coding_keyword.is_match(&latest_user_text) {
        return RequestTaskClassification { task: WaiterTaskKind::Coding, reason: "coding_intent".into(), has_images };
    }

    RequestTaskClassification { task: WaiterTaskKind::Planning, reason: "default_planning".into(), has_images }
}
