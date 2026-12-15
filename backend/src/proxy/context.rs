//! Otimização de contexto — port de `backend/proxy/context.ts`.
//!
//! 1. Abaixo do `softBudgetTokens`: não altera nada (preserva KV/prefix cache).
//! 2. Acima do soft: observation masking nos `tool` antigos + imagens antigas fora.
//! 3. Ainda acima do `hardBudgetTokens`: poda de recentes + janela deslizante.

use crate::telemetry::{estimate_tokens, estimate_tokens_str};
use serde_json::{Map, Value, json};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OptimizationStage {
    None,
    ObservationMasking,
    ToolPruning,
    SlidingWindow,
}

impl OptimizationStage {
    pub fn as_str(&self) -> &'static str {
        match self {
            OptimizationStage::None => "none",
            OptimizationStage::ObservationMasking => "observation_masking",
            OptimizationStage::ToolPruning => "tool_pruning",
            OptimizationStage::SlidingWindow => "sliding_window",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ContextPolicy {
    pub soft_budget_tokens: i64,
    pub hard_budget_tokens: i64,
    pub keep_recent_tool_results: usize,
    pub keep_recent_messages: usize,
    pub min_mask_chars: usize,
    pub recent_tool_max_chars: usize,
    pub max_recent_images: usize,
}

pub const DEFAULT_CONTEXT_POLICY: ContextPolicy = ContextPolicy {
    soft_budget_tokens: 32_000,
    hard_budget_tokens: 84_000,
    keep_recent_tool_results: 6,
    keep_recent_messages: 8,
    min_mask_chars: 320,
    recent_tool_max_chars: 8_000,
    max_recent_images: 2,
};

impl Default for ContextPolicy {
    fn default() -> Self {
        DEFAULT_CONTEXT_POLICY
    }
}

/// Patch parcial (`Partial<ContextPolicy>` no TS).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct PolicyPatch {
    pub soft_budget_tokens: Option<i64>,
    pub hard_budget_tokens: Option<i64>,
    pub keep_recent_tool_results: Option<usize>,
    pub keep_recent_messages: Option<usize>,
    pub min_mask_chars: Option<usize>,
    pub recent_tool_max_chars: Option<usize>,
    pub max_recent_images: Option<usize>,
}

impl PolicyPatch {
    pub fn apply(&self, base: ContextPolicy) -> ContextPolicy {
        ContextPolicy {
            soft_budget_tokens: self.soft_budget_tokens.unwrap_or(base.soft_budget_tokens),
            hard_budget_tokens: self.hard_budget_tokens.unwrap_or(base.hard_budget_tokens),
            keep_recent_tool_results: self
                .keep_recent_tool_results
                .unwrap_or(base.keep_recent_tool_results),
            keep_recent_messages: self
                .keep_recent_messages
                .unwrap_or(base.keep_recent_messages),
            min_mask_chars: self.min_mask_chars.unwrap_or(base.min_mask_chars),
            recent_tool_max_chars: self
                .recent_tool_max_chars
                .unwrap_or(base.recent_tool_max_chars),
            max_recent_images: self.max_recent_images.unwrap_or(base.max_recent_images),
        }
    }
}

/// Deriva o orçamento adaptado à janela do modelo alvo.
pub fn policy_for_model(
    model_context_length: Option<i64>,
    requested_output: Option<i64>,
) -> ContextPolicy {
    let Some(len) = model_context_length.filter(|v| *v > 0) else {
        return DEFAULT_CONTEXT_POLICY;
    };
    let reserve = match requested_output {
        Some(r) if r > 0 => r,
        _ => (4_096i64).min((len as f64 * 0.1).ceil() as i64),
    };
    let hard = (len - reserve).max(1);
    // Soft escala com a janela (mesma reserva do harness desktop: 15%, piso
    // de 16k). Antes era clampado ao default de 32k, então o proxy mascarava
    // observações em 32k mesmo com modelos de 200k+.
    let soft_reserve = ((len as f64 * 0.15).ceil() as i64).max(16_000);
    let soft = if len <= 20_000 {
        hard
    } else {
        (len - soft_reserve).clamp(1, hard)
    };
    ContextPolicy {
        soft_budget_tokens: soft,
        hard_budget_tokens: hard,
        ..DEFAULT_CONTEXT_POLICY
    }
}

#[derive(Debug, Clone, Default)]
pub struct OptimizeOptions {
    pub tools: Option<Value>,
    /// Substituição completa da policy derivada (atalho de teste).
    pub policy: Option<ContextPolicy>,
    pub policy_override: Option<PolicyPatch>,
    pub model_context_length: Option<i64>,
    pub requested_output: Option<i64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ContextOptimizationReport {
    pub messages: Vec<Value>,
    pub compacted: bool,
    pub stage: OptimizationStage,
    pub tokens_before: i64,
    pub tokens_after: i64,
    pub masked_observations: i64,
    pub pruned_observations: i64,
    pub dropped_messages: i64,
    pub omitted_images: i64,
}

pub fn estimate_messages_tokens(messages: &[Value], tools: Option<&Value>) -> i64 {
    let mut total = 0i64;
    for msg in messages {
        total += 4 + estimate_message_tokens(msg);
    }
    if let Some(t) = tools {
        if t.as_array().map(|a| !a.is_empty()).unwrap_or(false) {
            total += estimate_tokens(t);
        }
    }
    total
}

fn estimate_message_tokens(message: &Value) -> i64 {
    if !message.is_object() {
        return 0;
    }
    let mut total = 0i64;
    match message.get("content") {
        Some(Value::String(s)) => total += estimate_tokens_str(s),
        Some(Value::Array(parts)) => {
            for part in parts {
                if !part.is_object() {
                    continue;
                }
                if let Some(text) = part.get("text").and_then(|t| t.as_str()) {
                    total += estimate_tokens_str(text);
                } else if matches!(
                    part.get("type").and_then(|t| t.as_str()),
                    Some("image_url") | Some("image")
                ) {
                    total += 1_000; // Imagens custam ~1k tokens equivalentes.
                } else {
                    total += estimate_tokens(part);
                }
            }
        }
        _ => {}
    }
    if let Some(tc) = message.get("tool_calls") {
        if tc.is_array() {
            total += estimate_tokens(tc);
        }
    }
    total
}

/// `String.length` do JS conta unidades UTF-16.
fn utf16_len(s: &str) -> usize {
    s.encode_utf16().count()
}

fn utf16_slice(s: &str, start_units: usize, len_units: usize) -> String {
    let units: Vec<u16> = s.encode_utf16().skip(start_units).take(len_units).collect();
    String::from_utf16_lossy(&units)
}

fn content_char_length(content: &Value) -> usize {
    match content {
        Value::String(s) => utf16_len(s),
        Value::Array(parts) => parts
            .iter()
            .filter_map(|p| p.get("text").and_then(|t| t.as_str()))
            .map(utf16_len)
            .sum(),
        _ => 0,
    }
}

fn content_to_text(content: &Value) -> String {
    match content {
        Value::String(s) => s.clone(),
        Value::Array(parts) => parts
            .iter()
            .filter_map(|p| p.get("text").and_then(|t| t.as_str()))
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

fn has_image_part(part: &Value) -> bool {
    if !part.is_object() {
        return false;
    }
    matches!(
        part.get("type").and_then(|t| t.as_str()),
        Some("image_url") | Some("image")
    ) || part.get("image_url").map(|v| !v.is_null()).unwrap_or(false)
}

fn tool_result_as_user_message(message: &Value) -> Value {
    let content = message.get("content").cloned().unwrap_or(Value::Null);
    if let Value::Array(parts) = &content {
        let mut out: Vec<Value> =
            vec![json!({"type": "text", "text": "[Resultado de ferramenta]"})];
        for part in parts {
            if !part.is_object() {
                continue;
            }
            if let Some(text) = part.get("text").and_then(|t| t.as_str()) {
                out.push(json!({"type": "text", "text": text}));
            } else if has_image_part(part) {
                out.push(part.clone());
            }
        }
        if out.len() > 1 {
            json!({"role": "user", "content": out})
        } else {
            json!({"role": "user", "content": "[Resultado de ferramenta vazio]"})
        }
    } else {
        let text = content.as_str().unwrap_or("");
        if text.is_empty() {
            json!({"role": "user", "content": "[Resultado de ferramenta vazio]"})
        } else {
            json!({"role": "user", "content": format!("[Resultado de ferramenta]\n{text}")})
        }
    }
}

fn canonical_call_id(value: &Value) -> Option<String> {
    match value {
        Value::String(s) if !s.is_empty() => Some(s.clone()),
        Value::Number(n) => Some(number_to_js_string(n)),
        _ => None,
    }
}

/// `String(number)` do JS para os casos usuais (inteiros e decimais simples).
fn number_to_js_string(n: &serde_json::Number) -> String {
    if let Some(i) = n.as_i64() {
        return i.to_string();
    }
    if let Some(u) = n.as_u64() {
        return u.to_string();
    }
    let f = n.as_f64().unwrap_or(0.0);
    if f == f.trunc() && f.abs() < 1e21 {
        format!("{}", f as i64)
    } else {
        // Aproximação: JS usa notação exponencial fora de [1e-6, 1e21).
        let s = format!("{f}");
        s
    }
}

/**
 * O serviço de inferência da NVIDIA recusa (`400`) uma mensagem `tool` sem
 * `tool_call_id` de texto ou sem um `assistant` com `tool_calls` antes dela.
 * Ids numéricos são convertidos para texto e a mensagem órfã vira texto de
 * usuário, preservando a observação sem quebrar o turno.
 */
pub fn sanitize_tool_messages(messages: &[Value]) -> Vec<Value> {
    let mut saw_tool_calls = false;
    let mut sanitized: Vec<Value> = Vec::new();
    for message in messages {
        let role = message.get("role").and_then(|r| r.as_str()).unwrap_or("");
        if role == "assistant" {
            if let Some(calls) = message.get("tool_calls").and_then(|t| t.as_array()) {
                if !calls.is_empty() {
                    saw_tool_calls = true;
                    let tool_calls: Vec<Value> = calls
                        .iter()
                        .enumerate()
                        .map(|(index, call)| {
                            if !call.is_object() {
                                return call.clone();
                            }
                            let id = call
                                .get("id")
                                .and_then(canonical_call_id)
                                .unwrap_or_else(|| format!("call_{}_{}", sanitized.len(), index));
                            let mut obj = call.as_object().unwrap().clone();
                            // `{...call, id}`: id mantém a posição se já existir.
                            obj.insert("id".to_string(), Value::String(id));
                            Value::Object(obj)
                        })
                        .collect();
                    let mut msg = message.as_object().cloned().unwrap_or_default();
                    msg.insert("tool_calls".to_string(), Value::Array(tool_calls));
                    sanitized.push(Value::Object(msg));
                    continue;
                }
            }
        }
        if role == "tool" {
            let id = message
                .get("tool_call_id")
                .and_then(canonical_call_id)
                .unwrap_or_default();
            if saw_tool_calls && !id.is_empty() {
                let mut msg = message.as_object().cloned().unwrap_or_default();
                msg.insert("tool_call_id".to_string(), Value::String(id));
                sanitized.push(Value::Object(msg));
                continue;
            }
            sanitized.push(tool_result_as_user_message(message));
            continue;
        }
        sanitized.push(message.clone());
    }
    sanitized
}

fn role_of(m: &Value) -> &str {
    m.get("role").and_then(|r| r.as_str()).unwrap_or("")
}

fn set_content(msg: &mut Value, content: Value) {
    if let Some(obj) = msg.as_object_mut() {
        obj.insert("content".to_string(), content);
    }
}

pub fn optimize_context_messages(
    messages: &[Value],
    options: &OptimizeOptions,
) -> ContextOptimizationReport {
    let base = policy_for_model(options.model_context_length, options.requested_output);
    let policy = if let Some(full) = options.policy {
        full
    } else if let Some(patch) = &options.policy_override {
        patch.apply(base)
    } else {
        base
    };
    let tools_ref = options.tools.as_ref();
    let tools_tokens = match tools_ref {
        Some(t) if t.as_array().map(|a| !a.is_empty()).unwrap_or(false) => estimate_tokens(t),
        _ => 0,
    };
    let tokens_before = estimate_messages_tokens(messages, None) + tools_tokens;

    if tokens_before <= policy.soft_budget_tokens {
        return ContextOptimizationReport {
            messages: messages.to_vec(),
            compacted: false,
            stage: OptimizationStage::None,
            tokens_before,
            tokens_after: tokens_before,
            masked_observations: 0,
            pruned_observations: 0,
            dropped_messages: 0,
            omitted_images: 0,
        };
    }

    let mut working: Vec<Value> = messages.to_vec();
    let mut stage = OptimizationStage::ObservationMasking;
    let mut masked_observations = 0i64;
    let mut pruned_observations = 0i64;
    let mut dropped_messages = 0i64;
    let mut omitted_images = 0i64;

    // Estágio 1a: limita imagens antigas mantendo apenas as mais recentes.
    let mut image_indices: Vec<(usize, usize)> = Vec::new();
    for (i, msg) in working.iter().enumerate() {
        if let Some(content) = msg.get("content").and_then(|c| c.as_array()) {
            for (j, part) in content.iter().enumerate() {
                if has_image_part(part) {
                    image_indices.push((i, j));
                }
            }
        }
    }
    if image_indices.len() > policy.max_recent_images {
        let omit_count = image_indices.len() - policy.max_recent_images;
        let mut to_omit: Vec<(usize, Vec<usize>)> = Vec::new();
        for &(msg_idx, part_idx) in &image_indices[..omit_count] {
            if let Some(entry) = to_omit.iter_mut().find(|(m, _)| *m == msg_idx) {
                entry.1.push(part_idx);
            } else {
                to_omit.push((msg_idx, vec![part_idx]));
            }
        }
        for (msg_idx, part_set) in &to_omit {
            let content = working[*msg_idx]
                .get("content")
                .and_then(|c| c.as_array())
                .cloned()
                .unwrap_or_default();
            let new_content: Vec<Value> = content
                .iter()
                .enumerate()
                .map(|(idx, part)| {
                    if part_set.contains(&idx) {
                        json!({"type": "text", "text": "[Imagem de turno anterior omitida para acelerar o contexto]"})
                    } else {
                        part.clone()
                    }
                })
                .collect();
            set_content(&mut working[*msg_idx], Value::Array(new_content));
            omitted_images += part_set.len() as i64;
        }
    }

    // Estágio 1b: Observation Masking em `role === "tool"` antigos.
    let tool_message_indices: Vec<usize> = working
        .iter()
        .enumerate()
        .filter(|(_, m)| role_of(m) == "tool")
        .map(|(i, _)| i)
        .collect();
    let protected_tools = policy
        .keep_recent_tool_results
        .min(tool_message_indices.len());
    let mask_until = tool_message_indices.len() - protected_tools;
    let mut tokens_after = estimate_messages_tokens(&working, None) + tools_tokens;
    let err_re = regex::Regex::new(r"(?i)\berro\b|\bfailed\b|exit code: [1-9]").unwrap();
    for k in 0..mask_until {
        if tokens_after <= policy.soft_budget_tokens {
            break;
        }
        let idx = tool_message_indices[k];
        let content_val = working[idx].get("content").cloned().unwrap_or(Value::Null);
        let chars = content_char_length(&content_val);
        let text = content_to_text(&content_val);
        let tail_start = utf16_len(&text).saturating_sub(300);
        let tail = utf16_slice(&text, tail_start, 300);
        if chars > policy.min_mask_chars
            && !text.starts_with("<skill_content ")
            && !err_re.is_match(&tail)
        {
            let spill = spill_reference(&text);
            if let Some(sp) = &spill {
                if *sp == text {
                    continue;
                }
            }
            let before = estimate_message_tokens(&working[idx]);
            let replacement = spill.unwrap_or_else(|| {
                format!("[Observação anterior omitida para acelerar o contexto (~{chars} chars). Releia se necessário.]")
            });
            set_content(&mut working[idx], Value::String(replacement));
            tokens_after -= before - estimate_message_tokens(&working[idx]);
            masked_observations += 1;
        }
    }

    if tokens_after <= policy.hard_budget_tokens {
        let compacted = masked_observations > 0 || omitted_images > 0;
        return ContextOptimizationReport {
            messages: working,
            compacted,
            stage: if compacted {
                stage
            } else {
                OptimizationStage::None
            },
            tokens_before,
            tokens_after,
            masked_observations,
            pruned_observations,
            dropped_messages,
            omitted_images,
        };
    }

    // Estágio 2: Poda head+tail dos resultados recentes ainda gigantes.
    stage = OptimizationStage::ToolPruning;
    for k in mask_until..tool_message_indices.len() {
        let idx = tool_message_indices[k];
        let content_val = working[idx].get("content").cloned().unwrap_or(Value::Null);
        let text = content_to_text(&content_val);
        let text_len = utf16_len(&text);
        if text_len > policy.recent_tool_max_chars {
            let head_chars = policy.recent_tool_max_chars * 55 / 100;
            let tail_chars = policy.recent_tool_max_chars * 25 / 100;
            let head = utf16_slice(&text, 0, head_chars);
            let tail = utf16_slice(&text, text_len - tail_chars, tail_chars);
            let pruned = format!(
                "{head}\n\n[... {} chars podados pelo orçamento de contexto ...]\n\n{tail}",
                text_len - head_chars - tail_chars
            );
            set_content(&mut working[idx], Value::String(pruned));
            pruned_observations += 1;
        }
    }

    tokens_after = estimate_messages_tokens(&working, None) + tools_tokens;
    if tokens_after <= policy.hard_budget_tokens {
        return ContextOptimizationReport {
            messages: working,
            compacted: true,
            stage,
            tokens_before,
            tokens_after,
            masked_observations,
            pruned_observations,
            dropped_messages,
            omitted_images,
        };
    }

    // Estágio 3: Janela deslizante segura por pares assistant(tool_calls) -> tool.
    stage = OptimizationStage::SlidingWindow;
    let mut prefix_end = 0usize;
    while prefix_end < working.len()
        && matches!(role_of(&working[prefix_end]), "system" | "developer")
    {
        prefix_end += 1;
    }
    if prefix_end < working.len() && role_of(&working[prefix_end]) == "user" {
        prefix_end += 1;
    }

    let keep_recent = policy.keep_recent_messages.min(working.len());
    let mut tail_start = (working.len() - keep_recent).max(prefix_end);
    while tail_start > prefix_end && role_of(&working[tail_start]) == "tool" {
        tail_start -= 1;
    }

    let min_tail = 2usize.min(working.len() - prefix_end);
    let max_tail_start = (working.len() - min_tail).max(prefix_end);
    let keep_middle = |m: &Value| matches!(role_of(m), "system" | "developer" | "user");
    while tail_start < max_tail_start {
        let mut candidate: Vec<Value> = Vec::new();
        candidate.extend_from_slice(&working[..prefix_end]);
        candidate.extend(
            working[prefix_end..tail_start]
                .iter()
                .filter(|m| keep_middle(m))
                .cloned(),
        );
        candidate.push(json!({
            "role": "system",
            "content": format!("[... {} mensagens intermediárias omitidas pelo orçamento de contexto ...]", tail_start - prefix_end)
        }));
        candidate.extend_from_slice(&working[tail_start..]);
        if estimate_messages_tokens(&candidate, None) + tools_tokens <= policy.hard_budget_tokens {
            break;
        }
        let mut next = tail_start + 1;
        while next < working.len() && role_of(&working[next]) == "tool" {
            next += 1;
        }
        if next > max_tail_start {
            break;
        }
        tail_start = next;
    }

    if tail_start > prefix_end {
        let middle = &working[prefix_end..tail_start];
        let kept: Vec<Value> = middle.iter().filter(|m| keep_middle(m)).cloned().collect();
        dropped_messages = (middle.len() - kept.len()) as i64;
        if dropped_messages > 0 {
            let mut new_working: Vec<Value> = Vec::new();
            new_working.extend_from_slice(&working[..prefix_end]);
            new_working.extend(kept);
            new_working.push(json!({
                "role": "system",
                "content": format!("[... {dropped_messages} mensagens intermediárias omitidas pelo orçamento de contexto ...]")
            }));
            new_working.extend_from_slice(&working[tail_start..]);
            working = new_working;
        }
    }

    tokens_after = estimate_messages_tokens(&working, None) + tools_tokens;
    ContextOptimizationReport {
        compacted: masked_observations + pruned_observations + dropped_messages + omitted_images
            > 0,
        messages: working,
        stage,
        tokens_before,
        tokens_after,
        masked_observations,
        pruned_observations,
        dropped_messages,
        omitted_images,
    }
}

fn spill_reference(text: &str) -> Option<String> {
    // /^\.\.\. \[output spilled: [^\n]+$/m
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("... [output spilled: ") {
            if !rest.is_empty() {
                return Some(line.to_string());
            }
        }
    }
    None
}

#[allow(dead_code)]
fn _unused(_: Map<String, Value>) {}
