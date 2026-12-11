//! Store de conversas ao vivo — port de `backend/proxy/live-chats.ts`.

use serde::Serialize;
use serde_json::{Map, Value};
use std::collections::HashMap;
use std::sync::Mutex;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum LiveChatTransport {
    Playground,
    #[serde(rename = "nvidia-api")]
    NvidiaApi,
}

impl LiveChatTransport {
    pub fn as_str(&self) -> &'static str {
        match self {
            LiveChatTransport::Playground => "playground",
            LiveChatTransport::NvidiaApi => "nvidia-api",
        }
    }
    pub fn from_str(s: &str) -> Option<LiveChatTransport> {
        match s {
            "playground" => Some(LiveChatTransport::Playground),
            "nvidia-api" => Some(LiveChatTransport::NvidiaApi),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum LiveChatStatus {
    Running,
    Completed,
    Failed,
    Cancelled,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct LiveChatToolCall {
    pub index: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    pub name: String,
    pub arguments: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct LiveChatMessage {
    pub role: String,
    pub content: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_calls: Option<Vec<LiveChatToolCall>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_call_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub truncated: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub original_length: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct LiveChatAssistantState {
    pub content: String,
    pub reasoning: String,
    pub refusal: String,
    pub tool_calls: Vec<LiveChatToolCall>,
    pub truncated: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct LiveChatSnapshot {
    pub id: String,
    pub account: String,
    pub transport: LiveChatTransport,
    pub model: String,
    pub status: LiveChatStatus,
    pub started_at: String,
    pub finished_at: Option<String>,
    pub duration_ms: i64,
    pub finish_reason: Option<String>,
    pub error: Option<String>,
    pub usage: Option<Value>,
    pub messages: Vec<LiveChatMessage>,
    pub assistant: LiveChatAssistantState,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ToolCallDelta {
    pub index: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name_delta: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub arguments_delta: Option<String>,
}

/// Evento de stream com a ordem de chaves do objeto montado no TS
/// (atribuições em reasoning -> content -> refusal -> tool_calls ->
/// finish_reason -> usage, com `truncated` inserido na primeira vez).
#[derive(Debug, Clone, PartialEq)]
pub struct DeltaEvent {
    pub account: String,
    pub transport: LiveChatTransport,
    /// (chave, valor) na ordem de inserção do TS.
    pub fields: Vec<(String, Value)>,
}

impl DeltaEvent {
    fn set(&mut self, key: &str, value: Value) {
        if let Some(slot) = self.fields.iter_mut().find(|(k, _)| k == key) {
            slot.1 = value;
        } else {
            self.fields.push((key.to_string(), value));
        }
    }
    pub fn to_json(&self) -> Value {
        let mut map = Map::new();
        map.insert("type".to_string(), Value::String("delta".to_string()));
        map.insert("account".to_string(), Value::String(self.account.clone()));
        map.insert("transport".to_string(), Value::String(self.transport.as_str().to_string()));
        for (k, v) in &self.fields {
            map.insert(k.clone(), v.clone());
        }
        Value::Object(map)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum LiveChatStreamEvent {
    Delta(DeltaEvent),
    Reset { account: String, transport: LiveChatTransport },
    Done { snapshot: LiveChatSnapshot },
}

impl LiveChatStreamEvent {
    pub fn to_json(&self) -> Value {
        match self {
            LiveChatStreamEvent::Delta(d) => d.to_json(),
            LiveChatStreamEvent::Reset { account, transport } => serde_json::json!({
                "type": "reset", "account": account, "transport": transport.as_str()
            }),
            LiveChatStreamEvent::Done { snapshot } => serde_json::json!({
                "type": "done", "snapshot": serde_json::to_value(snapshot).unwrap_or(Value::Null)
            }),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct AccountActivity {
    pub current_model: Option<String>,
    pub active_models: Vec<String>,
    pub active_chat_id: Option<String>,
    pub active_chat_has_output: bool,
    pub latest_chat_id: Option<String>,
    pub latest_model: Option<String>,
}

pub const MAX_COMPLETED_CHATS: usize = 30;
pub const CHAT_TTL_MS: i64 = 15 * 60_000;
pub const MAX_MESSAGE_CHARS: usize = 24_000;
pub const MAX_TOTAL_INPUT_CHARS: usize = 256_000;
pub const MAX_ASSISTANT_CHARS: usize = 256_000;

fn utf16_len(s: &str) -> usize {
    s.encode_utf16().count()
}

fn utf16_take(s: &str, n: usize) -> String {
    let units: Vec<u16> = s.encode_utf16().take(n).collect();
    String::from_utf16_lossy(&units)
}

fn iso_from_ms(ms: i64) -> String {
    chrono::DateTime::from_timestamp_millis(ms)
        .map(|dt| dt.format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string())
        .unwrap_or_else(|| "1970-01-01T00:00:00.000Z".to_string())
}

fn extract_text(content: &Value) -> String {
    match content {
        Value::String(s) => s.clone(),
        Value::Array(parts) => parts
            .iter()
            .filter_map(|part| match part {
                Value::String(s) => Some(s.clone()),
                Value::Object(_) => part
                    .get("text")
                    .and_then(|t| t.as_str())
                    .or_else(|| part.get("content").and_then(|c| c.as_str()))
                    .map(|s| s.to_string()),
                _ => None,
            })
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join("\n"),
        Value::Null => String::new(),
        other => serde_json::to_string(other).unwrap_or_default(),
    }
}

pub fn sanitize_messages(raw: &Value) -> Vec<LiveChatMessage> {
    let Some(items) = raw.as_array() else {
        return Vec::new();
    };
    let mut remaining = MAX_TOTAL_INPUT_CHARS;
    let mut result = Vec::new();
    for item in items {
        if !item.is_object() {
            continue;
        }
        let role = item.get("role").and_then(|r| r.as_str()).unwrap_or("user").to_string();
        let content_val = item.get("content").cloned().unwrap_or(Value::Null);
        let full_text = extract_text(&content_val);
        let original_length = utf16_len(&full_text);
        let cap = MAX_MESSAGE_CHARS.min(remaining);
        let mut text = full_text.clone();
        let mut truncated = false;
        if utf16_len(&full_text) > cap {
            text = utf16_take(&full_text, cap);
            truncated = true;
        }
        remaining = remaining.saturating_sub(utf16_len(&text));

        let tool_calls: Option<Vec<LiveChatToolCall>> = item.get("tool_calls").and_then(|t| t.as_array()).map(|calls| {
            calls
                .iter()
                .enumerate()
                .map(|(idx, call)| {
                    let raw_args = call
                        .get("function")
                        .and_then(|f| f.get("arguments"))
                        .and_then(|a| a.as_str())
                        .or_else(|| call.get("arguments").and_then(|a| a.as_str()))
                        .unwrap_or("");
                    let name = call
                        .get("function")
                        .and_then(|f| f.get("name"))
                        .or_else(|| call.get("name"))
                        .map(|v| match v {
                            Value::String(s) => s.clone(),
                            other => serde_json::to_string(other).unwrap_or_default(),
                        })
                        .unwrap_or_default();
                    let arguments = if utf16_len(raw_args) > 8_000 {
                        format!("{}…", utf16_take(raw_args, 8_000))
                    } else {
                        raw_args.to_string()
                    };
                    LiveChatToolCall {
                        index: call.get("index").and_then(|i| i.as_i64()).unwrap_or(idx as i64),
                        id: call.get("id").and_then(|v| v.as_str()).map(|s| s.to_string()),
                        name,
                        arguments,
                    }
                })
                .collect()
        });

        result.push(LiveChatMessage {
            role,
            content: text,
            tool_calls: tool_calls.clone().filter(|t| !t.is_empty()),
            tool_call_id: item.get("tool_call_id").and_then(|v| v.as_str()).map(|s| s.to_string()),
            truncated: if truncated { Some(true) } else { None },
            original_length: if truncated { Some(original_length) } else { None },
        });
    }
    result
}

fn empty_assistant() -> LiveChatAssistantState {
    LiveChatAssistantState {
        content: String::new(),
        reasoning: String::new(),
        refusal: String::new(),
        tool_calls: Vec::new(),
        truncated: false,
    }
}

struct ChatRecord {
    id: String,
    account: String,
    transport: LiveChatTransport,
    model: String,
    status: LiveChatStatus,
    started_at_ms: i64,
    started_at: String,
    finished_at_ms: Option<i64>,
    finished_at: Option<String>,
    finish_reason: Option<String>,
    error: Option<String>,
    usage: Option<Value>,
    messages: Vec<LiveChatMessage>,
    assistant: LiveChatAssistantState,
    subscribers: Vec<(u64, Box<dyn FnMut(LiveChatStreamEvent) + Send>)>,
}

struct Inner {
    sequence: i64,
    order: Vec<String>,
    chats: HashMap<String, ChatRecord>,
    active_by_account: HashMap<String, Vec<String>>,
    latest_by_account: HashMap<String, (String, String, i64)>,
    next_subscriber: u64,
}

pub type LiveChatListener = Box<dyn FnMut(LiveChatStreamEvent) + Send>;

pub struct LiveChatStore {
    inner: Mutex<Inner>,
    now: Box<dyn Fn() -> i64 + Send + Sync>,
    max_completed: usize,
    uuid8: Box<dyn Fn() -> String + Send + Sync>,
}

pub struct StartInput {
    pub account: String,
    pub transport: LiveChatTransport,
    pub model: String,
    pub messages: Value,
}

#[derive(Debug, Clone, Default)]
pub struct FinishDetails {
    pub error: Option<String>,
    pub finish_reason: Option<Option<String>>,
    pub usage: Option<Value>,
}

fn default_uuid8() -> String {
    use rand::Rng;
    let n: u32 = rand::rng().random();
    format!("{n:08x}")
}

impl LiveChatStore {
    pub fn new() -> Self {
        Self::with_options(Box::new(|| chrono::Utc::now().timestamp_millis()), MAX_COMPLETED_CHATS, Box::new(default_uuid8))
    }

    pub fn with_options(
        now: Box<dyn Fn() -> i64 + Send + Sync>,
        max_completed: usize,
        uuid8: Box<dyn Fn() -> String + Send + Sync>,
    ) -> Self {
        LiveChatStore {
            inner: Mutex::new(Inner {
                sequence: 0,
                order: Vec::new(),
                chats: HashMap::new(),
                active_by_account: HashMap::new(),
                latest_by_account: HashMap::new(),
                next_subscriber: 0,
            }),
            now,
            max_completed,
            uuid8,
        }
    }

    fn now(&self) -> i64 {
        (self.now)()
    }

    fn to_snapshot(&self, chat: &ChatRecord) -> LiveChatSnapshot {
        LiveChatSnapshot {
            id: chat.id.clone(),
            account: chat.account.clone(),
            transport: chat.transport,
            model: chat.model.clone(),
            status: chat.status,
            started_at: chat.started_at.clone(),
            finished_at: chat.finished_at.clone(),
            duration_ms: (chat.finished_at_ms.unwrap_or_else(|| self.now()) - chat.started_at_ms).max(0),
            finish_reason: chat.finish_reason.clone(),
            error: chat.error.clone(),
            usage: chat.usage.clone(),
            messages: chat.messages.clone(),
            assistant: LiveChatAssistantState {
                tool_calls: chat.assistant.tool_calls.clone(),
                ..chat.assistant.clone()
            },
        }
    }

    fn add_active(inner: &mut Inner, account: &str, chat_id: &str) {
        let set = inner.active_by_account.entry(account.to_string()).or_default();
        if !set.iter().any(|id| id == chat_id) {
            set.push(chat_id.to_string());
        }
    }

    fn remove_active(inner: &mut Inner, account: &str, chat_id: &str) {
        if let Some(set) = inner.active_by_account.get_mut(account) {
            set.retain(|id| id != chat_id);
            let empty = set.is_empty();
            if empty {
                inner.active_by_account.remove(account);
            }
        }
    }

    fn prune(&self) {
        let now = self.now();
        let mut inner = self.inner.lock().unwrap();
        let mut completed: Vec<(String, i64, bool)> = Vec::new(); // (id, finish_sort_key, has_subscribers)
        let mut to_delete: Vec<String> = Vec::new();
        for id in inner.order.clone() {
            let Some(chat) = inner.chats.get(&id) else { continue };
            if chat.status == LiveChatStatus::Running {
                continue;
            }
            if chat.subscribers.is_empty() {
                if let Some(finished) = chat.finished_at_ms {
                    if now - finished > CHAT_TTL_MS {
                        to_delete.push(id.clone());
                        continue;
                    }
                }
            }
            let key = chat.finished_at_ms.unwrap_or(chat.started_at_ms);
            completed.push((id, key, !chat.subscribers.is_empty()));
        }
        for id in &to_delete {
            inner.chats.remove(id);
        }
        if completed.len() > self.max_completed {
            completed.sort_by_key(|(_, key, _)| *key);
            let excess = completed.len() - self.max_completed;
            for (id, _, has_subscribers) in completed.iter().take(excess) {
                if !has_subscribers {
                    inner.chats.remove(id);
                }
            }
        }
    }

    fn emit(&self, chat_id: &str, event: LiveChatStreamEvent) {
        let mut inner = self.inner.lock().unwrap();
        let Some(chat) = inner.chats.get_mut(chat_id) else { return };
        if chat.subscribers.is_empty() {
            return;
        }
        for (_, listener) in chat.subscribers.iter_mut() {
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                listener(event.clone());
            }));
        }
    }

    pub fn start(&self, input: StartInput) -> String {
        self.prune();
        let now = self.now();
        let id = {
            let mut inner = self.inner.lock().unwrap();
            inner.sequence += 1;
            format!("chat_{}_{}", inner.sequence, (self.uuid8)())
        };
        let chat = ChatRecord {
            id: id.clone(),
            account: input.account.clone(),
            transport: input.transport,
            model: input.model.clone(),
            status: LiveChatStatus::Running,
            started_at_ms: now,
            started_at: iso_from_ms(now),
            finished_at_ms: None,
            finished_at: None,
            finish_reason: None,
            error: None,
            usage: None,
            messages: sanitize_messages(&input.messages),
            assistant: empty_assistant(),
            subscribers: Vec::new(),
        };
        {
            let mut inner = self.inner.lock().unwrap();
            inner.chats.insert(id.clone(), chat);
            inner.order.push(id.clone());
            Self::add_active(&mut inner, &input.account, &id);
            inner
                .latest_by_account
                .insert(input.account.clone(), (id.clone(), input.model.clone(), now));
        }
        id
    }

    pub fn switch_account(&self, chat_id: &str, next_account: &str, next_transport: LiveChatTransport) {
        let old_account = {
            let inner = self.inner.lock().unwrap();
            let Some(chat) = inner.chats.get(chat_id) else { return };
            if chat.status != LiveChatStatus::Running {
                return;
            }
            chat.account.clone()
        };
        let emit_reset = {
            let mut inner = self.inner.lock().unwrap();
            if old_account != next_account {
                Self::remove_active(&mut inner, &old_account, chat_id);
            }
            let Some(chat) = inner.chats.get_mut(chat_id) else { return };
            chat.account = next_account.to_string();
            chat.transport = next_transport;
            chat.assistant = empty_assistant();
            chat.finish_reason = None;
            chat.usage = None;
            let model = chat.model.clone();
            let now = self.now();
            inner
                .latest_by_account
                .insert(next_account.to_string(), (chat_id.to_string(), model, now));
            Self::add_active(&mut inner, next_account, chat_id);
            (next_account.to_string(), next_transport)
        };
        self.emit(chat_id, LiveChatStreamEvent::Reset { account: emit_reset.0, transport: emit_reset.1 });
    }

    pub fn reset_assistant(&self, chat_id: &str) {
        let emit_reset = {
            let mut inner = self.inner.lock().unwrap();
            let Some(chat) = inner.chats.get_mut(chat_id) else { return };
            if chat.status != LiveChatStatus::Running {
                return;
            }
            chat.assistant = empty_assistant();
            chat.finish_reason = None;
            chat.usage = None;
            Some((chat.account.clone(), chat.transport))
        };
        if let Some((account, transport)) = emit_reset {
            self.emit(chat_id, LiveChatStreamEvent::Reset { account, transport });
        }
    }

    pub fn push_event(&self, chat_id: &str, chunk: &Value) {
        let event = {
            let mut inner = self.inner.lock().unwrap();
            let Some(chat) = inner.chats.get_mut(chat_id) else { return };
            if chat.status != LiveChatStatus::Running || !chunk.is_object() {
                return;
            }
            let choice = chunk.get("choices").and_then(|c| c.as_array()).and_then(|a| a.first()).cloned().unwrap_or(Value::Null);
            let delta = choice.get("delta").cloned().unwrap_or(Value::Null);
            let mut stream_event = DeltaEvent {
                account: chat.account.clone(),
                transport: chat.transport,
                fields: Vec::new(),
            };
            let mut changed = false;

            let apply = |current: &str, delta_text: &str, used: usize| -> (String, String, bool) {
                let remaining = (MAX_ASSISTANT_CHARS as i64 - used as i64).max(0) as usize;
                if delta_text.is_empty() || remaining == 0 {
                    return (current.to_string(), String::new(), !delta_text.is_empty());
                }
                if utf16_len(delta_text) > remaining {
                    let piece = utf16_take(delta_text, remaining);
                    (format!("{current}{piece}"), piece, true)
                } else {
                    (format!("{current}{delta_text}"), delta_text.to_string(), false)
                }
            };

            if let Some(reasoning) = delta.get("reasoning_content").and_then(|v| v.as_str()).filter(|s| !s.is_empty()) {
                let used = utf16_len(&chat.assistant.content) + utf16_len(&chat.assistant.reasoning) + utf16_len(&chat.assistant.refusal);
                let (next, appended, hit_cap) = apply(&chat.assistant.reasoning.clone(), reasoning, used);
                chat.assistant.reasoning = next;
                if !appended.is_empty() {
                    stream_event.set("reasoning_delta", Value::String(appended));
                    changed = true;
                }
                if hit_cap {
                    chat.assistant.truncated = true;
                    stream_event.set("truncated", Value::Bool(true));
                    changed = true;
                }
            }
            if let Some(content) = delta.get("content").and_then(|v| v.as_str()).filter(|s| !s.is_empty()) {
                let used = utf16_len(&chat.assistant.content) + utf16_len(&chat.assistant.reasoning) + utf16_len(&chat.assistant.refusal);
                let (next, appended, hit_cap) = apply(&chat.assistant.content.clone(), content, used);
                chat.assistant.content = next;
                if !appended.is_empty() {
                    stream_event.set("content_delta", Value::String(appended));
                    changed = true;
                }
                if hit_cap {
                    chat.assistant.truncated = true;
                    stream_event.set("truncated", Value::Bool(true));
                    changed = true;
                }
            }
            if let Some(refusal) = delta.get("refusal").and_then(|v| v.as_str()).filter(|s| !s.is_empty()) {
                let used = utf16_len(&chat.assistant.content) + utf16_len(&chat.assistant.reasoning) + utf16_len(&chat.assistant.refusal);
                let (next, appended, hit_cap) = apply(&chat.assistant.refusal.clone(), refusal, used);
                chat.assistant.refusal = next;
                if !appended.is_empty() {
                    stream_event.set("refusal_delta", Value::String(appended));
                    changed = true;
                }
                if hit_cap {
                    chat.assistant.truncated = true;
                    stream_event.set("truncated", Value::Bool(true));
                    changed = true;
                }
            }
            if let Some(calls) = delta.get("tool_calls").and_then(|t| t.as_array()).filter(|a| !a.is_empty()) {
                let mut deltas: Vec<ToolCallDelta> = Vec::new();
                for item in calls {
                    let idx = item.get("index").and_then(|i| i.as_i64()).unwrap_or(0);
                    let pos = chat.assistant.tool_calls.iter().position(|tc| tc.index == idx);
                    if pos.is_none() {
                        chat.assistant.tool_calls.push(LiveChatToolCall { index: idx, id: None, name: String::new(), arguments: String::new() });
                        chat.assistant.tool_calls.sort_by_key(|tc| tc.index);
                    }
                    let target = chat.assistant.tool_calls.iter_mut().find(|tc| tc.index == idx).unwrap();
                    let id = item.get("id").and_then(|v| v.as_str()).map(|s| s.to_string());
                    if let (Some(idv), None) = (&id, &target.id) {
                        target.id = Some(idv.clone());
                    }
                    let name_delta = item.get("function").and_then(|f| f.get("name")).and_then(|n| n.as_str()).unwrap_or("");
                    let args_delta = item.get("function").and_then(|f| f.get("arguments")).and_then(|a| a.as_str()).unwrap_or("");
                    target.name.push_str(name_delta);
                    if utf16_len(&target.arguments) < 16_000 && !args_delta.is_empty() {
                        let room = 16_000 - utf16_len(&target.arguments);
                        target.arguments.push_str(&utf16_take(args_delta, room));
                    }
                    if id.is_some() || !name_delta.is_empty() || !args_delta.is_empty() {
                        deltas.push(ToolCallDelta {
                            index: idx,
                            id,
                            name_delta: if name_delta.is_empty() { None } else { Some(name_delta.to_string()) },
                            arguments_delta: if args_delta.is_empty() { None } else { Some(args_delta.to_string()) },
                        });
                    }
                }
                if !deltas.is_empty() {
                    stream_event.set(
                        "tool_call_deltas",
                        Value::Array(deltas.iter().map(|d| serde_json::to_value(d).unwrap_or(Value::Null)).collect()),
                    );
                    changed = true;
                }
            }
            if let Some(fr) = choice.get("finish_reason").filter(|v| !v.is_null()) {
                let fr_text = match fr {
                    Value::String(s) => s.clone(),
                    other => serde_json::to_string(other).unwrap_or_default(),
                };
                chat.finish_reason = Some(fr_text.clone());
                stream_event.set("finish_reason", Value::String(fr_text));
                changed = true;
            }
            if let Some(usage) = chunk.get("usage").filter(|v| !v.is_null()) {
                chat.usage = Some(usage.clone());
                stream_event.set("usage", usage.clone());
                changed = true;
            }
            if changed {
                Some(LiveChatStreamEvent::Delta(stream_event))
            } else {
                None
            }
        };
        if let Some(event) = event {
            self.emit(chat_id, event);
        }
    }

    pub fn finish(&self, chat_id: &str, status: LiveChatStatus, details: &FinishDetails) {
        let account_model_now = {
            let mut inner = self.inner.lock().unwrap();
            let Some(chat) = inner.chats.get_mut(chat_id) else { return };
            if chat.status != LiveChatStatus::Running {
                return;
            }
            let now = self.now();
            chat.status = status;
            chat.finished_at_ms = Some(now);
            chat.finished_at = Some(iso_from_ms(now));
            if let Some(e) = &details.error {
                chat.error = Some(e.clone());
            }
            if let Some(fr) = &details.finish_reason {
                chat.finish_reason = fr.clone();
            }
            if let Some(u) = &details.usage {
                chat.usage = Some(u.clone());
            }
            (chat.account.clone(), chat.model.clone(), now)
        };
        let snapshot = {
            let mut inner = self.inner.lock().unwrap();
            let (account, model, now) = account_model_now;
            Self::remove_active(&mut inner, &account, chat_id);
            inner.latest_by_account.insert(account, (chat_id.to_string(), model, now));
            let chat = inner.chats.get(chat_id).expect("chat recem-finalizado");
            self.to_snapshot(chat)
        };
        self.emit(chat_id, LiveChatStreamEvent::Done { snapshot });
        {
            let mut inner = self.inner.lock().unwrap();
            if let Some(chat) = inner.chats.get_mut(chat_id) {
                chat.subscribers.clear();
            }
        }
        self.prune();
    }

    pub fn account_activity(&self, account: &str) -> AccountActivity {
        let inner = self.inner.lock().unwrap();
        let active_ids: Vec<String> = inner.active_by_account.get(account).cloned().unwrap_or_default();
        let active_chats: Vec<&ChatRecord> = active_ids
            .iter()
            .filter_map(|id| inner.chats.get(id))
            .filter(|c| c.status == LiveChatStatus::Running)
            .collect();
        let latest_active = active_chats.last();
        let mut active_models: Vec<String> = Vec::new();
        for chat in &active_chats {
            if !active_models.contains(&chat.model) {
                active_models.push(chat.model.clone());
            }
        }
        let latest_valid = inner
            .latest_by_account
            .get(account)
            .filter(|(id, _, _)| inner.chats.contains_key(id));
        AccountActivity {
            current_model: latest_active.map(|c| c.model.clone()),
            active_models,
            active_chat_id: latest_active.map(|c| c.id.clone()),
            active_chat_has_output: latest_active
                .map(|c| {
                    let a = &c.assistant;
                    !(a.content.is_empty()
                        && a.reasoning.is_empty()
                        && a.refusal.is_empty()
                        && !a.tool_calls.iter().any(|t| !t.name.is_empty() || !t.arguments.is_empty()))
                })
                .unwrap_or(false),
            latest_chat_id: latest_valid.map(|(id, _, _)| id.clone()),
            latest_model: latest_valid.map(|(_, m, _)| m.clone()),
        }
    }

    pub fn get(&self, chat_id: &str) -> Option<LiveChatSnapshot> {
        let inner = self.inner.lock().unwrap();
        inner.chats.get(chat_id).map(|chat| self.to_snapshot(chat))
    }

    pub fn subscribe(&self, chat_id: &str, listener: LiveChatListener) -> Option<(LiveChatSnapshot, u64)> {
        let mut inner = self.inner.lock().unwrap();
        let running = {
            let chat = inner.chats.get(chat_id)?;
            chat.status == LiveChatStatus::Running
        };
        let sub_id = inner.next_subscriber + 1;
        inner.next_subscriber = sub_id;
        if running {
            if let Some(chat) = inner.chats.get_mut(chat_id) {
                chat.subscribers.push((sub_id, listener));
            }
        }
        let snapshot = self.to_snapshot(inner.chats.get(chat_id)?);
        Some((snapshot, sub_id))
    }

    pub fn unsubscribe(&self, chat_id: &str, sub_id: u64) {
        {
            let mut inner = self.inner.lock().unwrap();
            if let Some(chat) = inner.chats.get_mut(chat_id) {
                chat.subscribers.retain(|(id, _)| *id != sub_id);
            }
        }
        self.prune();
    }
}

impl Default for LiveChatStore {
    fn default() -> Self {
        Self::new()
    }
}
