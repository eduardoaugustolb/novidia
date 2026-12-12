//! Supervisor do proxy — port de `createSupervisor` em
//! `backend/supervisor.ts` (restart gracioso com dreno, proxy reverso,
//! WebSocket upstream).

pub mod process;

pub use process::{run_dashboard_build, spawn_core_process, validate_core_modules, CoreProcess, SpawnCoreOptions};

use crate::backend_hub::WsSink;
use crate::http::types::{HttpRequest, HttpResponse, ResponseBody};
use crate::proxy::protocol::stream_failure_body;
use futures::StreamExt;
use serde::Serialize;
use serde_json::{json, Map, Value};
use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use tokio::sync::Notify;

pub type SpawnFuture = Pin<Box<dyn Future<Output = Result<Arc<CoreProcess>, String>> + Send>>;
pub type SpawnCoreFn = Arc<dyn Fn(SpawnContext) -> SpawnFuture + Send + Sync>;

#[derive(Debug, Clone)]
pub struct SpawnContext {
    pub token: String,
    pub public_origin: String,
    pub generation: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum RestartPhase {
    Idle,
    Validating,
    Draining,
    Restarting,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum RestartScope {
    All,
    Dashboard,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RestartStatus {
    pub status: RestartPhase,
    pub scope: Option<RestartScope>,
    pub generation: i64,
    pub in_flight_old: i64,
    pub held_requests: usize,
    pub started_at: Option<i64>,
    pub last_completed_at: Option<i64>,
    pub last_error: Option<String>,
    pub dashboard_version: String,
}

pub struct SupervisorOptions {
    pub dashboard_dir: PathBuf,
    pub spawn_core: SpawnCoreFn,
    pub build_dashboard: Arc<dyn Fn() -> Pin<Box<dyn Future<Output = Result<(), String>> + Send>> + Send + Sync>,
    pub validate_core: Option<Arc<dyn Fn() -> Pin<Box<dyn Future<Output = Result<(), String>> + Send>> + Send + Sync>>,
    pub drain_timeout_ms: Option<i64>,
    pub readiness_timeout_ms: Option<i64>,
    pub public_origin: Option<String>,
}

struct Slot {
    core: Arc<CoreProcess>,
    in_flight: Mutex<i64>,
    generation: i64,
}

struct State {
    public_origin: String,
    active: Option<Arc<Slot>>,
    draining: Option<Arc<Slot>>,
    generation: i64,
    dashboard_seq: i64,
    dashboard_version: String,
    phase: RestartPhase,
    scope: Option<RestartScope>,
    started_at: Option<i64>,
    last_completed_at: Option<i64>,
    last_error: Option<String>,
    last_core_state: Value,
    closing: bool,
    held: Vec<tokio::sync::oneshot::Sender<Result<Arc<Slot>, String>>>,
    drain_waiters: Vec<tokio::sync::oneshot::Sender<()>>,
    dashboard_build_cell: Option<Arc<SharedCell<DashboardRestartResult>>>,
    core_restart_cell: Option<Arc<SharedCell<CoreRestartResult>>>,
}

#[derive(Debug, Clone, Serialize)]
pub struct DashboardRestartResult {
    pub ok: bool,
    pub scope: &'static str,
    pub dashboard_version: String,
    pub system: Value,
}

#[derive(Debug, Clone, Serialize)]
pub struct CoreRestartResult {
    pub ok: bool,
    pub scope: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    pub system: Value,
}

const HOP_BY_HOP: &[&str] = &[
    "host",
    "connection",
    "keep-alive",
    "proxy-authenticate",
    "proxy-authorization",
    "te",
    "trailer",
    "transfer-encoding",
    "upgrade",
    "content-length",
];

const CSP: &str = "default-src 'self'; style-src 'self'; img-src 'self' data:; base-uri 'none'; frame-ancestors 'none'";

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

pub struct SharedCell<T: Clone> {
    result: Mutex<Option<T>>,
    notify: Arc<Notify>,
}

impl<T: Clone> SharedCell<T> {
    fn new() -> Self {
        SharedCell { result: Mutex::new(None), notify: Arc::new(Notify::new()) }
    }
    async fn wait(&self) -> Option<T> {
        loop {
            let notified = self.notify.notified();
            if let Some(r) = self.result.lock().unwrap().clone() {
                return Some(r);
            }
            notified.await;
        }
    }
    fn set(&self, value: T) {
        *self.result.lock().unwrap() = Some(value);
        self.notify.notify_waiters();
    }
}

pub struct Supervisor {
    token: String,
    options: SupervisorOptions,
    drain_timeout_ms: i64,
    readiness_timeout_ms: i64,
    state: Mutex<State>,
    drain_notify: Arc<Notify>,
    exit_tx: tokio::sync::mpsc::UnboundedSender<Arc<Slot>>,
    exit_rx: Mutex<Option<tokio::sync::mpsc::UnboundedReceiver<Arc<Slot>>>>,
}

fn message_of(error: &str) -> String {
    error.to_string()
}

fn json_error(claude: bool, status: i64, text: &str) -> HttpResponse {
    let body = if claude {
        json!({"type": "error", "error": {"type": if status == 499 { "invalid_request_error" } else { "api_error" }, "message": text}})
    } else {
        json!({"error": {"message": text, "type": "proxy_error", "code": status}})
    };
    HttpResponse::json_value(status, &body)
}

async fn wait_for_ready(url: &str, token: &str, timeout_ms: i64) -> Result<(), String> {
    let deadline = std::time::Instant::now() + std::time::Duration::from_millis(timeout_ms.max(1) as u64);
    let mut last_error = "O core não respondeu a tempo.".to_string();
    let client = reqwest::Client::new();
    while std::time::Instant::now() < deadline {
        let result = client
            .get(format!("{url}/_internal/ready"))
            .timeout(std::time::Duration::from_millis(1_500))
            .header("x-playground-supervisor-token", token)
            .send()
            .await;
        match result {
            Ok(resp) if resp.status().is_success() => return Ok(()),
            Ok(resp) => {
                last_error = format!("HTTP {}", resp.status().as_u16());
            }
            Err(e) => {
                last_error = e.to_string();
            }
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    Err(format!("Core não ficou pronto em {timeout_ms} ms ({last_error})."))
}

pub fn track_body_stream(
    stream: crate::http::types::ByteStream,
    on_done: Arc<dyn Fn() + Send + Sync>,
) -> crate::http::types::ByteStream {
    let done = Arc::new(std::sync::atomic::AtomicBool::new(false));
    Box::pin(futures::stream::unfold(
        (stream, done, on_done),
        |(mut stream, done, on_done)| async move {
            match stream.next().await {
                Some(item) => {
                    if item.is_err() && !done.swap(true, std::sync::atomic::Ordering::SeqCst) {
                        on_done();
                    }
                    Some((item, (stream, done, on_done)))
                }
                None => {
                    if !done.swap(true, std::sync::atomic::Ordering::SeqCst) {
                        on_done();
                    }
                    None
                }
            }
        },
    ))
}

impl Supervisor {
    pub fn new(options: SupervisorOptions) -> Arc<Self> {
        let drain_timeout_ms = options.drain_timeout_ms.unwrap_or_else(|| {
            std::env::var("PLAYGROUND_RESTART_DRAIN_TIMEOUT")
                .ok()
                .and_then(|v| v.trim().parse::<f64>().ok())
                .filter(|v| v.is_finite() && *v > 0.0)
                .map(|v| v as i64)
                .unwrap_or(10 * 60_000)
        });
        let readiness_timeout_ms = options.readiness_timeout_ms.unwrap_or(15_000);
        let public_origin = options.public_origin.clone().unwrap_or_else(|| "http://127.0.0.1:8788".to_string());
        let dashboard_version = format!("1-{}", now_ms());
        let (exit_tx, exit_rx) = tokio::sync::mpsc::unbounded_channel::<Arc<Slot>>();
        Arc::new(Supervisor {
            exit_tx,
            exit_rx: Mutex::new(Some(exit_rx)),
            token: uuid_v4(),
            options,
            drain_timeout_ms,
            readiness_timeout_ms,
            state: Mutex::new(State {
                public_origin,
                active: None,
                draining: None,
                generation: 0,
                dashboard_seq: 1,
                dashboard_version,
                phase: RestartPhase::Idle,
                scope: None,
                started_at: None,
                last_completed_at: None,
                last_error: None,
                last_core_state: json!({
                    "accounts": [], "profiles": [], "identities": {}, "usage": [], "mascots": [],
                    "queued": 0, "cooldown_ms": 0, "flights": 0
                }),
                closing: false,
                held: Vec::new(),
                drain_waiters: Vec::new(),
                dashboard_build_cell: None,
                core_restart_cell: None,
            }),
            drain_notify: Arc::new(Notify::new()),
        })
    }

    pub fn status(&self) -> RestartStatus {
        let st = self.state.lock().unwrap();
        RestartStatus {
            status: st.phase,
            scope: st.scope,
            generation: st.generation,
            in_flight_old: st.draining.as_ref().map(|s| *s.in_flight.lock().unwrap()).unwrap_or(0),
            held_requests: st.held.len(),
            started_at: st.started_at,
            last_completed_at: st.last_completed_at,
            last_error: st.last_error.clone(),
            dashboard_version: st.dashboard_version.clone(),
        }
    }

    fn status_value(&self) -> Value {
        serde_json::to_value(self.status()).unwrap_or(Value::Null)
    }

    fn wake_held(&self) {
        let waiters: Vec<_> = {
            let mut st = self.state.lock().unwrap();
            std::mem::take(&mut st.held)
        };
        let active = self.state.lock().unwrap().active.clone();
        for waiter in waiters {
            match &active {
                Some(slot) => {
                    let _ = waiter.send(Ok(slot.clone()));
                }
                None => {
                    let _ = waiter.send(Err("Núcleo do proxy indisponível.".to_string()));
                }
            }
        }
    }

    fn fail_held(&self, error: String) {
        let waiters: Vec<_> = {
            let mut st = self.state.lock().unwrap();
            std::mem::take(&mut st.held)
        };
        for waiter in waiters {
            let _ = waiter.send(Err(error.clone()));
        }
    }

    fn decrement_in_flight(&self, slot: &Slot) {
        let mut in_flight = slot.in_flight.lock().unwrap();
        *in_flight = (*in_flight - 1).max(0);
        let zero = *in_flight == 0;
        drop(in_flight);
        if zero {
            let is_draining = self
                .state
                .lock()
                .unwrap()
                .draining
                .as_ref()
                .map(|d| Arc::as_ptr(d) == slot as *const Slot)
                .unwrap_or(false);
            if is_draining {
                let waiters: Vec<_> = {
                    let mut st = self.state.lock().unwrap();
                    std::mem::take(&mut st.drain_waiters)
                };
                for w in waiters {
                    let _ = w.send(());
                }
                self.drain_notify.notify_waiters();
            }
        }
    }

    async fn wait_for_drain(&self, slot: &Arc<Slot>) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_millis(self.drain_timeout_ms.max(1) as u64);
        loop {
            if *slot.in_flight.lock().unwrap() == 0 {
                return;
            }
            if self.state.lock().unwrap().closing {
                return;
            }
            if std::time::Instant::now() >= deadline {
                return;
            }
            let (tx, rx) = tokio::sync::oneshot::channel::<()>();
            {
                let mut st = self.state.lock().unwrap();
                if st.closing {
                    return;
                }
                if *slot.in_flight.lock().unwrap() == 0 {
                    return;
                }
                st.drain_waiters.push(tx);
            }
            let remaining = deadline.saturating_duration_since(std::time::Instant::now());
            let _ = tokio::time::timeout(remaining, rx).await;
        }
    }

    async fn wait_for_active_core(&self, signal: &crate::proxy::signal::AbortSignal) -> Result<Arc<Slot>, String> {
        {
            let st = self.state.lock().unwrap();
            if st.closing {
                return Err("O proxy está encerrando.".to_string());
            }
            if let Some(active) = &st.active {
                return Ok(active.clone());
            }
        }
        if signal.aborted() {
            return Err(crate::proxy::signal::abort_error(signal).message().to_string());
        }
        let (tx, rx) = tokio::sync::oneshot::channel();
        {
            let mut st = self.state.lock().unwrap();
            if st.closing {
                return Err("O proxy está encerrando.".to_string());
            }
            if let Some(active) = &st.active {
                return Ok(active.clone());
            }
            st.held.push(tx);
        }
        tokio::select! {
            biased;
            () = signal.wait_aborted() => Err(crate::proxy::signal::abort_error(signal).message().to_string()),
            result = rx => {
                match result {
                    Ok(Ok(slot)) => Ok(slot),
                    Ok(Err(e)) => Err(e),
                    Err(_) => Err("Núcleo do proxy indisponível.".to_string()),
                }
            }
        }
    }

    async fn launch_core(self: &Arc<Self>, next_gen: i64) -> Result<Arc<Slot>, String> {
        let public_origin = self.state.lock().unwrap().public_origin.clone();
        let core = (self.options.spawn_core)(SpawnContext {
            token: self.token.clone(),
            public_origin,
            generation: next_gen,
        })
        .await?;
        if let Err(e) = wait_for_ready(&core.url, &self.token, self.readiness_timeout_ms).await {
            core.stop().await;
            return Err(e);
        }
        let slot = Arc::new(Slot { core: core.clone(), in_flight: Mutex::new(0), generation: next_gen });
        let this = self.clone();
        let slot2 = slot.clone();
        let exit_tx = self.exit_tx.clone();
        tokio::spawn(async move {
            let _code = core.wait_exited().await;
            if this.state.lock().unwrap().closing {
                return;
            }
            let is_active = this
                .state
                .lock()
                .unwrap()
                .active
                .as_ref()
                .map(|a| Arc::ptr_eq(a, &slot2))
                .unwrap_or(false);
            if is_active {
                this.state.lock().unwrap().active = None;
                eprintln!(
                    "Supervisor: core encerrou inesperadamente (código {}); reiniciando...",
                    _code.map(|c| c.to_string()).unwrap_or_else(|| "desconhecido".to_string())
                );
                let _ = exit_tx.send(slot2);
            }
        });
        Ok(slot)
    }

    fn ensure_exit_driver(self: &Arc<Self>) {
        let rx = self.exit_rx.lock().unwrap().take();
        if let Some(mut rx) = rx {
            let this = self.clone();
            tokio::spawn(async move {
                while let Some(_slot) = rx.recv().await {
                    if this.state.lock().unwrap().closing {
                        break;
                    }
                    this.restart_all(true).await;
                }
            });
        }
    }

    pub async fn start(self: &Arc<Self>, origin: Option<&str>) -> Result<(), String> {
        self.ensure_exit_driver();
        if let Some(o) = origin {
            self.state.lock().unwrap().public_origin = o.to_string();
        }
        let next_gen = {
            let mut st = self.state.lock().unwrap();
            st.generation += 1;
            st.generation
        };
        let slot = self.launch_core(next_gen).await?;
        {
            let mut st = self.state.lock().unwrap();
            st.active = Some(slot);
            st.last_completed_at = Some(now_ms());
        }
        Ok(())
    }

    pub async fn restart_dashboard(self: &Arc<Self>) -> DashboardRestartResult {
        let (cell, owner) = {
            let mut st = self.state.lock().unwrap();
            match &st.dashboard_build_cell {
                Some(cell) => (cell.clone(), false),
                None => {
                    let cell = Arc::new(SharedCell::new());
                    st.dashboard_build_cell = Some(cell.clone());
                    (cell, true)
                }
            }
        };
        if !owner {
            if let Some(result) = cell.wait().await {
                return result;
            }
        }
        let result = match (self.options.build_dashboard)().await {
            Ok(()) => {
                let version = {
                    let mut st = self.state.lock().unwrap();
                    st.dashboard_seq += 1;
                    let v = format!("{}-{}", st.dashboard_seq, now_ms());
                    st.dashboard_version = v.clone();
                    v
                };
                DashboardRestartResult {
                    ok: true,
                    scope: "dashboard",
                    dashboard_version: version,
                    system: json!({"restart": self.status_value()}),
                }
            }
            Err(e) => {
                // idem: soltar o guard antes de status_value()
                let version = self.state.lock().unwrap().dashboard_version.clone();
                DashboardRestartResult {
                    ok: false,
                    scope: "dashboard",
                    dashboard_version: version,
                    system: json!({"restart": self.status_value(), "error": e}),
                }
            }
        };
        cell.set(result.clone());
        self.state.lock().unwrap().dashboard_build_cell = None;
        result
    }

    pub async fn restart_all(self: &Arc<Self>, rebuild: bool) -> CoreRestartResult {
        let (cell, owner) = {
            let mut st = self.state.lock().unwrap();
            match &st.core_restart_cell {
                Some(cell) => (cell.clone(), false),
                None => {
                    let cell = Arc::new(SharedCell::new());
                    st.core_restart_cell = Some(cell.clone());
                    (cell, true)
                }
            }
        };
        if !owner {
            if let Some(result) = cell.wait().await {
                return result;
            }
        }
        let result = self.restart_all_inner(rebuild).await;
        cell.set(result.clone());
        self.state.lock().unwrap().core_restart_cell = None;
        result
    }

    async fn restart_all_inner(self: &Arc<Self>, rebuild: bool) -> CoreRestartResult {
        {
            let mut st = self.state.lock().unwrap();
            st.phase = RestartPhase::Validating;
            st.scope = Some(RestartScope::All);
            st.started_at = Some(now_ms());
            st.last_error = None;
        }
        if rebuild {
            let validate = async {
                match &self.options.validate_core {
                    Some(f) => f().await,
                    None => Ok(()),
                }
            };
            let build = self.restart_dashboard();
            let (validate_result, build_result) = tokio::join!(validate, build);
            let build_failed = if build_result.ok { None } else { Some(true) };
            let build_error = if build_result.ok {
                None
            } else {
                Some(
                    build_result
                        .system
                        .get("error")
                        .and_then(|e| e.as_str())
                        .unwrap_or("Falha ao compilar o dashboard.")
                        .to_string(),
                )
            };
            if let Err(e) = validate_result {
                // o guard precisa cair antes de status_value() (mesmo mutex)
                let error = {
                    let mut st = self.state.lock().unwrap();
                    st.last_error = Some(message_of(&e));
                    st.phase = RestartPhase::Idle;
                    st.scope = None;
                    st.last_error.clone().unwrap()
                };
                return CoreRestartResult {
                    ok: false,
                    scope: "all",
                    error: Some(error),
                    system: json!({"restart": self.status_value()}),
                };
            }
            if build_failed == Some(true) {
                let error = build_error.unwrap_or_else(|| "Falha ao compilar o dashboard.".to_string());
                {
                    let mut st = self.state.lock().unwrap();
                    st.last_error = Some(error.clone());
                    st.phase = RestartPhase::Idle;
                    st.scope = None;
                }
                return CoreRestartResult {
                    ok: false,
                    scope: "all",
                    error: Some(error),
                    system: json!({"restart": self.status_value()}),
                };
            }
        }

        let old = {
            let mut st = self.state.lock().unwrap();
            let old = st.active.take();
            if let Some(old_slot) = &old {
                st.draining = Some(old_slot.clone());
                st.phase = RestartPhase::Draining;
            }
            old
        };
        if let Some(old_slot) = &old {
            self.wait_for_drain(old_slot).await;
        }
        {
            let mut st = self.state.lock().unwrap();
            st.phase = RestartPhase::Restarting;
            st.draining = None;
        }
        if let Some(old_slot) = &old {
            old_slot.core.stop().await;
        }
        if self.state.lock().unwrap().closing {
            {
                let mut st = self.state.lock().unwrap();
                st.phase = RestartPhase::Idle;
                st.scope = None;
            }
            self.fail_held("O proxy está encerrando.".to_string());
            return CoreRestartResult {
                ok: false,
                scope: "all",
                error: Some("O proxy está encerrando.".to_string()),
                system: json!({"restart": self.status_value()}),
            };
        }
        let next_gen = self.state.lock().unwrap().generation + 1;
        match self.launch_core(next_gen).await {
            Ok(slot) => {
                {
                    let mut st = self.state.lock().unwrap();
                    st.generation = slot.generation;
                    st.active = Some(slot);
                    st.phase = RestartPhase::Idle;
                    st.scope = None;
                    st.last_completed_at = Some(now_ms());
                }
                self.wake_held();
                CoreRestartResult {
                    ok: true,
                    scope: "all",
                    error: None,
                    system: json!({"restart": self.status_value()}),
                }
            }
            Err(e) => {
                {
                    let mut st = self.state.lock().unwrap();
                    st.last_error = Some(message_of(&e));
                    st.phase = RestartPhase::Idle;
                    st.scope = None;
                }
                let error = message_of(&e);
                self.fail_held(format!("Falha ao reiniciar o proxy: {error}"));
                CoreRestartResult {
                    ok: false,
                    scope: "all",
                    error: Some(error),
                    system: json!({"restart": self.status_value()}),
                }
            }
        }
    }

    async fn forward(self: &Arc<Self>, slot: &Arc<Slot>, request: &HttpRequest, body: &[u8]) -> Result<HttpResponse, String> {
        let url = format!("{}{}{}", slot.core.url.trim_end_matches('/'), request.path, query_string(request));
        let mut headers = reqwest::header::HeaderMap::new();
        for (key, value) in &request.headers {
            if !HOP_BY_HOP.contains(&key.to_lowercase().as_str()) {
                if let (Ok(name), Ok(val)) = (
                    reqwest::header::HeaderName::from_bytes(key.as_bytes()),
                    reqwest::header::HeaderValue::from_str(value),
                ) {
                    headers.insert(name, val);
                }
            }
        }
        if let Ok(v) = reqwest::header::HeaderValue::from_str(&self.token) {
            headers.insert("x-playground-supervisor-token", v);
        }
        if let Ok(v) = reqwest::header::HeaderValue::from_str(&request.url_origin()) {
            headers.insert("x-playground-public-origin", v);
        }
        {
            let mut in_flight = slot.in_flight.lock().unwrap();
            *in_flight += 1;
        }
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        let mut req = client.request(method_of(&request.method), &url).headers(headers);
        if request.method != "GET" && request.method != "HEAD" {
            req = req.body(body.to_vec());
        }
        let result = req.send().await;
        let response = match result {
            Ok(resp) => resp,
            Err(e) => {
                self.decrement_in_flight(slot);
                return Err(e.to_string());
            }
        };
        let status = resp_status(&response);
        let mut out_headers: Vec<(String, String)> = Vec::new();
        for (k, v) in response.headers().iter() {
            let key = k.as_str().to_lowercase();
            if key == "transfer-encoding" || key == "content-length" {
                continue;
            }
            if let Ok(s) = v.to_str() {
                out_headers.push((key, s.to_string()));
            }
        }
        let on_done: Arc<dyn Fn() + Send + Sync> = {
            let sup = self.clone();
            let slot = slot.clone();
            Arc::new(move || sup.decrement_in_flight(&slot))
        };
        let tracked = track_body_stream(Box::pin(response.bytes_stream().map(|r| r.map(|b| b.to_vec()).map_err(|e| e.to_string()))), on_done);
        Ok(HttpResponse { status, headers: out_headers, body: ResponseBody::Stream(tracked) })
    }

    pub async fn ws_connect(
        self: &Arc<Self>,
        sink: Arc<dyn WsSink>,
        origin: &str,
    ) -> Result<Arc<dyn WsSink>, (i64, String)> {
        let target = {
            let st = self.state.lock().unwrap();
            st.active.clone().or_else(|| st.draining.clone())
        };
        let Some(target) = target else {
            return Err((503, "Núcleo do proxy indisponível.".to_string()));
        };
        let upstream_url = format!("{}/api/ws", target.core.url.replacen("http", "ws", 1));
        let mut request = tokio_tungstenite::tungstenite::client::IntoClientRequest::into_client_request(&upstream_url)
            .map_err(|e| (502, e.to_string()))?;
        request.headers_mut().insert(
            "x-playground-supervisor-token",
            self.token.parse().map_err(|_| (500, "token inválido".to_string()))?,
        );
        request.headers_mut().insert(
            "x-playground-public-origin",
            origin.parse().map_err(|_| (500, "origin inválida".to_string()))?,
        );
        let (ws_stream, _resp) = tokio_tungstenite::connect_async(request)
            .await
            .map_err(|e| (502, e.to_string()))?;
        let (mut write_half, mut read_half) = ws_stream.split();
        let (out_tx, mut out_rx) = tokio::sync::mpsc::unbounded_channel::<String>();
        let sink2 = sink.clone();
        tokio::spawn(async move {
            while let Some(text) = out_rx.recv().await {
                use futures::SinkExt;
                if write_half.send(tokio_tungstenite::tungstenite::Message::Text(text.into())).await.is_err() {
                    break;
                }
            }
        });
        tokio::spawn(async move {
            while let Some(msg) = read_half.next().await {
                match msg {
                    Ok(tokio_tungstenite::tungstenite::Message::Text(text)) => {
                        let _ = sink2.send_text(text.to_string());
                    }
                    Ok(tokio_tungstenite::tungstenite::Message::Binary(bytes)) => {
                        let _ = sink2.send_text(String::from_utf8_lossy(&bytes).into_owned());
                    }
                    Ok(tokio_tungstenite::tungstenite::Message::Close(_)) => {
                        let _ = sink2.close();
                        break;
                    }
                    Err(_) => {
                        let _ = sink2.close();
                        break;
                    }
                    _ => {}
                }
            }
        });
        Ok(Arc::new(ChannelWsSink { tx: out_tx }))
    }

    pub async fn handle_fetch(
        self: &Arc<Self>,
        request: &HttpRequest,
    ) -> Option<HttpResponse> {
        let raw_path = request.path.clone();
        let hostname = request.hostname();
        let origin = request.url_origin();
        let is_backend_alias = raw_path.starts_with("/api/backend/") && raw_path != "/api/backend/info";
        let pathname = if is_backend_alias {
            format!("/dashboard/{}", &raw_path["/api/backend/".len()..])
        } else {
            raw_path.clone()
        };
        let claude = pathname == "/v1/messages";
        let dashboard_asset = request.method == "GET"
            && (pathname == "/" || is_dashboard_asset_path(&pathname));
        let dashboard_request = dashboard_asset || pathname.starts_with("/dashboard/");
        let api_request = raw_path == "/api" || raw_path.starts_with("/api/");

        let origin_header = request.header("origin");
        let origin_allowed = (dashboard_request || api_request)
            && origin_header.as_deref() == Some(origin.as_str());
        if !["127.0.0.1", "localhost"].contains(&hostname.as_str())
            || (origin_header.is_some() && !origin_allowed)
            || request.header("sec-fetch-site").as_deref() == Some("cross-site")
        {
            return Some(json_error(claude, 403, "Use um cliente local."));
        }

        if dashboard_asset {
            let relative = if pathname == "/" { "index.html" } else { pathname.trim_start_matches('/') };
            let file = self.options.dashboard_dir.join(relative);
            if !file.exists() {
                return Some(HttpResponse::new(404, ResponseBody::Empty));
            }
            let data = std::fs::read(&file).unwrap_or_default();
            let mut resp = HttpResponse::new(200, ResponseBody::Bytes(data));
            resp.headers.push((
                "content-type".to_string(),
                crate::http::routes::mime_for_path(&file),
            ));
            resp.headers.push(("content-security-policy".to_string(), CSP.to_string()));
            resp.headers.push(("x-content-type-options".to_string(), "nosniff".to_string()));
            if pathname == "/" {
                resp.headers.push(("cache-control".to_string(), "no-store".to_string()));
            }
            return Some(resp);
        }

        if request.method == "POST" && pathname == "/dashboard/restart" {
            let req_origin = request.header("origin");
            let content_type = request.header("content-type").unwrap_or_default();
            if (req_origin.is_some() && req_origin.as_deref() != Some(origin.as_str()))
                || content_type != "application/json"
            {
                return Some(json_error(false, 403, "Use o dashboard local."));
            }
            let payload: Value = match request.json() {
                Ok(v) if v.is_object() => v,
                _ => return Some(json_error(false, 400, "Pedido de reinício inválido.")),
            };
            let scope = payload.get("scope").and_then(|s| s.as_str()).unwrap_or("");
            let wait = payload.get("wait") == Some(&Value::Bool(true));
            if scope == "dashboard" {
                let result = self.restart_dashboard().await;
                if result.ok {
                    return Some(HttpResponse::json_value(200, &serde_json::to_value(&result).unwrap_or(Value::Null)).no_store());
                }
                let error = result
                    .system
                    .get("error")
                    .and_then(|e| e.as_str())
                    .unwrap_or("Falha ao compilar o dashboard.")
                    .to_string();
                return Some(json_error(false, 500, &error));
            }
            if wait {
                let result = self.restart_all(true).await;
                let status = if result.ok { 200 } else { 409 };
                return Some(HttpResponse::json_value(status, &serde_json::to_value(&result).unwrap_or(Value::Null)).no_store());
            }
            let owned = self.clone();
            tokio::spawn(async move {
                owned.restart_all(true).await;
            });
            return Some(
                HttpResponse::json_value(
                    202,
                    &json!({"ok": true, "accepted": true, "system": {"restart": self.status_value()}}),
                )
                .no_store(),
            );
        }

        if request.method == "GET" && pathname == "/dashboard/state" {
            let target = {
                let st = self.state.lock().unwrap();
                st.active.clone().or_else(|| st.draining.clone())
            };
            if let Some(target) = target {
                if let Ok(response) = self.forward(&target, request, &[]).await {
                    if response.status == 200 {
                        if let ResponseBody::Bytes(bytes) = &response.body {
                            if let Ok(payload) = serde_json::from_slice::<Value>(bytes) {
                                self.state.lock().unwrap().last_core_state = payload.clone();
                                let mut merged = payload.as_object().cloned().unwrap_or_default();
                                merged.insert("system".to_string(), json!({"restart": self.status_value()}));
                                return Some(HttpResponse::json_value(200, &Value::Object(merged)).no_store());
                            }
                        }
                    }
                    return Some(response);
                }
            }
            let cached = self.state.lock().unwrap().last_core_state.clone();
            let mut merged = cached.as_object().cloned().unwrap_or_default();
            merged.insert("system".to_string(), json!({"restart": self.status_value()}));
            return Some(HttpResponse::json_value(200, &Value::Object(merged)).no_store());
        }

        if ["dashboard/accounts", "dashboard/settings", "dashboard/orchestrator", "dashboard/benchmarks", "dashboard/vision"]
            .iter()
            .any(|p| pathname == format!("/{p}"))
            && request.method == "POST"
            && self.state.lock().unwrap().active.is_none()
        {
            return Some(json_error(false, 409, "Reinício do proxy em andamento. Tente novamente em instantes."));
        }

        let immediate_reads = api_request
            || pathname == "/dashboard/logs"
            || pathname == "/dashboard/telemetry"
            || pathname == "/dashboard/resources"
            || pathname == "/dashboard/orchestrator"
            || pathname == "/dashboard/benchmarks"
            || pathname == "/dashboard/vision"
            || pathname == "/dashboard/vision/stream"
            || pathname.starts_with("/dashboard/chats/");
        if request.method == "GET" && immediate_reads {
            let target = {
                let st = self.state.lock().unwrap();
                st.active.clone().or_else(|| st.draining.clone())
            };
            if let Some(target) = target {
                if let Ok(response) = self.forward(&target, request, &[]).await {
                    return Some(response);
                }
            }
        }

        let body_bytes: Vec<u8> = if request.method != "GET" && request.method != "HEAD" {
            request.body.clone()
        } else {
            Vec::new()
        };

        let forward_error = |status: i64, detail: &str| -> HttpResponse {
            if !body_bytes.is_empty() && request.method == "POST" && (claude || pathname == "/v1/chat/completions") {
                let streaming = serde_json::from_slice::<Value>(&body_bytes)
                    .ok()
                    .and_then(|v| v.get("stream").cloned())
                    == Some(Value::Bool(true));
                if streaming {
                    let frame = stream_failure_body(claude, status, detail);
                    let mut resp = HttpResponse::new(status, ResponseBody::Bytes(frame.into_bytes()));
                    resp.headers = crate::proxy::protocol::stream_headers();
                    return resp;
                }
            }
            json_error(claude, status, detail)
        };

        let target = match self.wait_for_active_core(&request.signal).await {
            Ok(slot) => slot,
            Err(e) => {
                if request.signal.aborted() {
                    return Some(json_error(claude, 499, "O cliente cancelou a requisição."));
                }
                return Some(forward_error(503, &e));
            }
        };

        match self.forward(&target, request, &body_bytes).await {
            Ok(response) => {
                if pathname == "/dashboard/settings" && request.method == "POST" && response.status == 200 {
                    if let ResponseBody::Bytes(bytes) = &response.body {
                        if let Ok(result) = serde_json::from_slice::<Value>(bytes) {
                            if result.get("reconnect") == Some(&Value::Bool(true)) {
                                let owned = self.clone();
                                tokio::spawn(async move {
                                    owned.restart_all(false).await;
                                });
                            }
                            return Some(HttpResponse::json_value(200, &result).no_store());
                        }
                    }
                }
                if pathname == "/api/update/apply" && request.method == "POST" && response.status == 200 {
                    if let ResponseBody::Bytes(bytes) = &response.body {
                        if let Ok(result) = serde_json::from_slice::<Value>(bytes) {
                            if result.get("ok") == Some(&Value::Bool(true))
                                && result.get("restartRequired") == Some(&Value::Bool(true))
                            {
                                let owned = self.clone();
                                tokio::spawn(async move {
                                    owned.restart_all(false).await;
                                });
                            }
                            return Some(HttpResponse::json_value(200, &result).no_store());
                        }
                    }
                }
                Some(response)
            }
            Err(e) => {
                if request.signal.aborted() {
                    return Some(json_error(claude, 499, "O cliente cancelou a requisição."));
                }
                Some(forward_error(502, &format!("Falha ao encaminhar para o núcleo do proxy: {e}")))
            }
        }
    }

    pub async fn close(&self) {
        {
            let mut st = self.state.lock().unwrap();
            st.closing = true;
        }
        self.drain_notify.notify_waiters();
        self.fail_held("O proxy está encerrando.".to_string());
        let targets: Vec<Arc<Slot>> = {
            let mut st = self.state.lock().unwrap();
            let mut v = Vec::new();
            if let Some(active) = st.active.take() {
                v.push(active);
            }
            if let Some(draining) = st.draining.take() {
                v.push(draining);
            }
            v
        };
        for slot in targets {
            slot.core.stop().await;
        }
    }
}

struct ChannelWsSink {
    tx: tokio::sync::mpsc::UnboundedSender<String>,
}

impl WsSink for ChannelWsSink {
    fn send_text(&self, text: String) -> Result<(), String> {
        self.tx.send(text).map_err(|e| e.to_string())
    }
    fn close(&self) -> Result<(), String> {
        Ok(())
    }
}

fn is_dashboard_asset_path(pathname: &str) -> bool {
    // /^\/assets\/[\w.-]+$/
    let Some(rest) = pathname.strip_prefix("/assets/") else { return false };
    !rest.is_empty()
        && !rest.contains('/')
        && rest.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'.' || b == b'-')
}

fn query_string(request: &HttpRequest) -> String {
    if request.query.is_empty() {
        return url_query_part(&request.url);
    }
    let qs: Vec<String> = request.query.iter().map(|(k, v)| format!("{k}={v}")).collect();
    format!("?{}", qs.join("&"))
}

fn url_query_part(url: &str) -> String {
    match url.find('?') {
        Some(idx) => url[idx..].to_string(),
        None => String::new(),
    }
}

fn method_of(method: &str) -> reqwest::Method {
    match method {
        "GET" => reqwest::Method::GET,
        "POST" => reqwest::Method::POST,
        "PUT" => reqwest::Method::PUT,
        "DELETE" => reqwest::Method::DELETE,
        "PATCH" => reqwest::Method::PATCH,
        "HEAD" => reqwest::Method::HEAD,
        "OPTIONS" => reqwest::Method::OPTIONS,
        other => reqwest::Method::from_bytes(other.as_bytes()).unwrap_or(reqwest::Method::GET),
    }
}

fn resp_status(resp: &reqwest::Response) -> i64 {
    resp.status().as_u16() as i64
}

fn uuid_v4() -> String {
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

#[allow(dead_code)]
fn _unused(_: Map<String, Value>) {}
