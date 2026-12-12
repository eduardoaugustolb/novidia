//! Hub local unificado e barramento realtime — port de
//! `backend/backend-hub.ts`, dividido em host (descoberta/spawn/proxy),
//! rotas `/api` e WebSocket/terminais.

pub mod host;
pub mod routes;
pub mod ws;

pub use host::find_host_binary;
pub use ws::WsSink;

use crate::dashboard_state::DashboardState;
use crate::http::types::{HttpRequest, HttpResponse};
use crate::proxy::protocol::stream_headers;
use crate::updater;
use serde::Serialize;
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use tokio::sync::mpsc;

pub const EVENT_BUFFER_MAX: usize = 1024;
pub const DEFAULT_SNAPSHOT_INTERVAL_MS: i64 = 2_000;
pub const DEFAULT_HEARTBEAT_INTERVAL_MS: i64 = 15_000;
pub const TERMINAL_POLL_INTERVAL_MS: i64 = 60;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RealtimeBusEvent {
    pub id: i64,
    pub r#type: String,
    #[serde(skip_serializing_if = "Option::is_none", rename = "sessionId")]
    pub session_id: Option<String>,
    pub data: Value,
    pub at: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct BackendInfo {
    pub url: String,
    pub pid: i64,
    pub host_url: Option<String>,
    pub host_connected: bool,
    pub version: String,
    pub started_at: String,
}

#[derive(Clone, Default)]
pub struct BackendHubOptions {
    pub state: Option<Arc<DashboardState>>,
    pub novidia_home: Option<String>,
    pub backend_file_path: Option<String>,
    pub host_file_path: Option<String>,
    pub host_url: Option<String>,
    pub host_token: Option<String>,
    pub auto_spawn_host: Option<bool>,
    pub host_binary_path: Option<String>,
    pub workspace_root: Option<String>,
    pub proxy_url: Option<String>,
    pub version: Option<String>,
    pub snapshot_interval_ms: Option<i64>,
    pub heartbeat_interval_ms: Option<i64>,
    pub get_snapshots: Option<Arc<dyn Fn() -> Value + Send + Sync>>,
    pub on_restart: Option<Arc<dyn Fn() + Send + Sync>>,
    pub has_in_flight_generations: Option<Arc<dyn Fn() -> bool + Send + Sync>>,
    pub auto_update_mode: Option<String>,
    pub update_check_interval_ms: Option<i64>,
}

pub struct ManagedHost {
    pub child: tokio::process::Child,
    pub stdin: Option<tokio::process::ChildStdin>,
    pub url: String,
    pub token: String,
}

pub struct Inner {
    pub public_url: String,
    pub owned_pid: i64,
    pub version: String,
    pub host_url: Option<String>,
    pub host_token: Option<String>,
    pub host_connected: bool,
    pub managed_host: Option<ManagedHost>,
    pub closing: bool,
    pub started: bool,
    pub owned_backend_file: bool,
    pub next_event_id: i64,
    pub event_buffer: std::collections::VecDeque<RealtimeBusEvent>,
    pub sse_subscribers: Vec<(u64, mpsc::UnboundedSender<String>)>,
    pub ws_clients: Vec<ws::WsClient>,
    pub next_subscriber: u64,
    pub snapshot_hashes: HashMap<String, String>,
    pub snapshot_task: Option<tokio::task::JoinHandle<()>>,
    pub pending_snapshot: bool,
    pub upstream_task: Option<tokio::task::AbortHandle>,
    pub upstream_running: bool,
    pub last_upstream_event_id: Option<String>,
    pub update_task: Option<tokio::task::JoinHandle<()>>,
    pub terminal_watchers: HashMap<String, Arc<ws::TerminalWatcher>>,
}

pub struct BackendHub {
    pub inner: Mutex<Inner>,
    pub options: BackendHubOptions,
    pub novidia_home: PathBuf,
    pub backend_file_path: PathBuf,
    pub snapshot_interval_ms: i64,
    pub heartbeat_interval_ms: i64,
    pub started_at: String,
}

pub fn iso_now() -> String {
    chrono::Utc::now().format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string()
}

pub fn resolve_novidia_home(override_: Option<&str>) -> PathBuf {
    let env = crate::identity::process_env();
    updater::resolve_novidia_home(override_, &env)
}

pub fn is_loopback_url(raw: &str) -> bool {
    match url::Url::parse(raw) {
        Ok(parsed) => {
            (parsed.scheme() == "http" || parsed.scheme() == "https")
                && ["127.0.0.1", "localhost", "::1", "[::1]"].contains(&parsed.host_str().unwrap_or(""))
        }
        Err(_) => false,
    }
}

pub fn is_loopback_origin(raw: &str) -> bool {
    match url::Url::parse(raw) {
        Ok(parsed) => ["127.0.0.1", "localhost", "::1", "[::1]"]
            .contains(&parsed.host_str().unwrap_or("")),
        Err(_) => false,
    }
}

pub fn read_package_version() -> String {
    let base = updater::repo_root_from_cwd();
    updater::read_current_version(&base, &crate::identity::process_env())
}

pub fn random_hex_token(bytes: usize) -> String {
    use rand::RngCore;
    let mut buf = vec![0u8; bytes];
    rand::rng().fill_bytes(&mut buf);
    buf.iter().map(|b| format!("{b:02x}")).collect()
}

impl BackendHub {
    pub fn new(mut options: BackendHubOptions) -> Arc<Self> {
        let novidia_home = resolve_novidia_home(options.novidia_home.as_deref());
        let backend_file_path = options
            .backend_file_path
            .clone()
            .map(PathBuf::from)
            .unwrap_or_else(|| novidia_home.join("backend.json"));
        let env = crate::identity::process_env();
        let host_url = options
            .host_url
            .clone()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .or_else(|| env.get("NOVIDIA_HOST_URL").map(|s| s.trim().to_string()).filter(|s| !s.is_empty()));
        let host_token = options
            .host_token
            .clone()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .or_else(|| env.get("NOVIDIA_HOST_TOKEN").map(|s| s.trim().to_string()).filter(|s| !s.is_empty()));
        options.host_url = host_url.clone();
        options.host_token = host_token.clone();
        let snapshot_interval_ms = options.snapshot_interval_ms.unwrap_or(DEFAULT_SNAPSHOT_INTERVAL_MS);
        let heartbeat_interval_ms = options.heartbeat_interval_ms.unwrap_or(DEFAULT_HEARTBEAT_INTERVAL_MS);
        Arc::new(BackendHub {
            inner: Mutex::new(Inner {
                public_url: options.proxy_url.clone().unwrap_or_else(|| "http://127.0.0.1:8788".to_string()),
                owned_pid: std::process::id() as i64,
                version: options.version.clone().unwrap_or_else(|| "0.1.0".to_string()),
                host_url: host_url.clone(),
                host_token: host_token.clone(),
                host_connected: host_url.is_some(),
                managed_host: None,
                closing: false,
                started: false,
                owned_backend_file: false,
                next_event_id: 0,
                event_buffer: std::collections::VecDeque::new(),
                sse_subscribers: Vec::new(),
                ws_clients: Vec::new(),
                next_subscriber: 0,
                snapshot_hashes: HashMap::new(),
                snapshot_task: None,
                pending_snapshot: false,
                upstream_task: None,
                upstream_running: false,
                last_upstream_event_id: None,
                update_task: None,
                terminal_watchers: HashMap::new(),
            }),
            novidia_home,
            backend_file_path,
            snapshot_interval_ms,
            heartbeat_interval_ms,
            started_at: iso_now(),
            options,
        })
    }

    pub fn total_clients(&self) -> usize {
        let inner = self.inner.lock().unwrap();
        inner.sse_subscribers.len() + inner.ws_clients.len()
    }

    pub fn publish(&self, ty: &str, data: Value, session_id: Option<String>) -> RealtimeBusEvent {
        let event = {
            let mut inner = self.inner.lock().unwrap();
            inner.next_event_id += 1;
            let event = RealtimeBusEvent {
                id: inner.next_event_id,
                r#type: ty.to_string(),
                session_id,
                data,
                at: iso_now(),
            };
            inner.event_buffer.push_back(event.clone());
            while inner.event_buffer.len() > EVENT_BUFFER_MAX {
                inner.event_buffer.pop_front();
            }
            // Serialize publication with replay and subscription registration.
            if !inner.sse_subscribers.is_empty() {
                let frame = format_sse_event(&event);
                inner.sse_subscribers.retain(|(_, tx)| tx.send(frame.clone()).is_ok());
            }
            event
        };
        self.broadcast_ws(&event);
        event
    }

    fn broadcast_ws(&self, event: &RealtimeBusEvent) {
        let ws_sinks: Vec<_> = self.inner.lock().unwrap().ws_clients.iter().map(|c| c.sink.clone()).collect();
        if ws_sinks.is_empty() { return; }
        let ws_text = serde_json::to_string(event).unwrap_or_default();
        for sink in ws_sinks {
            let _ = sink.send_text(ws_text.clone());
        }
    }

    pub fn replay_after(&self, after_id: i64) -> Vec<RealtimeBusEvent> {
        if after_id < 0 {
            return Vec::new();
        }
        self.inner.lock().unwrap().event_buffer.iter().filter(|e| e.id > after_id).cloned().collect()
    }

    pub fn info(&self) -> BackendInfo {
        let inner = self.inner.lock().unwrap();
        BackendInfo {
            url: inner.public_url.clone(),
            pid: inner.owned_pid,
            host_url: inner.host_url.clone(),
            host_connected: inner.host_connected,
            version: inner.version.clone(),
            started_at: self.started_at.clone(),
        }
    }

    pub fn get_host_endpoint(&self) -> Option<(String, Option<String>)> {
        let inner = self.inner.lock().unwrap();
        inner.host_url.clone().map(|u| (u, inner.host_token.clone()))
    }

    pub async fn write_backend_file(&self) {
        {
            let inner = self.inner.lock().unwrap();
            if inner.closing {
                return;
            }
        }
        let info = self.info();
        let dir = self.backend_file_path.parent().map(|p| p.to_path_buf()).unwrap_or_default();
        let _ = std::fs::create_dir_all(&dir);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700));
        }
        let tmp = PathBuf::from(format!(
            "{}.tmp.{}.{}",
            self.backend_file_path.display(),
            std::process::id(),
            &random_hex_token(4)
        ));
        let text = format!("{}\n", serde_json::to_string_pretty(&info).unwrap_or_default());
        let write_result = (|| -> std::io::Result<()> {
            #[cfg(unix)]
            {
                use std::io::Write;
                use std::os::unix::fs::OpenOptionsExt;
                let mut file = std::fs::OpenOptions::new()
                    .write(true)
                    .create(true)
                    .truncate(true)
                    .mode(0o600)
                    .open(&tmp)?;
                file.write_all(text.as_bytes())?;
            }
            #[cfg(not(unix))]
            {
                std::fs::write(&tmp, &text)?;
            }
            std::fs::rename(&tmp, &self.backend_file_path)
        })();
        if write_result.is_ok() {
            self.inner.lock().unwrap().owned_backend_file = true;
        }
    }

    async fn remove_backend_file_if_owned(&self) {
        let (owned, pid) = {
            let inner = self.inner.lock().unwrap();
            (inner.owned_backend_file, inner.owned_pid)
        };
        if !owned {
            return;
        }
        if let Ok(raw) = std::fs::read_to_string(&self.backend_file_path) {
            if let Ok(parsed) = serde_json::from_str::<Value>(&raw) {
                if parsed.get("pid").and_then(|p| p.as_i64()) == Some(pid) {
                    let _ = std::fs::remove_file(&self.backend_file_path);
                }
            }
        }
        self.inner.lock().unwrap().owned_backend_file = false;
    }

    pub fn schedule_snapshot_push(self: &Arc<Self>) {
        {
            let mut inner = self.inner.lock().unwrap();
            if inner.closing || inner.sse_subscribers.is_empty() && inner.ws_clients.is_empty() || inner.pending_snapshot {
                return;
            }
            inner.pending_snapshot = true;
        }
        let this = self.clone();
        tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            {
                let mut inner = this.inner.lock().unwrap();
                inner.pending_snapshot = false;
            }
            this.emit_snapshots(false).await;
        });
    }

    pub async fn emit_snapshots(&self, force_all: bool) {
        if self.inner.lock().unwrap().closing || self.total_clients() == 0 {
            return;
        }
        let Some(get) = &self.options.get_snapshots else { return };
        let snapshots = get();
        let Some(obj) = snapshots.as_object() else { return };
        let keys: [(&str, &str); 5] = [
            ("state", "backend.state"),
            ("resources", "backend.resources"),
            ("telemetry", "backend.telemetry"),
            ("orchestrator", "backend.orchestrator"),
            ("logs", "backend.logs"),
        ];
        for (key, event_type) in keys {
            let Some(value) = obj.get(key) else { continue };
            if value.is_null() && !obj.contains_key(key) {
                continue;
            }
            let serialized = serde_json::to_string(value).unwrap_or_default();
            {
                let mut inner = self.inner.lock().unwrap();
                if !force_all && inner.snapshot_hashes.get(key) == Some(&serialized) {
                    continue;
                }
                inner.snapshot_hashes.insert(key.to_string(), serialized);
            }
            self.publish(event_type, value.clone(), None);
        }
    }

    pub fn ensure_snapshot_loop(self: &Arc<Self>) {
        let mut inner = self.inner.lock().unwrap();
        if inner.closing || (inner.sse_subscribers.is_empty() && inner.ws_clients.is_empty()) {
            return;
        }
        if inner.snapshot_task.is_none() {
            let this = self.clone();
            let interval = self.snapshot_interval_ms.max(1) as u64;
            let handle = tokio::spawn(async move {
                loop {
                    tokio::time::sleep(std::time::Duration::from_millis(interval)).await;
                    this.emit_snapshots(false).await;
                }
            });
            inner.snapshot_task = Some(handle);
        }
    }

    pub fn stop_snapshot_loop_if_idle(&self) {
        let mut inner = self.inner.lock().unwrap();
        if !inner.sse_subscribers.is_empty() || !inner.ws_clients.is_empty() {
            return;
        }
        if let Some(task) = inner.snapshot_task.take() {
            task.abort();
        }
        inner.pending_snapshot = false;
        inner.snapshot_hashes.clear();
    }

    pub fn resolve_auto_update_mode(&self) -> String {
        if let Some(mode) = &self.options.auto_update_mode {
            return mode.clone();
        }
        let env = crate::identity::process_env();
        let raw = env.get("NOVIDIA_AUTO_UPDATE").map(|s| s.trim().to_lowercase()).unwrap_or_default();
        match raw.as_str() {
            "off" | "check" | "apply" => raw,
            _ => "check".to_string(),
        }
    }

    pub async fn run_background_update_check(&self) {
        let mode = self.resolve_auto_update_mode();
        if mode == "off" {
            return;
        }
        let version = self.inner.lock().unwrap().version.clone();
        let fetch = updater::ReqwestFetch {
            client: reqwest::Client::new(),
            timeout: std::time::Duration::from_secs(10),
        };
        let opts = updater::CheckOptions {
            repo: None,
            force: false,
            novidia_home: Some(&self.novidia_home.to_string_lossy()),
            current_version: Some(&version),
            token: None,
            now_ms: None,
        };
        let env = crate::identity::process_env();
        let status = updater::check_for_update(&fetch, &opts, &env).await;
        if status.update_available {
            if let Some(tag) = &status.tag {
                let value = serde_json::to_value(&status).unwrap_or(Value::Null);
                self.publish("backend.update", value, None);
                let in_flight = self
                    .options
                    .has_in_flight_generations
                    .as_ref()
                    .map(|f| f())
                    .unwrap_or(false);
                if mode == "apply" && !in_flight {
                    let spawn = updater::ProcessSpawn;
                    let result = updater::apply_backend_update(
                        &fetch,
                        &spawn,
                        &updater::ApplyOptions {
                            tag,
                            repo: None,
                            backend_dir: None,
                            novidia_home: Some(&self.novidia_home.to_string_lossy()),
                            current_version: Some(&version),
                            token: None,
                            now_ms: None,
                        },
                        &env,
                    )
                    .await;
                    if result.ok {
                        if let Some(cb) = &self.options.on_restart {
                            cb();
                        }
                    }
                }
            }
        }
    }

    pub async fn start(self: &Arc<Self>, url: Option<&str>, pid: Option<i64>) -> BackendInfo {
        if let Some(u) = url {
            self.inner.lock().unwrap().public_url = u.to_string();
        }
        if let Some(p) = pid {
            self.inner.lock().unwrap().owned_pid = p;
        }
        let version = self.options.version.clone().unwrap_or_else(read_package_version);
        self.inner.lock().unwrap().version = version;
        self.inner.lock().unwrap().started = true;
        let _ = self.ensure_host().await;
        self.write_backend_file().await;
        self.start_upstream_events_loop();
        if self.resolve_auto_update_mode() != "off" {
            let this = self.clone();
            tokio::spawn(async move {
                this.run_background_update_check().await;
            });
            let interval = self.options.update_check_interval_ms.unwrap_or(updater::UPDATE_CACHE_TTL_MS).max(1) as u64;
            let this = self.clone();
            let handle = tokio::spawn(async move {
                loop {
                    tokio::time::sleep(std::time::Duration::from_millis(interval)).await;
                    this.run_background_update_check().await;
                }
            });
            self.inner.lock().unwrap().update_task = Some(handle);
        }
        self.info()
    }

    pub async fn close(&self, keep_backend_file: bool) {
        {
            let mut inner = self.inner.lock().unwrap();
            inner.closing = true;
            inner.started = false;
        }
        if let Some(task) = self.inner.lock().unwrap().update_task.take() {
            task.abort();
        }
        if let Some(task) = self.inner.lock().unwrap().snapshot_task.take() {
            task.abort();
        }
        if let Some(task) = self.inner.lock().unwrap().upstream_task.take() {
            task.abort();
        }
        {
            let mut inner = self.inner.lock().unwrap();
            inner.pending_snapshot = false;
            for watcher in inner.terminal_watchers.values() {
                let mut w = watcher.state.lock().unwrap();
                w.stopped = true;
            }
            inner.terminal_watchers.clear();
            inner.sse_subscribers.clear();
            let clients: Vec<ws::WsClient> = std::mem::take(&mut inner.ws_clients);
            drop(inner);
            for client in clients {
                let _ = client.sink.close();
            }
        }
        let managed = self.inner.lock().unwrap().managed_host.take();
        if let Some(mut managed) = managed {
            let client = reqwest::Client::new();
            let _ = client
                .post(format!("{}/host/shutdown", managed.url.trim_end_matches('/')))
                .timeout(std::time::Duration::from_millis(1_500))
                .header("x-novidia-host-token", managed.token.clone())
                .header("authorization", format!("Bearer {}", managed.token))
                .send()
                .await;
            drop(managed.stdin.take());
            let _ = managed.child.start_kill();
            let _ = tokio::time::timeout(std::time::Duration::from_secs(3), managed.child.wait()).await;
            let _ = managed.child.kill().await;
        }
        if !keep_backend_file {
            self.remove_backend_file_if_owned().await;
        }
    }
}

pub fn format_sse_event(event: &RealtimeBusEvent) -> String {
    format!("id: {}\nevent: {}\ndata: {}\n\n", event.id, event.r#type, serde_json::to_string(event).unwrap_or_default())
}

pub fn json_text(value: &Value) -> String {
    serde_json::to_string(value).unwrap_or_default()
}

impl From<&RealtimeBusEvent> for Value {
    fn from(event: &RealtimeBusEvent) -> Value {
        serde_json::to_value(event).unwrap_or(Value::Null)
    }
}

pub fn empty_stream_response(status: i64) -> HttpResponse {
    HttpResponse::new(status, crate::http::types::ResponseBody::Empty)
}

pub fn stream_response(stream: crate::http::types::ByteStream) -> HttpResponse {
    HttpResponse::stream(200, stream, stream_headers())
}

pub fn _unused_map(_: Map<String, Value>) {}
