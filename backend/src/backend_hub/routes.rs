//! Rotas `/api/*` do hub — port de `handleRequest`/`handleEventsSse` de
//! `backend/backend-hub.ts`.

use super::host::is_host_proxy_path;
use super::{format_sse_event, BackendHub};
use crate::http::types::{HttpRequest, HttpResponse, ResponseBody};
use crate::proxy::protocol::stream_headers;
use crate::updater;
use futures::StreamExt;
use serde_json::{json, Value};
use std::sync::Arc;
use tokio::sync::mpsc;

async fn check_update_status(hub: &BackendHub, force: bool) -> Value {
    let version = hub.inner.lock().unwrap().version.clone();
    let fetch = updater::ReqwestFetch {
        client: reqwest::Client::new(),
        timeout: std::time::Duration::from_secs(10),
    };
    let opts = updater::CheckOptions {
        repo: None,
        force,
        novidia_home: Some(&hub.novidia_home.to_string_lossy()),
        current_version: Some(&version),
        token: None,
        now_ms: None,
    };
    let env = crate::identity::process_env();
    let status = updater::check_for_update(&fetch, &opts, &env).await;
    if status.update_available {
        let value = serde_json::to_value(&status).unwrap_or(Value::Null);
        hub.publish("backend.update", value, None);
    }
    serde_json::to_value(&status).unwrap_or(Value::Null)
}

fn json_error_no_store(status: i64, message: &str) -> HttpResponse {
    HttpResponse::json_value(status, &json!({"error": {"message": message}}))
}

impl BackendHub {
    pub fn handle_events_sse(self: &Arc<Self>, request: &HttpRequest) -> HttpResponse {
        let raw_header = request.header("last-event-id");
        let raw_query = request.query_param("lastEventId").or_else(|| request.query_param("last_event_id"));
        let raw_last = raw_header.or(raw_query);
        let after_id: Option<i64> = raw_last
            .as_ref()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
            .and_then(|s| s.parse::<i64>().ok());

        let (tx, rx) = mpsc::unbounded_channel::<Result<Vec<u8>, String>>();
        let hub = self.clone();
        let heartbeat_ms = self.heartbeat_interval_ms.max(1) as u64;
        let signal = request.signal.clone();
        tokio::spawn(async move {
            let _ = tx.send(Ok(b": connected\n\n".to_vec()));
            let (bridge_tx, mut bridge_rx) = mpsc::unbounded_channel::<String>();
            let sub_id = {
                let mut inner = hub.inner.lock().unwrap();
                if let Some(after) = after_id {
                    for event in inner.event_buffer.iter().filter(|event| event.id > after) {
                        if tx.send(Ok(format_sse_event(event).into_bytes())).is_err() {
                            return;
                        }
                    }
                }
                inner.next_subscriber += 1;
                let id = inner.next_subscriber;
                inner.sse_subscribers.push((id, bridge_tx));
                id
            };
            hub.ensure_snapshot_loop();
            if after_id.is_none() {
                hub.emit_snapshots(true).await;
            }
            let mut heartbeat = tokio::time::interval(std::time::Duration::from_millis(heartbeat_ms));
            heartbeat.tick().await;
            loop {
                tokio::select! {
                    biased;
                    () = signal.wait_aborted() => break,
                    () = tx.closed() => break,
                    msg = bridge_rx.recv() => {
                        match msg {
                            Some(text) => {
                                if tx.send(Ok(text.into_bytes())).is_err() {
                                    break;
                                }
                            }
                            None => break,
                        }
                    }
                    _ = heartbeat.tick() => {
                        if tx.send(Ok(b": keepalive\n\n".to_vec())).is_err() {
                            break;
                        }
                    }
                }
            }
            hub.remove_sse_subscriber(sub_id);
            hub.stop_snapshot_loop_if_idle();
        });

        let stream = futures::stream::unfold(rx, |mut rx| async move {
            match rx.recv().await {
                Some(item) => Some((item, rx)),
                None => None,
            }
        });
        HttpResponse::stream(200, Box::pin(stream), stream_headers())
    }

    fn remove_sse_subscriber(&self, sub_id: u64) {
        self.inner.lock().unwrap().sse_subscribers.retain(|(id, _)| *id != sub_id);
    }

    pub async fn handle_request(self: &Arc<Self>, request: &HttpRequest) -> Option<HttpResponse> {
        let pathname = request.path.as_str();
        let method = request.method.as_str();

        if method == "GET" && pathname == "/api/backend/info" {
            let info = self.info();
            return Some(HttpResponse::json_value(200, &serde_json::to_value(&info).unwrap_or(Value::Null)).no_store());
        }

        if method == "GET" && pathname == "/api/update/status" {
            let force = request
                .query_param("force")
                .map(|v| v == "1" || v == "true")
                .unwrap_or(false);
            let status = check_update_status(self, force).await;
            return Some(HttpResponse::json_value(200, &status).no_store());
        }

        if method == "POST" && pathname == "/api/update/apply" {
            let req_origin = request.header("origin");
            let content_type = request
                .header("content-type")
                .map(|v| v.split(';').next().unwrap_or("").trim().to_string())
                .unwrap_or_default();
            let origin_ok = match &req_origin {
                None => true,
                Some(o) => super::is_loopback_origin(o),
            };
            if !origin_ok || content_type != "application/json" {
                return Some(
                    HttpResponse::json_value(
                        403,
                        &json!({"ok": false, "error": "Acesso restrito ao host local (Origin/Content-Type inválido)."}),
                    )
                    .no_store(),
                );
            }
            let mut requested_tag: Option<String> = None;
            let text = request.text();
            if !text.trim().is_empty() {
                match serde_json::from_str::<Value>(&text) {
                    Ok(parsed) => {
                        if let Some(tag) = parsed.get("tag").and_then(|t| t.as_str()).map(|s| s.trim().to_string()).filter(|s| !s.is_empty()) {
                            requested_tag = Some(tag);
                        }
                    }
                    Err(_) => {
                        return Some(
                            HttpResponse::json_value(400, &json!({"ok": false, "error": "Payload inválido."})).no_store(),
                        );
                    }
                }
            }
            let version = self.inner.lock().unwrap().version.clone();
            if requested_tag.is_none() {
                let status = check_update_status(self, true).await;
                let update_available = status.get("updateAvailable").and_then(|v| v.as_bool()).unwrap_or(false);
                let tag = status.get("tag").and_then(|t| t.as_str()).map(|s| s.to_string());
                if !update_available || tag.is_none() {
                    let latest = status.get("latest").cloned().unwrap_or_else(|| json!(version));
                    let error = status.get("error").and_then(|e| e.as_str()).map(|s| s.to_string());
                    let code_status = if status.get("error").is_some() { 502 } else { 200 };
                    return Some(
                        HttpResponse::json_value(
                            code_status,
                            &json!({
                                "ok": false,
                                "from": version,
                                "to": latest,
                                "restartRequired": false,
                                "error": error.unwrap_or_else(|| "Nenhuma atualização disponível.".to_string())
                            }),
                        )
                        .no_store(),
                    );
                }
                requested_tag = tag;
            }
            let tag = requested_tag.unwrap();
            let fetch = updater::ReqwestFetch {
                client: reqwest::Client::new(),
                timeout: std::time::Duration::from_secs(60),
            };
            let spawn = updater::ProcessSpawn;
            let env = crate::identity::process_env();
            let result = updater::apply_backend_update(
                &fetch,
                &spawn,
                &updater::ApplyOptions {
                    tag: &tag,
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
                    let cb = cb.clone();
                    tokio::spawn(async move {
                        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
                        cb();
                    });
                }
            }
            let status_code = if result.ok { 200 } else { 400 };
            return Some(
                HttpResponse::json_value(status_code, &serde_json::to_value(&result).unwrap_or(Value::Null)).no_store(),
            );
        }

        if method == "GET" && pathname == "/api/events" {
            return Some(self.handle_events_sse(request));
        }

        if pathname == "/api/projects" {
            if method == "GET" {
                let projects = self
                    .options
                    .state
                    .as_ref()
                    .map(|s| serde_json::to_value(s.list_projects()).unwrap_or(Value::Null))
                    .unwrap_or_else(|| json!([]));
                return Some(HttpResponse::json_value(200, &json!({"projects": projects})).no_store());
            }
            if method == "POST" {
                let Some(state) = &self.options.state else {
                    return Some(HttpResponse::json_value(503, &json!({"error": {"message": "Persistência indisponível."}})));
                };
                let body: Value = match request.json() {
                    Ok(v) if v.is_object() => v,
                    _ => {
                        return Some(HttpResponse::json_value(400, &json!({"error": {"message": "Payload de projeto inválido."}})));
                    }
                };
                let path = body.get("path").and_then(|p| p.as_str()).unwrap_or("");
                if path.trim().is_empty() {
                    return Some(HttpResponse::json_value(400, &json!({"error": {"message": "Informe o caminho do projeto."}})));
                }
                let name = body.get("name").and_then(|n| n.as_str());
                match state.upsert_project(name, path) {
                    Ok(project) => {
                        let projects = state.list_projects();
                        let project_value = serde_json::to_value(&project).unwrap_or(Value::Null);
                        let projects_value = serde_json::to_value(&projects).unwrap_or(Value::Null);
                        self.publish(
                            "project.changed",
                            json!({"action": "upsert", "project": project_value, "projects": projects_value}),
                            None,
                        );
                        return Some(
                            HttpResponse::json_value(201, &json!({"project": project_value, "projects": projects_value})).no_store(),
                        );
                    }
                    Err(e) => {
                        return Some(json_error_no_store(400, &e));
                    }
                }
            }
        }

        if method == "POST" {
            if let Some(id) = project_segment(pathname, "/touch") {
                let decoded = url_decode(&id);
                let project = self.options.state.as_ref().and_then(|s| s.touch_project(&decoded));
                let Some(project) = project else {
                    return Some(HttpResponse::json_value(404, &json!({"error": {"message": "Projeto não encontrado."}})));
                };
                let projects = self
                    .options
                    .state
                    .as_ref()
                    .map(|s| serde_json::to_value(s.list_projects()).unwrap_or(Value::Null))
                    .unwrap_or_else(|| json!([]));
                let project_value = serde_json::to_value(&project).unwrap_or(Value::Null);
                self.publish(
                    "project.changed",
                    json!({"action": "touch", "project": project_value, "projects": projects}),
                    None,
                );
                return Some(
                    HttpResponse::json_value(200, &json!({"project": project_value, "projects": projects})).no_store(),
                );
            }
        }

        if method == "DELETE" {
            if let Some(id) = project_segment(pathname, "") {
                let decoded = url_decode(&id);
                let removed = self.options.state.as_ref().map(|s| s.remove_project(&decoded)).unwrap_or(false);
                if !removed {
                    return Some(HttpResponse::json_value(404, &json!({"error": {"message": "Projeto não encontrado."}})));
                }
                let projects = self
                    .options
                    .state
                    .as_ref()
                    .map(|s| serde_json::to_value(s.list_projects()).unwrap_or(Value::Null))
                    .unwrap_or_else(|| json!([]));
                self.publish(
                    "project.changed",
                    json!({"action": "remove", "id": decoded, "projects": projects}),
                    None,
                );
                return Some(HttpResponse::json_value(200, &json!({"ok": true, "projects": projects})).no_store());
            }
        }

        if is_host_proxy_path(pathname) {
            return Some(self.forward_to_host(request).await);
        }

        None
    }
}

fn project_segment(pathname: &str, suffix: &str) -> Option<String> {
    let prefix = "/api/projects/";
    let rest = pathname.strip_prefix(prefix)?;
    if suffix.is_empty() {
        if rest.contains('/') {
            return None;
        }
        return Some(rest.to_string());
    }
    let id = rest.strip_suffix(suffix)?;
    if id.contains('/') {
        return None;
    }
    Some(id.to_string())
}

fn url_decode(s: &str) -> String {
    let mut out = Vec::new();
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(v) = u8::from_str_radix(std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or(""), 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}
