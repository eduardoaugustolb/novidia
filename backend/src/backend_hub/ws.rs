//! Clientes WebSocket do hub e vigias de terminal — port da parte WS de
//! `backend/backend-hub.ts`.

use super::host::host_headers;
use super::{iso_now, BackendHub, TERMINAL_POLL_INTERVAL_MS};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

pub trait WsSink: Send + Sync {
    fn send_text(&self, text: String) -> Result<(), String>;
    fn close(&self) -> Result<(), String>;
}

pub struct WsClient {
    pub id: u64,
    pub client_id: String,
    pub sink: Arc<dyn WsSink>,
    pub subscribed_terminals: Mutex<HashSet<String>>,
}

pub struct TerminalWatcherState {
    pub subscribers: Vec<u64>,
    pub last_seq: i64,
    pub last_status: Option<String>,
    pub stopped: bool,
}

pub struct TerminalWatcher {
    pub terminal_id: String,
    pub state: Mutex<TerminalWatcherState>,
}

impl BackendHub {
    pub fn ws_open(self: &Arc<Self>, sink: Arc<dyn WsSink>) -> u64 {
        let was_zero = self.total_clients() == 0;
        let id = {
            let mut inner = self.inner.lock().unwrap();
            inner.next_subscriber += 1;
            let id = inner.next_subscriber;
            inner.ws_clients.push(WsClient {
                id,
                client_id: new_uuid(),
                sink,
                subscribed_terminals: Mutex::new(HashSet::new()),
            });
            id
        };
        self.ensure_snapshot_loop();
        let _ = was_zero;
        let this = self.clone();
        tokio::spawn(async move {
            this.emit_snapshots(true).await;
        });
        id
    }

    pub fn ws_close(&self, client_id: u64) {
        let terminals: Vec<String> = {
            let mut inner = self.inner.lock().unwrap();
            let Some(pos) = inner.ws_clients.iter().position(|c| c.id == client_id) else {
                return;
            };
            let client = inner.ws_clients.remove(pos);
            let drained: Vec<String> = client.subscribed_terminals.lock().unwrap().iter().cloned().collect();
            drained
        };
        for terminal_id in terminals {
            self.unsubscribe_terminal(client_id, &terminal_id);
        }
        self.stop_snapshot_loop_if_idle();
    }

    pub fn ws_message(self: &Arc<Self>, client_id: u64, raw: &str) {
        let msg: Value = match serde_json::from_str(raw) {
            Ok(v) => v,
            Err(_) => {
                self.ws_send(client_id, &json!({"type": "error", "error": "JSON inválido."}).to_string());
                return;
            }
        };
        let ty = msg.get("type").and_then(|t| t.as_str()).unwrap_or("").to_string();
        match ty.as_str() {
            "ping" => {
                self.ws_send(client_id, &json!({"type": "pong"}).to_string());
            }
            "terminal.subscribe" => {
                if let Some(terminal_id) = msg.get("terminalId").and_then(|v| v.as_str()) {
                    let since = msg.get("since").and_then(|v| v.as_i64());
                    self.subscribe_terminal(client_id, terminal_id, since);
                }
            }
            "terminal.unsubscribe" => {
                if let Some(terminal_id) = msg.get("terminalId").and_then(|v| v.as_str()) {
                    self.unsubscribe_terminal(client_id, terminal_id);
                }
            }
            "terminal.input" => {
                if let Some(terminal_id) = msg.get("terminalId").and_then(|v| v.as_str()) {
                    let data = msg.get("data").and_then(|v| v.as_str()).unwrap_or("").to_string();
                    let this = self.clone();
                    let terminal_id = terminal_id.to_string();
                    tokio::spawn(async move {
                        this.send_terminal_command(client_id, &terminal_id, "input", json!({"data": data})).await;
                    });
                }
            }
            "terminal.resize" => {
                if let Some(terminal_id) = msg.get("terminalId").and_then(|v| v.as_str()) {
                    let cols = msg.get("cols").and_then(|v| v.as_i64()).filter(|v| *v != 0).unwrap_or(80);
                    let rows = msg.get("rows").and_then(|v| v.as_i64()).filter(|v| *v != 0).unwrap_or(24);
                    let this = self.clone();
                    let terminal_id = terminal_id.to_string();
                    tokio::spawn(async move {
                        this.send_terminal_command(client_id, &terminal_id, "resize", json!({"cols": cols, "rows": rows})).await;
                    });
                }
            }
            _ => {}
        }
    }

    fn ws_send(&self, client_id: u64, text: &str) {
        let sink = {
            let inner = self.inner.lock().unwrap();
            inner.ws_clients.iter().find(|c| c.id == client_id).map(|c| c.sink.clone())
        };
        if let Some(sink) = sink {
            let _ = sink.send_text(text.to_string());
        }
    }

    fn subscribe_terminal(self: &Arc<Self>, client_id: u64, terminal_id: &str, since: Option<i64>) {
        if terminal_id.is_empty() {
            return;
        }
        {
            let inner = self.inner.lock().unwrap();
            if let Some(client) = inner.ws_clients.iter().find(|c| c.id == client_id) {
                client.subscribed_terminals.lock().unwrap().insert(terminal_id.to_string());
            }
        }
        let watcher: Arc<TerminalWatcher> = {
            let mut inner = self.inner.lock().unwrap();
            match inner.terminal_watchers.get(terminal_id) {
                Some(w) => {
                    let w = w.clone();
                    drop(inner);
                    {
                        let mut st = w.state.lock().unwrap();
                        if !st.subscribers.contains(&client_id) {
                            st.subscribers.push(client_id);
                        }
                        if let Some(since) = since.filter(|v| *v >= 0 && *v < st.last_seq) {
                            st.last_seq = since.max(0);
                        }
                        st.last_status = None;
                    }
                    w
                }
                None => {
                    let w = Arc::new(TerminalWatcher {
                        terminal_id: terminal_id.to_string(),
                        state: Mutex::new(TerminalWatcherState {
                            subscribers: vec![client_id],
                            last_seq: since.filter(|v| *v >= 0).unwrap_or(0),
                            last_status: None,
                            stopped: false,
                        }),
                    });
                    inner.terminal_watchers.insert(terminal_id.to_string(), w.clone());
                    w
                }
            }
        };
        let this = self.clone();
        tokio::spawn(async move {
            this.poll_terminal(watcher).await;
        });
    }

    fn unsubscribe_terminal(&self, client_id: u64, terminal_id: &str) {
        {
            let inner = self.inner.lock().unwrap();
            if let Some(client) = inner.ws_clients.iter().find(|c| c.id == client_id) {
                client.subscribed_terminals.lock().unwrap().remove(terminal_id);
            }
        }
        let watcher = self.inner.lock().unwrap().terminal_watchers.get(terminal_id).cloned();
        if let Some(watcher) = watcher {
            let mut st = watcher.state.lock().unwrap();
            st.subscribers.retain(|id| *id != client_id);
            if st.subscribers.is_empty() {
                st.stopped = true;
                drop(st);
                self.inner.lock().unwrap().terminal_watchers.remove(terminal_id);
            }
        }
    }

    async fn poll_terminal(self: &Arc<Self>, watcher: Arc<TerminalWatcher>) {
        loop {
            let (stopped, last_seq, subscriber_count) = {
                let st = watcher.state.lock().unwrap();
                (st.stopped, st.last_seq, st.subscribers.len())
            };
            if stopped || subscriber_count == 0 {
                return;
            }
            if self.inner.lock().unwrap().closing {
                return;
            }
            let host_url = self.inner.lock().unwrap().host_url.clone();
            let Some(host_url) = host_url else {
                tokio::time::sleep(std::time::Duration::from_millis(TERMINAL_POLL_INTERVAL_MS.max(1) as u64)).await;
                continue;
            };
            let url = format!(
                "{}/terminals/{}/output?since={}",
                host_url.trim_end_matches('/'),
                urlencoding(&watcher.terminal_id),
                last_seq
            );
            let client = reqwest::Client::new();
            let token = self.inner.lock().unwrap().host_token.clone();
            let result = client
                .get(&url)
                .timeout(std::time::Duration::from_secs(2))
                .headers(host_headers(&token, None))
                .send()
                .await;
            match result {
                Ok(resp) if resp.status().is_success() => {
                    let data: Value = resp.json().await.unwrap_or(Value::Null);
                    let next_seq = data.get("seq").and_then(|v| v.as_i64()).unwrap_or(last_seq);
                    let has_chunks = data.get("chunks").and_then(|c| c.as_array()).map(|a| !a.is_empty()).unwrap_or(false);
                    let status = data.get("status").and_then(|s| s.as_str()).map(|s| s.to_string());
                    let status_changed = status.is_some() && status != watcher.state.lock().unwrap().last_status;
                    let should_send = next_seq > last_seq
                        || has_chunks
                        || status_changed
                        || watcher.state.lock().unwrap().last_status.is_none();
                    if should_send {
                        {
                            let mut st = watcher.state.lock().unwrap();
                            st.last_seq = next_seq;
                            if status.is_some() {
                                st.last_status = status.clone();
                            }
                        }
                        let mut payload = serde_json::Map::new();
                        payload.insert("type".to_string(), json!("terminal.output"));
                        payload.insert("terminalId".to_string(), json!(watcher.terminal_id));
                        if let Some(obj) = data.as_object() {
                            for (k, v) in obj {
                                payload.insert(k.clone(), v.clone());
                            }
                        }
                        let text = Value::Object(payload).to_string();
                        for sub_id in watcher.state.lock().unwrap().subscribers.clone() {
                            self.ws_send(sub_id, &text);
                        }
                    }
                    if status.as_deref() == Some("exited") || status.as_deref() == Some("closed") {
                        watcher.state.lock().unwrap().stopped = true;
                        self.inner.lock().unwrap().terminal_watchers.remove(&watcher.terminal_id);
                        return;
                    }
                }
                Ok(resp) if resp.status().as_u16() == 404 => {
                    let text = json!({"type": "terminal.error", "terminalId": watcher.terminal_id, "error": "Terminal não encontrado."}).to_string();
                    for sub_id in watcher.state.lock().unwrap().subscribers.clone() {
                        self.ws_send(sub_id, &text);
                    }
                    watcher.state.lock().unwrap().stopped = true;
                    self.inner.lock().unwrap().terminal_watchers.remove(&watcher.terminal_id);
                    return;
                }
                _ => {}
            }
            let should_continue = {
                let st = watcher.state.lock().unwrap();
                !st.stopped && !st.subscribers.is_empty()
            };
            if !should_continue || self.inner.lock().unwrap().closing {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(TERMINAL_POLL_INTERVAL_MS.max(1) as u64)).await;
        }
    }

    async fn send_terminal_command(&self, client_id: u64, terminal_id: &str, action: &str, body: Value) {
        let host_url = self.inner.lock().unwrap().host_url.clone();
        let Some(host_url) = host_url else {
            self.ws_send(client_id, &json!({"type": "terminal.error", "terminalId": terminal_id, "error": "Host Rust indisponível."}).to_string());
            return;
        };
        let url = format!(
            "{}/terminals/{}/{}",
            host_url.trim_end_matches('/'),
            urlencoding(terminal_id),
            action
        );
        let client = reqwest::Client::new();
        let token = self.inner.lock().unwrap().host_token.clone();
        let result = client
            .post(&url)
            .timeout(std::time::Duration::from_secs(5))
            .headers(host_headers(&token, Some("application/json")))
            .body(body.to_string())
            .send()
            .await;
        match result {
            Ok(resp) if resp.status().is_success() => {
                let ack: Value = resp.json().await.unwrap_or_else(|_| json!({"ok": true}));
                let mut payload = serde_json::Map::new();
                payload.insert("type".to_string(), json!("terminal.ack"));
                payload.insert("action".to_string(), json!(action));
                payload.insert("terminalId".to_string(), json!(terminal_id));
                if let Some(obj) = ack.as_object() {
                    for (k, v) in obj {
                        payload.insert(k.clone(), v.clone());
                    }
                }
                self.ws_send(client_id, &Value::Object(payload).to_string());
            }
            Ok(resp) => {
                self.ws_send(
                    client_id,
                    &json!({"type": "terminal.error", "terminalId": terminal_id, "action": action, "error": format!("HTTP {}", resp.status().as_u16())}).to_string(),
                );
            }
            Err(e) => {
                self.ws_send(
                    client_id,
                    &json!({"type": "terminal.error", "terminalId": terminal_id, "action": action, "error": e.to_string()}).to_string(),
                );
            }
        }
    }
}

pub fn new_uuid() -> String {
    use rand::Rng;
    let mut bytes = [0u8; 16];
    rand::rng().fill(&mut bytes);
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], bytes[6], bytes[7], bytes[8], bytes[9],
        bytes[10], bytes[11], bytes[12], bytes[13], bytes[14], bytes[15]
    )
}

fn urlencoding(s: &str) -> String {
    // encodeURIComponent
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' | b'!' | b'\'' | b'(' | b')' | b'*' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

#[allow(dead_code)]
fn _unused(_: HashMap<String, String>) {
    let _ = iso_now();
}
