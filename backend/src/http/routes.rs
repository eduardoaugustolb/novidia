//! Roteamento HTTP — port de `handleHttpRequest` em `backend/http.ts`.

use super::actions::{
    handle_accounts_action, handle_benchmarks_action, handle_orchestrator_action, handle_telemetry_post,
    handle_vision_action,
};
use super::orchestrated::{run_orchestrated_attempt, AttemptMeta};
use super::proxy::{fast_failover_policy, is_client_rejection, ProxyCore};
use crate::proxy::orchestrator::PlanContext;
use crate::telemetry::TelemetryRun;
use crate::http::types::{HttpRequest, HttpResponse, ResponseBody};
use crate::models::{adapter, is_orchestrator_model, resolve_supports_vision, select_requested_model, AnyModel, ModelId, DEFAULT_MODEL};
use crate::proxy::config::TransportMode;
use crate::proxy::errors::{classify, UpstreamError};
use crate::proxy::generation::GenSink;
use crate::proxy::live_chats::LiveChatStreamEvent;
use crate::proxy::protocol::{
    claude_message, claude_request, error_frame, error_response_body, object, openai_request, stream_headers,
    ClaudeStream,
};
use crate::proxy::signal::AbortSignal;
use crate::telemetry::estimate_tokens;
use futures::StreamExt;
use serde_json::{json, Map, Value};
use std::sync::{Arc, Mutex};
use tokio::sync::mpsc;

fn err_resp(claude: bool, status: i64, message: &str) -> HttpResponse {
    let (code, body) = error_response_body(claude, status, message);
    HttpResponse::json_value(code, &body)
}

fn has_valid_post_origin(request: &HttpRequest, public_origin: &str) -> bool {
    match request.header("origin") {
        None => true,
        Some(o) => o == public_origin,
    }
}

fn is_json_content_type(request: &HttpRequest) -> bool {
    request.header("content-type").as_deref() == Some("application/json")
}

struct StreamWriter {
    tx: mpsc::UnboundedSender<Result<Vec<u8>, String>>,
    closed: std::sync::atomic::AtomicBool,
}

impl StreamWriter {
    fn new(tx: mpsc::UnboundedSender<Result<Vec<u8>, String>>) -> Self {
        StreamWriter { tx, closed: std::sync::atomic::AtomicBool::new(false) }
    }
    fn write(&self, text: &str) -> bool {
        if self.closed.load(std::sync::atomic::Ordering::SeqCst) {
            return false;
        }
        match self.tx.send(Ok(text.as_bytes().to_vec())) {
            Ok(()) => true,
            Err(_) => {
                self.closed.store(true, std::sync::atomic::Ordering::SeqCst);
                false
            }
        }
    }
    fn close(&self) {
        self.closed.store(true, std::sync::atomic::Ordering::SeqCst);
    }
    fn is_closed(&self) -> bool {
        self.tx.is_closed() || self.closed.load(std::sync::atomic::Ordering::SeqCst)
    }
}

fn stream_from_rx(rx: mpsc::UnboundedReceiver<Result<Vec<u8>, String>>) -> crate::http::types::ByteStream {
    Box::pin(futures::stream::unfold(rx, |mut rx| async move {
        match rx.recv().await {
            Some(item) => Some((item, rx)),
            None => None,
        }
    }))
}

pub async fn handle_http_request(proxy: &Arc<ProxyCore>, request: &HttpRequest) -> Option<HttpResponse> {
    let raw_path = request.path.clone();
    let hostname = request.hostname();
    let origin = request.url_origin();
    let claude = raw_path == "/v1/messages";
    let supervisor_token = &proxy.supervisor_token;
    if !supervisor_token.is_empty()
        && request.header("x-playground-supervisor-token").as_deref() != Some(supervisor_token.as_str())
    {
        return Some(err_resp(claude, 403, "Acesso interno restrito ao supervisor."));
    }
    if !supervisor_token.is_empty() && request.method == "GET" && raw_path == "/_internal/ready" {
        return Some(
            HttpResponse::json_value(200, &json!({"ok": true, "pid": std::process::id()})).no_store(),
        );
    }
    let public_origin = if !supervisor_token.is_empty() {
        request
            .header("x-playground-public-origin")
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| origin.clone())
    } else {
        origin.clone()
    };
    let is_backend_alias = raw_path.starts_with("/api/backend/") && raw_path != "/api/backend/info";
    let pathname = if is_backend_alias {
        format!("/dashboard/{}", &raw_path["/api/backend/".len()..])
    } else {
        raw_path.clone()
    };
    let dashboard = proxy.dashboard.clone();
    let dashboard_asset = dashboard.is_some()
        && request.method == "GET"
        && (pathname == "/" || is_dashboard_asset_path(&pathname));
    let dashboard_request = dashboard_asset || pathname.starts_with("/dashboard/");
    let api_request = raw_path == "/api" || raw_path.starts_with("/api/");
    let origin_header = request.header("origin");
    let origin_allowed = ((dashboard.is_some() && dashboard_request) || api_request)
        && origin_header.as_deref() == Some(public_origin.as_str());
    if !["127.0.0.1", "localhost"].contains(&hostname.as_str())
        || (origin_header.is_some() && !origin_allowed)
        || request.header("sec-fetch-site").as_deref() == Some("cross-site")
    {
        return Some(err_resp(claude, 403, "Use um cliente local."));
    }

    if raw_path == "/api/ws" {
        return Some(err_resp(false, 426, "Upgrade WebSocket disponível apenas no servidor ativo."));
    }

    if api_request && !is_backend_alias {
        if let Some(hub) = proxy.backend_hub() {
            if let Some(response) = hub.handle_request(request).await {
                return Some(response);
            }
        }
        return Some(err_resp(false, 404, "Endpoint desconhecido."));
    }

    if dashboard.is_some() && dashboard_asset {
        let dir = dashboard.as_ref().unwrap().directory();
        let relative = if pathname == "/" { "index.html" } else { pathname.trim_start_matches('/') };
        let file = dir.join(relative);
        if !file.exists() {
            return Some(HttpResponse::new(404, ResponseBody::Empty));
        }
        let data = std::fs::read(&file).unwrap_or_default();
        let mut resp = HttpResponse::new(200, ResponseBody::Bytes(data));
        // Sem content-type + nosniff o navegador não renderiza o painel
        // (mostra o fonte como texto). O Bun.file do TS deduzia pela extensão.
        resp.headers.push(("content-type".to_string(), mime_for_path(&file)));
        resp.headers.push((
            "content-security-policy".to_string(),
            "default-src 'self'; style-src 'self'; img-src 'self' data:; base-uri 'none'; frame-ancestors 'none'".to_string(),
        ));
        resp.headers.push(("x-content-type-options".to_string(), "nosniff".to_string()));
        return Some(resp);
    }

    if dashboard.is_some() && request.method == "GET" && pathname == "/dashboard/state" {
        return Some(HttpResponse::json_value(200, &proxy.state_snapshot()).no_store());
    }

    if dashboard.is_some() && request.method == "GET" {
        if let Some(chat_id) = chat_stream_id(&pathname) {
            return Some(handle_chat_stream(proxy, &chat_id, request).await);
        }
        if let Some(chat_id) = chat_id_of(&pathname) {
            let chat = proxy.live_chats.as_ref().and_then(|s| s.get(&chat_id));
            return Some(match chat {
                Some(chat) => HttpResponse::json_value(200, &serde_json::to_value(&chat).unwrap_or(Value::Null)).no_store(),
                None => err_resp(false, 404, "Conversa não encontrada ou expirada."),
            });
        }
    }

    if dashboard.is_some() && request.method == "POST" && pathname == "/dashboard/settings" {
        if !has_valid_post_origin(request, &public_origin) || !is_json_content_type(request) {
            return Some(err_resp(false, 403, "Use o dashboard local."));
        }
        let input = match request.json().ok().and_then(|v| object(&v, "settings").ok()) {
            Some(v) => v,
            None => {
                // object() lança quando não é objeto; JSON inválido também cai aqui
                return Some(err_resp(false, 400, "Configuração inválida."));
            }
        };
        let state = dashboard.as_ref().map(|d| d.state());
        let proxy2 = proxy.clone();
        let proxy3 = proxy.clone();
        let resp = proxy.settings.save(
            &Value::Object(input),
            state.as_deref(),
            &move |changes| proxy2.apply_settings_map(changes),
            &move || {
                if let Some(hub) = proxy3.backend_hub() {
                    hub.schedule_snapshot_push();
                }
            },
        );
        return Some(resp);
    }

    if dashboard.is_some() && request.method == "GET" && pathname == "/dashboard/logs" {
        let logs = proxy.logs.lock().unwrap().clone();
        return Some(HttpResponse::json_value(200, &json!({"logs": serde_json::to_value(&logs).unwrap_or(Value::Null)})).no_store());
    }

    if dashboard.is_some() && request.method == "GET" && pathname == "/dashboard/resources" {
        let snapshot = proxy.resources.lock().unwrap().clone().map(|r| serde_json::to_value(r.snapshot()).unwrap_or(Value::Null)).unwrap_or(Value::Null);
        return Some(HttpResponse::json_value(200, &snapshot).no_store());
    }

    if dashboard.is_some() && request.method == "GET" && pathname == "/dashboard/benchmarks" {
        let limit_raw = request.query_param("limit").and_then(|v| v.parse::<f64>().ok()).unwrap_or(500.0);
        let limit = if limit_raw.fract() == 0.0 && limit_raw > 0.0 {
            (limit_raw as i64).min(2000)
        } else {
            500
        };
        let filter = crate::proxy::benchmarks::BenchmarkFilter {
            model: request.query_param("model").filter(|s| !s.trim().is_empty()),
            transport: request.query_param("transport").filter(|s| !s.trim().is_empty()),
            account: request.query_param("account").filter(|s| !s.trim().is_empty()),
            source: request.query_param("source").filter(|s| !s.trim().is_empty()),
            page_mode: request.query_param("page_mode").filter(|s| !s.trim().is_empty()),
        };
        let rows = dashboard.as_ref().map(|d| d.state().timings(limit)).unwrap_or_default();
        let mut snapshot = serde_json::to_value(crate::proxy::benchmarks::build_benchmark_snapshot(&rows, &filter)).unwrap_or(Value::Null);
        if let Some(obj) = snapshot.as_object_mut() {
            obj.insert("benchmark_running".to_string(), json!(*proxy.benchmark_running.lock().unwrap()));
        }
        return Some(HttpResponse::json_value(200, &snapshot).no_store());
    }

    if dashboard.is_some() && request.method == "POST" && pathname == "/dashboard/benchmarks" {
        if !has_valid_post_origin(request, &public_origin) || !is_json_content_type(request) {
            return Some(err_resp(false, 403, "Use o dashboard local."));
        }
        let input = match parse_object(request, "benchmarks") {
            Some(v) => v,
            None => return Some(err_resp(false, 400, "Ação inválida.")),
        };
        return Some(handle_benchmarks_action(proxy, &input).await);
    }

    if dashboard.is_some() && request.method == "GET" && pathname == "/dashboard/orchestrator" {
        return Some(HttpResponse::json_value(200, &orchestrator_snapshot_of(proxy)).no_store());
    }

    if dashboard.is_some() && request.method == "POST" && pathname == "/dashboard/orchestrator" {
        if !has_valid_post_origin(request, &public_origin) || !is_json_content_type(request) {
            return Some(err_resp(false, 403, "Use o dashboard local."));
        }
        let input = match parse_object(request, "orchestrator") {
            Some(v) => v,
            None => return Some(err_resp(false, 400, "Ação inválida.")),
        };
        return Some(handle_orchestrator_action(proxy, &input).await);
    }

    if dashboard.is_some() && request.method == "GET" && pathname == "/dashboard/vision" {
        return Some(HttpResponse::json_value(200, &serde_json::to_value(proxy.vision.snapshot()).unwrap_or(Value::Null)).no_store());
    }

    if dashboard.is_some() && request.method == "GET" && pathname == "/dashboard/vision/stream" {
        return Some(handle_vision_stream(proxy, request));
    }

    if dashboard.is_some() && request.method == "POST" && pathname == "/dashboard/vision" {
        if !has_valid_post_origin(request, &public_origin) || !is_json_content_type(request) {
            return Some(err_resp(false, 403, "Use o dashboard local."));
        }
        let input = match parse_object(request, "vision") {
            Some(v) => v,
            None => return Some(err_resp(false, 400, "Ação inválida.")),
        };
        return Some(handle_vision_action(proxy, &input).await);
    }

    if dashboard.is_some() && request.method == "POST" && pathname == "/dashboard/resources" {
        if !has_valid_post_origin(request, &public_origin) || !is_json_content_type(request) {
            return Some(err_resp(false, 403, "Use o dashboard local."));
        }
        let input = match parse_object(request, "request") {
            Some(v) => v,
            None => return Some(err_resp(false, 400, "Ação inválida.")),
        };
        if input.get("action").and_then(|a| a.as_str()) != Some("reset_peaks") {
            return Some(err_resp(false, 400, "Ação inválida."));
        }
        if let Some(resources) = proxy.resources.lock().unwrap().clone() {
            resources.reset_peaks();
        }
        if let Some(hub) = proxy.backend_hub() {
            hub.schedule_snapshot_push();
        }
        let mut out = Map::new();
        out.insert("ok".to_string(), json!(true));
        if let Some(resources) = proxy.resources.lock().unwrap().clone() {
            if let Some(snap) = serde_json::to_value(resources.snapshot()).ok().and_then(|v| v.as_object().cloned()) {
                for (k, v) in snap {
                    out.insert(k, v);
                }
            }
        }
        return Some(HttpResponse::json_value(200, &Value::Object(out)).no_store());
    }

    if dashboard.is_some() && request.method == "GET" && pathname == "/dashboard/telemetry" {
        let body = proxy
            .dashboard
            .as_ref()
            .map(|d| d.state().telemetry())
            .unwrap_or_else(|| json!({"totals": {}, "models": [], "daily": [], "items": [], "runs": [], "events": []}));
        return Some(HttpResponse::json_value(200, &body).no_store());
    }

    if dashboard.is_some() && request.method == "POST" && pathname == "/dashboard/telemetry" {
        if !is_json_content_type(request) {
            return Some(err_resp(false, 403, "Use o dashboard local."));
        }
        let body = match parse_object(request, "telemetry") {
            Some(v) => v,
            None => return Some(err_resp(false, 400, "Relato de telemetria inválido.")),
        };
        return Some(handle_telemetry_post(proxy, &body));
    }

    if dashboard.is_some() && request.method == "POST" && pathname == "/dashboard/accounts" {
        if !has_valid_post_origin(request, &public_origin) || !is_json_content_type(request) {
            return Some(err_resp(false, 403, "Use o dashboard local."));
        }
        let input = match parse_object(request, "request") {
            Some(v) => v,
            None => return Some(err_resp(false, 400, "Ação inválida.")),
        };
        return Some(handle_accounts_action(proxy.clone(), &input).await);
    }

    if request.method == "GET" && pathname == "/v1/accounts" {
        return Some(HttpResponse::json_value(200, &proxy.pool_status()).no_store());
    }

    if request.method == "GET" && (pathname == "/v1/models" || pathname == "/api.json") {
        return Some(handle_models(proxy, &pathname, &public_origin).await);
    }

    if request.method != "POST" || (!claude && pathname != "/v1/chat/completions") {
        return Some(err_resp(claude, 404, "Endpoint desconhecido."));
    }

    Some(handle_chat_completion(proxy, request, claude, &public_origin).await)
}

fn orchestrator_snapshot_of(proxy: &ProxyCore) -> Value {
    serde_json::to_value(proxy.orchestrator.snapshot(
        &proxy.available_models_list(),
        &|m| proxy.gate.has_available_slot(crate::models::AnyModel::Playground(m)),
        *proxy.benchmark_running.lock().unwrap(),
        chrono::Utc::now().timestamp_millis(),
    ))
    .unwrap_or(Value::Null)
}

fn parse_object(request: &HttpRequest, field: &str) -> Option<Value> {
    let parsed = request.json().ok()?;
    object(&parsed, field).ok().map(Value::Object)
}

/// MIME pela extensão do arquivo servido (equivalente ao `Bun.file` do TS).
pub(crate) fn mime_for_path(path: &std::path::Path) -> String {
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    match ext.as_str() {
        "html" | "htm" => "text/html; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "json" => "application/json",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "svg" => "image/svg+xml",
        "ico" => "image/x-icon",
        "webp" => "image/webp",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "txt" => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
    .to_string()
}

fn is_dashboard_asset_path(pathname: &str) -> bool {
    let Some(rest) = pathname.strip_prefix("/assets/") else { return false };
    !rest.is_empty()
        && !rest.contains('/')
        && rest.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'.' || b == b'-')
}

fn chat_stream_id(pathname: &str) -> Option<String> {
    let rest = pathname.strip_prefix("/dashboard/chats/")?;
    let id = rest.strip_suffix("/stream")?;
    if id.is_empty() || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-') {
        return None;
    }
    Some(id.to_string())
}

fn chat_id_of(pathname: &str) -> Option<String> {
    let rest = pathname.strip_prefix("/dashboard/chats/")?;
    if rest.is_empty() || rest.contains('/') {
        return None;
    }
    if !rest.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-') {
        return None;
    }
    Some(rest.to_string())
}

async fn handle_chat_stream(proxy: &Arc<ProxyCore>, chat_id: &str, request: &HttpRequest) -> HttpResponse {
    let (tx, rx) = mpsc::unbounded_channel::<Result<Vec<u8>, String>>();
    let writer = Arc::new(StreamWriter::new(tx));
    let Some(store) = proxy.live_chats.clone() else {
        return err_resp(false, 404, "Conversa não encontrada ou expirada.");
    };
    let (event_tx, mut event_rx) = mpsc::unbounded_channel::<LiveChatStreamEvent>();
    let event_tx2 = event_tx.clone();
    let subscribed = store.subscribe(
        chat_id,
        Box::new(move |event| {
            let _ = event_tx2.send(event);
        }),
    );
    let Some((snapshot, sub_id)) = subscribed else {
        return err_resp(false, 404, "Conversa não encontrada ou expirada.");
    };
    let writer2 = writer.clone();
    let signal = request.signal.clone();
    let store2 = store.clone();
    let chat_id_owned = chat_id.to_string();
    tokio::spawn(async move {
        writer2.write(&format!("event: snapshot\ndata: {}\n\n", serde_json::to_string(&snapshot).unwrap_or_default()));
        if snapshot.status != crate::proxy::live_chats::LiveChatStatus::Running {
            writer2.close();
            store2.unsubscribe(&chat_id_owned, sub_id);
            return;
        }
        let mut heartbeat = tokio::time::interval(std::time::Duration::from_secs(15));
        heartbeat.tick().await;
        loop {
            tokio::select! {
                biased;
                () = signal.wait_aborted() => break,
                event = event_rx.recv() => {
                    match event {
                        Some(event) => {
                            let text = format!("event: {}\ndata: {}\n\n", event_type_name(&event), event.to_json());
                            if !writer2.write(&text) {
                                break;
                            }
                            if matches!(event, LiveChatStreamEvent::Done { .. }) {
                                break;
                            }
                        }
                        None => break,
                    }
                }
                _ = heartbeat.tick() => {
                    if !writer2.write(": ping\n\n") {
                        break;
                    }
                }
            }
        }
        writer2.close();
        store2.unsubscribe(&chat_id_owned, sub_id);
    });
    HttpResponse::stream(200, stream_from_rx(rx), stream_headers())
}

fn event_type_name(event: &LiveChatStreamEvent) -> &'static str {
    match event {
        LiveChatStreamEvent::Delta(_) => "delta",
        LiveChatStreamEvent::Reset { .. } => "reset",
        LiveChatStreamEvent::Done { .. } => "done",
    }
}

fn handle_vision_stream(proxy: &Arc<ProxyCore>, request: &HttpRequest) -> HttpResponse {
    let (tx, rx) = mpsc::unbounded_channel::<Result<Vec<u8>, String>>();
    let writer = Arc::new(StreamWriter::new(tx));
    let writer2 = writer.clone();
    let signal = request.signal.clone();
    let vision = proxy.vision.clone();
    let sub_id_holder: Arc<Mutex<Option<u64>>> = Arc::new(Mutex::new(None));
    let vision2 = vision.clone();
    let sub_id_holder2 = sub_id_holder.clone();
    let emit = move |snap: crate::proxy::vision::VisionSnapshot| {
        let text = format!("event: snapshot\ndata: {}\n\n", serde_json::to_string(&snap).unwrap_or_default());
        writer2.write(&text);
    };
    emit(vision.snapshot());
    let id = vision.subscribe(Box::new(emit));
    *sub_id_holder2.lock().unwrap() = Some(id);
    tokio::spawn(async move {
        let _ = &vision2;
        signal.wait_aborted().await;
        if let Some(id) = sub_id_holder.lock().unwrap().take() {
            vision.unsubscribe(id);
        }
        writer.close();
    });
    HttpResponse::stream(200, stream_from_rx(rx), stream_headers())
}

async fn handle_models(proxy: &Arc<ProxyCore>, pathname: &str, public_origin: &str) -> HttpResponse {
    let both = proxy.settings.transport_mode() == TransportMode::Both;
    let catalog_models: Vec<ModelId> = ModelId::all()
        .into_iter()
        .filter(|id| both || proxy.model_available(crate::models::AnyModel::Playground(*id)))
        .collect();
    let mut concrete: Vec<Value> = Vec::new();
    for model in &catalog_models {
        let meta = proxy.lookup_model_metadata(*model, false).await;
        let supports = resolve_supports_vision(model.as_str(), meta.supports_vision);
        let mut entry = Map::new();
        entry.insert("id".to_string(), json!(model.as_str()));
        entry.insert("object".to_string(), json!("model"));
        entry.insert("owned_by".to_string(), json!(model.as_str().split('/').next().unwrap_or("")));
        entry.insert("created".to_string(), json!(0));
        if let Some(ctx_len) = meta.context_length {
            entry.insert("context_length".to_string(), json!(ctx_len));
        }
        if let Some(p) = &meta.parameters {
            entry.insert("parameters".to_string(), json!(p));
        }
        if let Some(mods) = &meta.input_modalities {
            entry.insert("input_modalities".to_string(), json!(mods));
        }
        if let Some(mods) = &meta.output_modalities {
            entry.insert("output_modalities".to_string(), json!(mods));
        }
        if let Some(sv) = supports {
            entry.insert("supports_vision".to_string(), json!(sv));
        }
        entry.insert(
            "vision_policy".to_string(),
            json!(proxy.vision.get_model_policy(*model).as_str()),
        );
        entry.insert(
            "vision_effective".to_string(),
            json!(if proxy.vision.needs_bridge(*model, supports) { "bridge" } else { "native" }),
        );
        concrete.push(Value::Object(entry));
    }
    let orch_models: Vec<ModelId> = proxy
        .orchestrator
        .get_config()
        .models
        .into_iter()
        .filter(|m| proxy.model_available(crate::models::AnyModel::Playground(*m)))
        .collect();
    let orch_lengths: Vec<i64> = concrete
        .iter()
        .filter(|item| orch_models.iter().any(|m| item.get("id").and_then(|v| v.as_str()) == Some(m.as_str())))
        .filter_map(|item| item.get("context_length").and_then(|v| v.as_i64()).filter(|n| *n > 0))
        .collect();
    let orch_context_length: Option<i64> = if !orch_models.is_empty() && orch_lengths.len() == orch_models.len() {
        orch_lengths.iter().min().copied()
    } else {
        None
    };
    let mut data = concrete.clone();
    if !orch_models.is_empty() {
        let mut orch_entry = Map::new();
        orch_entry.insert("id".to_string(), json!(crate::models::ORCHESTRATOR_MODEL));
        orch_entry.insert("object".to_string(), json!("model"));
        orch_entry.insert("owned_by".to_string(), json!("nvidia-playground"));
        orch_entry.insert("created".to_string(), json!(0));
        if let Some(ctx_len) = orch_context_length {
            orch_entry.insert("context_length".to_string(), json!(ctx_len));
        }
        orch_entry.insert("orchestrator".to_string(), json!(true));
        orch_entry.insert(
            "models".to_string(),
            Value::Array(orch_models.iter().map(|m| json!(m.as_str())).collect()),
        );
        data.push(Value::Object(orch_entry));
    }
    if pathname == "/v1/models" {
        return HttpResponse::json_value(200, &json!({"object": "list", "data": data}));
    }
    if data.iter().any(|m| m.get("context_length").map(|v| v.is_null()).unwrap_or(true)) {
        return err_resp(false, 503, "A janela de contexto de um ou mais modelos está indisponível na NVIDIA. Tente novamente em instantes.");
    }
    let id = "nvidia-playground";
    let mut models_map = Map::new();
    for model in &data {
        let mid = model.get("id").and_then(|v| v.as_str()).unwrap_or("").to_string();
        models_map.insert(
            mid.clone(),
            json!({
                "id": mid,
                "limit": {"context": model.get("context_length").cloned().unwrap_or(Value::Null)},
                "tool_call": true,
                "reasoning": true
            }),
        );
    }
    HttpResponse::json_value(
        200,
        &json!({
            id: {
                "id": id,
                "name": "NVIDIA Playground",
                "api": format!("{public_origin}/v1"),
                "type": "openai",
                "models": Value::Object(models_map)
            }
        }),
    )
}

fn generation_error(claude: bool, streaming: bool, status: i64, message: &str, headers: Option<Vec<(String, String)>>) -> HttpResponse {
    if streaming {
        let frame = crate::proxy::protocol::error_frame(claude, status, message);
        let mut resp = HttpResponse::stream(200, Box::pin(futures::stream::once(async move { Ok(frame.into_bytes()) })), stream_headers());
        resp.status = status;
        if let Some(h) = headers {
            resp.headers.extend(h);
        }
        resp
    } else {
        let (code, body) = error_response_body(claude, status, message);
        let mut resp = HttpResponse::json_value(code, &body);
        if let Some(h) = headers {
            resp.headers.extend(h);
        }
        resp
    }
}

fn failure_headers_of(error: &UpstreamError, proxy: &ProxyCore) -> Option<Vec<(String, String)>> {
    crate::proxy::protocol::failure_headers(error, &|| proxy.gate.retry_after())
}

async fn handle_chat_completion(proxy: &Arc<ProxyCore>, request: &HttpRequest, claude: bool, public_origin: &str) -> HttpResponse {
    let _ = public_origin;
    let mut streaming = false;
    let (mut input, requested) = match parse_chat_input(request, claude, &mut streaming) {
        Ok(pair) => pair,
        Err((status, message)) => {
            return generation_error(claude, streaming, status, &message, None);
        }
    };
    let requested_model_str = input.get("model").and_then(|m| m.as_str()).unwrap_or("").to_string();
    streaming = input.get("stream") == Some(&Value::Bool(true));

    // telemetria de execuções fechadas por resultados de ferramenta
    record_tool_results(proxy, &input);

    if proxy.sources.lock().unwrap().len() == proxy.removed.lock().unwrap().len() {
        return generation_error(claude, streaming, 503, "Adicione uma conta para gerar respostas.", None);
    }

    if is_orchestrator_model(&requested_model_str) {
        return handle_orchestrator_completion(proxy, request, claude, input, streaming).await;
    }

    let model = match crate::models::ModelId::from_id(&requested_model_str) {
        Some(m) => m,
        None => return generation_error(claude, streaming, 400, "Modelo inválido.", None),
    };
    let payload = match proxy.prepare_model_payload(&input, model) {
        Ok(p) => p,
        Err(e) => {
            let status = e.status();
            return generation_error(claude, streaming, status, e.message(), None);
        }
    };
    if !proxy.model_available(crate::models::AnyModel::Playground(model)) {
        let message = if proxy.settings.transport_mode() == TransportMode::Both {
            "Nenhuma conexão configurada oferece este modelo."
        } else {
            "A origem selecionada não oferece este modelo."
        };
        return generation_error(claude, streaming, 503, message, None);
    }

    if !streaming {
        match execute_direct(proxy, model, payload, &request.signal).await {
            Ok(result) => {
                if claude {
                    match claude_message(&result, model, || uuid_string()) {
                        Ok(msg) => HttpResponse::json_value(200, &msg),
                        Err(e) => generation_error(claude, false, 502, &e, None),
                    }
                } else {
                    HttpResponse::json_value(200, &result)
                }
            }
            Err(e) => {
                if request.signal.aborted() {
                    generation_error(claude, false, 499, "O cliente cancelou a requisição.", None)
                } else if e.status() == 429 && e.header("retry-after").is_some() && is_busy_message(e.message()) {
                    generation_error(claude, false, 429, e.message(), Some(vec![("retry-after".to_string(), e.header("retry-after").unwrap_or_default())]))
                } else {
                    let first = e.message().split('\n').next().unwrap_or("").to_string();
                    generation_error(claude, false, e.status(), &first, failure_headers_of(&e, proxy))
                }
            }
        }
    } else {
        handle_direct_stream(proxy, model, payload, request, claude)
    }
}

fn is_busy_message(message: &str) -> bool {
    message.contains("fila cheia")
        || message.contains("tempo da fila")
        || message.contains("estão em cooldown")
}

fn parse_chat_input(
    request: &HttpRequest,
    claude: bool,
    streaming: &mut bool,
) -> Result<(Value, String), (i64, String)> {
    let parsed: Value = match request.json() {
        Ok(v) => v,
        Err(_) => return Err((400, "JSON inválido.".to_string())),
    };
    let input_obj = match object(&parsed, "request") {
        Ok(m) => m,
        Err(e) => return Err((400, e)),
    };
    let mut input = Value::Object(input_obj);
    *streaming = input.get("stream") == Some(&Value::Bool(true));
    let requested = match select_requested_model(input.get("model").and_then(|m| m.as_str())) {
        Ok(m) => m.to_string(),
        Err(e) => return Err((400, e)),
    };
    let messages_ok = input.get("messages").and_then(|m| m.as_array()).map(|a| !a.is_empty()).unwrap_or(false);
    if !messages_ok {
        return Err((400, "messages deve ser uma lista não vazia.".to_string()));
    }
    if let Some(stream_value) = input.get("stream") {
        if !stream_value.is_boolean() {
            return Err((400, "stream deve ser um booleano.".to_string()));
        }
    }
    input = if claude {
        claude_request(&input).map_err(|e| (400, e))?
    } else {
        crate::proxy::protocol::openai_request(&input).map_err(|e| (400, e))?
    };
    if let Some(obj) = input.as_object_mut() {
        obj.insert("model".to_string(), json!(requested.clone()));
        if !obj.contains_key("stream") {
            obj.insert("stream".to_string(), json!(false));
        }
    }
    Ok((input, requested))
}

fn record_tool_results(proxy: &ProxyCore, input: &Value) {
    let Some(dashboard) = &proxy.dashboard else { return };
    let state = dashboard.state();
    let Some(messages) = input.get("messages").and_then(|m| m.as_array()) else { return };
    for message in messages {
        if message.get("role").and_then(|r| r.as_str()) != Some("tool") {
            continue;
        }
        let Some(id) = message.get("tool_call_id").and_then(|v| v.as_str()) else { continue };
        let pending = proxy.pending_calls.lock().unwrap().remove(id);
        let Some(pending) = pending else { continue };
        let content = message.get("content").cloned().unwrap_or(Value::Null);
        let run = TelemetryRun {
            at: None,
            model: pending.model.as_str().to_string(),
            account: Some(pending.account.clone()),
            kind: pending.kind,
            name: pending.name.clone(),
            duration_ms: chrono::Utc::now().timestamp_millis() - pending.at,
            tokens: estimate_tokens(&content),
            source: "observado".to_string(),
            calls: Some(0),
        };
        state.record_run(&run);
    }
}

fn route_scope(proxy: &ProxyCore) -> String {
    match proxy.settings.transport_mode() {
        TransportMode::Both => format!("both:{}", proxy.settings.transport_order().as_str()),
        other => other.as_str().to_string(),
    }
}

async fn acquire_flight_for(
    proxy: &Arc<ProxyCore>,
    model: ModelId,
    payload: &Value,
    signal: &AbortSignal,
) -> Result<(Arc<crate::proxy::flights::Flight>, String), UpstreamError> {
    let route = route_scope(proxy);
    let key = proxy.flights.key_scoped(model, payload, &route);
    if let Some(flight) = proxy.flights.find(&key) {
        return Ok((flight, key));
    }
    let start_wait = chrono::Utc::now().timestamp_millis();
    let lease = proxy
        .gate
        .enter(crate::models::AnyModel::Playground(model), signal)
        .await
        .map_err(|e| match e {
            crate::proxy::gate::GateEnterError::Upstream(u) => u,
            crate::proxy::gate::GateEnterError::Busy(b) => {
                UpstreamError::new(429, b.message().to_string()).with_header("retry-after", b.retry_after_secs.to_string())
            }
        })?;
    let queue_ms = chrono::Utc::now().timestamp_millis() - start_wait;
    if let Some(raced) = proxy.flights.get(&key) {
        lease.release();
        return Ok((raced, key));
    }
    let flight = proxy.flights.create(key.clone(), lease, model, payload.clone(), Some(queue_ms));
    Ok((flight, key))
}

async fn execute_direct(
    proxy: &Arc<ProxyCore>,
    model: ModelId,
    payload: Value,
    signal: &AbortSignal,
) -> Result<Value, UpstreamError> {
    let effective = proxy.apply_vision_if_needed(model, payload, signal).await?;
    let (flight, key) = acquire_flight_for(proxy, model, &effective, signal).await?;
    proxy.flights.attach(&flight, false);
    let outcome = async {
        proxy.flights.wait(&flight, signal).await?;
        if let Some(failure) = flight.failure() {
            return Err(failure);
        }
        let completion = flight.completion().unwrap_or_default();
        Ok(completion.result())
    }
    .await;
    proxy.flights.detach(flight, &key, false);
    outcome
}

fn handle_direct_stream(
    proxy: &Arc<ProxyCore>,
    model: ModelId,
    payload: Value,
    request: &HttpRequest,
    claude: bool,
) -> HttpResponse {
    let (tx, rx) = mpsc::unbounded_channel::<Result<Vec<u8>, String>>();
    let writer = Arc::new(StreamWriter::new(tx));
    let control = AbortSignal::new();
    let signal = AbortSignal::any(&[request.signal.clone(), control.clone()]);
    let proxy2 = proxy.clone();
    let writer2 = writer.clone();
    tokio::spawn(async move {
        writer2.write(": connected\n\n");
        let heartbeat_writer = writer2.clone();
        let heartbeat = tokio::spawn(async move {
            loop {
                tokio::time::sleep(std::time::Duration::from_secs(15)).await;
                if heartbeat_writer.is_closed() {
                    break;
                }
                if claude {
                    heartbeat_writer.write("event: ping\ndata: {\"type\":\"ping\"}\n\n");
                } else {
                    heartbeat_writer.write(": ping\n\n");
                }
            }
        });
        let result: Result<(), UpstreamError> = async {
            let effective = proxy2.apply_vision_if_needed(model, payload, &signal).await?;
            let (flight, key) = acquire_flight_for(&proxy2, model, &effective, &signal).await?;
            proxy2.flights.attach(&flight, true);
            let stream_result: Result<(), UpstreamError> = async {
                if claude {
                    let writer3 = writer2.clone();
                    let mut stream = ClaudeStream::new(
                        model,
                        Box::new(move |ty: &str, data: Value| {
                            let mut payload = Map::new();
                            payload.insert("type".to_string(), json!(ty));
                            if let Some(obj) = data.as_object() {
                                for (k, v) in obj {
                                    payload.insert(k.clone(), v.clone());
                                }
                            }
                            writer3.write(&format!("event: {ty}\ndata: {}\n\n", Value::Object(payload)));
                        }),
                    );
                    let follow = proxy2.flights.follow(flight.clone(), signal.clone());
                    futures::pin_mut!(follow);
                    while let Some(item) = follow.next().await {
                        stream.chunk(&item?);
                    }
                    let completion = flight.completion().unwrap_or_default();
                    let message = claude_message(&completion.result(), model, || uuid_string())
                        .map_err(|e| UpstreamError::new(502, e))?;
                    stream.finish(&message);
                } else {
                    let follow = proxy2.flights.follow(flight.clone(), signal.clone());
                    futures::pin_mut!(follow);
                    while let Some(item) = follow.next().await {
                        let event = item?;
                        writer2.write(&format!("data: {}\n\n", event));
                    }
                    writer2.write("data: [DONE]\n\n");
                }
                Ok(())
            }
            .await;
            proxy2.flights.detach(flight, &key, true);
            stream_result
        }
        .await;
        if let Err(error) = result {
            if !signal.aborted() {
                let frame = if error.status() == 429 && is_busy_message(error.message()) {
                    error_frame(claude, 429, error.message())
                } else {
                    error_frame(claude, error.status(), error.message())
                };
                writer2.write(&frame);
            }
        }
        heartbeat.abort();
        writer2.close();
    });
    let watcher_writer = writer.clone();
    let control2 = control.clone();
    tokio::spawn(async move {
        // desconexão do cliente: quando o receiver cai, aborta o controle
        loop {
            if watcher_writer.is_closed() {
                control2.abort();
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        }
    });
    HttpResponse::stream(200, stream_from_rx(rx), stream_headers())
}

async fn handle_orchestrator_completion(
    proxy: &Arc<ProxyCore>,
    request: &HttpRequest,
    claude: bool,
    input: Value,
    streaming: bool,
) -> HttpResponse {
    let configured = proxy.orchestrator.get_config().models.clone();
    let available: Vec<ModelId> = proxy
        .available_models_list()
        .into_iter()
        .filter(|m| configured.contains(m))
        .collect();
    let mut blocked: Option<UpstreamError> = None;
    let dispatchable: Vec<ModelId> = available
        .iter()
        .filter(|m| {
            let error = proxy.gate.circuit_error(crate::models::AnyModel::Playground(**m));
            let has_error = error.is_some();
            if blocked.is_none() && has_error {
                blocked = error.map(|e| e.into_upstream());
            }
            !has_error
        })
        .copied()
        .collect();
    if dispatchable.is_empty() {
        if let Some(blocked_err) = blocked {
            let headers = failure_headers_of(&blocked_err, proxy);
            return generation_error(claude, streaming, blocked_err.status(), blocked_err.message(), headers);
        }
    }
    let plan_context = PlanContext {
        body: Some(input.clone()),
        headers: request.headers.clone(),
        ..Default::default()
    };
    let plan = match proxy.orchestrator.plan(
        &dispatchable,
        &|m| proxy.gate.has_available_slot(crate::models::AnyModel::Playground(m)),
        chrono::Utc::now().timestamp_millis(),
        Some(&plan_context),
    ) {
        Ok(p) => p,
        Err(e) => return generation_error(claude, streaming, 503, &e, None),
    };
    let mut prepared: Vec<(crate::proxy::orchestrator::OrchestratorCandidate, Value)> = Vec::new();
    for candidate in plan.candidates.clone() {
        match proxy.prepare_model_payload(&input, candidate.model) {
            Ok(payload) => prepared.push((candidate, payload)),
            Err(e) => {
                let status = e.status();
                return generation_error(claude, streaming, status, e.message(), None);
            }
        }
    }

    if !streaming {
        return handle_orchestrator_non_stream(proxy, request, claude, &plan, prepared).await;
    }
    handle_orchestrator_stream(proxy, request, claude, &plan, prepared)
}

async fn handle_orchestrator_non_stream(
    proxy: &Arc<ProxyCore>,
    request: &HttpRequest,
    claude: bool,
    plan: &crate::proxy::orchestrator::OrchestratorPlan,
    prepared: Vec<(crate::proxy::orchestrator::OrchestratorCandidate, Value)>,
) -> HttpResponse {
    let mut last_error: Option<UpstreamError> = None;
    let mut failover_from: Option<ModelId> = None;
    for (i, (candidate, payload)) in prepared.iter().enumerate() {
        let has_fallback = i + 1 < prepared.len();
        let attempt = async {
            let effective = proxy.apply_vision_if_needed(candidate.model, payload.clone(), &request.signal).await?;
            let meta = AttemptMeta {
                policy: if has_fallback { Some(fast_failover_policy()) } else { None },
                max_account_switches: Some(if has_fallback { 2 } else { 6 }),
                source: "orchestrator",
                decision_reason: if failover_from.is_some() {
                    crate::proxy::orchestrator::DecisionReason::Failover
                } else {
                    candidate.reason
                },
                task_kind: plan.task,
                failover_from,
            };
            run_orchestrated_attempt(proxy, candidate.model, effective, &request.signal, &meta, None, None).await
        }
        .await;
        match attempt {
            Ok((completion, _metrics)) => {
                proxy.orchestrator.record_request_resolution(true, failover_from.is_some());
                if let Some(hub) = proxy.backend_hub() {
                    hub.schedule_snapshot_push();
                }
                let mut headers: Vec<(String, String)> = vec![
                    ("x-orchestrator-model".to_string(), candidate.model.as_str().to_string()),
                    (
                        "x-orchestrator-reason".to_string(),
                        if failover_from.is_some() {
                            "failover".to_string()
                        } else {
                            candidate.reason.as_str().to_string()
                        },
                    ),
                    ("x-orchestrator-attempts".to_string(), (i + 1).to_string()),
                ];
                if let Some(task) = plan.task {
                    headers.push(("x-orchestrator-task".to_string(), task.as_str().to_string()));
                }
                let body = if claude {
                    match claude_message(&completion.result(), candidate.model, || uuid_string()) {
                        Ok(m) => m,
                        Err(e) => return generation_error_raw(claude, false, 502, &e, None),
                    }
                } else {
                    completion.result()
                };
                return HttpResponse::json_value(200, &body).with_headers(&headers);
            }
            Err(error) => {
                last_error = Some(error.clone());
                if request.signal.aborted() {
                    return generation_error_raw(claude, false, 499, "O cliente cancelou a requisição.", None);
                }
                if is_client_rejection(&error) {
                    let first = error.message().split('\n').next().unwrap_or("").to_string();
                    return generation_error_raw(claude, false, error.status(), &first, None);
                }
                if has_fallback {
                    failover_from = Some(candidate.model);
                    proxy.log_line_pub(
                        "warn",
                        &format!("Orquestrador alternando após falha ({})", error.message().split('\n').next().unwrap_or("")),
                        None,
                        Some(crate::models::AnyModel::Playground(candidate.model)),
                    );
                }
            }
        }
    }
    proxy.orchestrator.record_request_resolution(false, prepared.len() > 1);
    let (status, message) = match &last_error {
        Some(e) => (e.status(), e.message().split('\n').next().unwrap_or("").to_string()),
        None => (502, "Todos os modelos falharam.".to_string()),
    };
    let headers = last_error.as_ref().and_then(|e| failure_headers_of(e, proxy));
    generation_error_raw(claude, false, status, &message, headers)
}

fn generation_error_raw(claude: bool, streaming: bool, status: i64, message: &str, headers: Option<Vec<(String, String)>>) -> HttpResponse {
    generation_error(claude, streaming, status, message, headers)
}

fn handle_orchestrator_stream(
    proxy: &Arc<ProxyCore>,
    request: &HttpRequest,
    claude: bool,
    plan: &crate::proxy::orchestrator::OrchestratorPlan,
    prepared: Vec<(crate::proxy::orchestrator::OrchestratorCandidate, Value)>,
) -> HttpResponse {
    let (tx, rx) = mpsc::unbounded_channel::<Result<Vec<u8>, String>>();
    let writer = Arc::new(StreamWriter::new(tx));
    let control = AbortSignal::any(&[request.signal.clone()]);
    let signal = control.clone();
    let proxy2 = proxy.clone();
    let plan = plan.clone();
    let writer2 = writer.clone();
    tokio::spawn(async move {
        writer2.write(": connected\n\n");
        let heartbeat_writer = writer2.clone();
        let heartbeat = tokio::spawn(async move {
            loop {
                tokio::time::sleep(std::time::Duration::from_secs(15)).await;
                if heartbeat_writer.is_closed() {
                    break;
                }
                if claude {
                    heartbeat_writer.write("event: ping\ndata: {\"type\":\"ping\"}\n\n");
                } else {
                    heartbeat_writer.write(": ping\n\n");
                }
            }
        });
        let send_event = {
            let writer = writer2.clone();
            move |ty: &str, data: &Value| {
                let mut payload = Map::new();
                payload.insert("type".to_string(), json!(ty));
                if let Some(obj) = data.as_object() {
                    for (k, v) in obj {
                        payload.insert(k.clone(), v.clone());
                    }
                }
                writer.write(&format!("event: {ty}\ndata: {}\n\n", Value::Object(payload)));
            }
        };
        let mut failover_from: Option<ModelId> = None;
        let mut last_error: Option<UpstreamError> = None;
        for (i, (candidate, payload)) in prepared.iter().enumerate() {
            let has_fallback = i + 1 < prepared.len();
            let reason = if failover_from.is_some() {
                crate::proxy::orchestrator::DecisionReason::Failover
            } else {
                candidate.reason
            };
            if !claude {
                writer2.write(&format!(
                    ": orchestrator model={}{} reason={}\n\n",
                    candidate.model.as_str(),
                    plan.task.map(|t| format!(" task={}", t.as_str())).unwrap_or_default(),
                    reason.as_str()
                ));
            }
            let pre_commit_buffer: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));
            let committed_shared = Arc::new(std::sync::atomic::AtomicBool::new(false));
            let claude_stream_arc: Arc<Mutex<Option<ClaudeStream>>> = Arc::new(Mutex::new(if claude {
                let writer3 = writer2.clone();
                let committed_flag = committed_shared.clone();
                Some(ClaudeStream::new(
                    candidate.model,
                    Box::new(move |ty: &str, data: Value| {
                        committed_flag.store(true, std::sync::atomic::Ordering::SeqCst);
                        let mut payload_map = Map::new();
                        payload_map.insert("type".to_string(), json!(ty));
                        if let Some(obj) = data.as_object() {
                            for (k, v) in obj {
                                payload_map.insert(k.clone(), v.clone());
                            }
                        }
                        writer3.write(&format!("event: {ty}\ndata: {}\n\n", Value::Object(payload_map)));
                    }),
                ))
            } else {
                None
            }));
            let sink: GenSink = Arc::new({
                let writer = writer2.clone();
                let buffer = pre_commit_buffer.clone();
                let committed_flag = committed_shared.clone();
                let claude_stream = claude_stream_arc.clone();
                move |event: Value| {
                    if claude_stream.lock().unwrap().is_some() {
                        if let Some(stream) = claude_stream.lock().unwrap().as_mut() {
                            stream.chunk(&event);
                        }
                        committed_flag.store(true, std::sync::atomic::Ordering::SeqCst);
                        return true;
                    }
                    if !committed_flag.load(std::sync::atomic::Ordering::SeqCst) {
                        buffer.lock().unwrap().push(event.clone());
                        if is_meaningful_chunk(&event) {
                            committed_flag.store(true, std::sync::atomic::Ordering::SeqCst);
                            let buffered: Vec<Value> = buffer.lock().unwrap().drain(..).collect();
                            for item in buffered {
                                writer.write(&format!("data: {}\n\n", item));
                            }
                        }
                        return committed_flag.load(std::sync::atomic::Ordering::SeqCst);
                    }
                    writer.write(&format!("data: {}\n\n", event));
                    true
                }
            });
            let reset_fn: crate::proxy::generation::GenReset = Arc::new({
                let buffer = pre_commit_buffer.clone();
                move || {
                    buffer.lock().unwrap().clear();
                }
            });
            let attempt = async {
                let effective = proxy2.apply_vision_if_needed(candidate.model, payload.clone(), &signal).await?;
                let meta = AttemptMeta {
                    policy: if has_fallback { Some(fast_failover_policy()) } else { None },
                    max_account_switches: Some(if has_fallback { 2 } else { 6 }),
                    source: "orchestrator",
                    decision_reason: reason,
                    task_kind: plan.task,
                    failover_from,
                };
                run_orchestrated_attempt(&proxy2, candidate.model, effective, &signal, &meta, Some(sink), Some(reset_fn)).await
            }
            .await;
            match attempt {
                Ok((completion, _metrics)) => {
                    {
                        let mut guard = claude_stream_arc.lock().unwrap();
                        if let Some(stream) = guard.as_mut() {
                            match claude_message(&completion.result(), candidate.model, || uuid_string()) {
                                Ok(message) => stream.finish(&message),
                                Err(e) => {
                                    drop(guard);
                                    writer2.write(&error_frame(claude, 502, &e));
                                }
                            }
                        } else {
                            let buffered: Vec<Value> = pre_commit_buffer.lock().unwrap().drain(..).collect();
                            if !committed_shared.load(std::sync::atomic::Ordering::SeqCst) && !buffered.is_empty() {
                                committed_shared.store(true, std::sync::atomic::Ordering::SeqCst);
                                for event in &buffered {
                                    writer2.write(&format!("data: {}\n\n", event));
                                }
                            } else if committed_shared.load(std::sync::atomic::Ordering::SeqCst) {
                                // eventos já escritos via sink; buffered só contém pré-commit
                                for event in &buffered {
                                    writer2.write(&format!("data: {}\n\n", event));
                                }
                            }
                            writer2.write("data: [DONE]\n\n");
                        }
                    }
                    proxy2.orchestrator.record_request_resolution(true, failover_from.is_some());
                    if let Some(hub) = proxy2.backend_hub() {
                        hub.schedule_snapshot_push();
                    }
                    last_error = None;
                    break;
                }
                Err(error) => {
                    last_error = Some(error.clone());
                    if signal.aborted() {
                        break;
                    }
                    if committed_shared.load(std::sync::atomic::Ordering::SeqCst) || is_client_rejection(&error) {
                        proxy2.orchestrator.record_request_resolution(false, failover_from.is_some());
                        writer2.write(&error_frame(claude, error.status(), error.message()));
                        last_error = None;
                        break;
                    }
                    if has_fallback {
                        failover_from = Some(candidate.model);
                        proxy2.log_line_pub(
                            "warn",
                            &format!("Orquestrador alternando após falha ({})", error.message().split('\n').next().unwrap_or("")),
                            None,
                            Some(crate::models::AnyModel::Playground(candidate.model)),
                        );
                    }
                }
            }
        }
        if let Some(error) = &last_error {
            if !signal.aborted() {
                proxy2.orchestrator.record_request_resolution(false, prepared.len() > 1);
                writer2.write(&error_frame(claude, error.status(), error.message()));
            }
        }
        heartbeat.abort();
        writer2.close();
    });
    let watcher_writer = writer.clone();
    let control2 = control.clone();
    tokio::spawn(async move {
        loop {
            if watcher_writer.is_closed() {
                control2.abort();
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        }
    });
    let mut headers = stream_headers();
    if let Some(task) = plan.task {
        headers.push(("x-orchestrator-task".to_string(), task.as_str().to_string()));
    }
    HttpResponse::stream(200, stream_from_rx(rx), headers)
}

fn is_meaningful_chunk(event: &Value) -> bool {
    let Some(choices) = event.get("choices").and_then(|c| c.as_array()) else { return false };
    choices.iter().any(|choice| {
        choice.get("finish_reason").map(|v| !v.is_null()).unwrap_or(false)
            || choice.get("delta").and_then(|d| d.get("content")).and_then(|v| v.as_str()).map(|s| !s.is_empty()).unwrap_or(false)
            || choice.get("delta").and_then(|d| d.get("tool_calls")).and_then(|v| v.as_array()).map(|a| !a.is_empty()).unwrap_or(false)
            || choice.get("delta").and_then(|d| d.get("refusal")).and_then(|v| v.as_str()).map(|s| !s.is_empty()).unwrap_or(false)
            || choice.get("delta").and_then(|d| d.get("reasoning_content")).and_then(|v| v.as_str()).map(|s| !s.is_empty()).unwrap_or(false)
    })
}

fn uuid_string() -> String {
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
