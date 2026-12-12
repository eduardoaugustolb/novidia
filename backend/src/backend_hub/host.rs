//! Descoberta, spawn e proxy do host Rust — port das partes de host de
//! `backend/backend-hub.ts`.

use super::{is_loopback_url, random_hex_token, BackendHub, ManagedHost};
use crate::http::types::HttpRequest;
use crate::updater;
use futures::StreamExt;
use serde_json::{json, Value};
use std::sync::Arc;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;

pub const HOST_PROXY_EXACT_PATHS: &[&str] = &[
    "/api/sessions",
    "/api/approvals",
    "/api/approval-mode",
    "/api/questions",
    "/api/terminals",
    "/api/schedules",
    "/api/deliverables",
    "/api/skills",
    "/api/tools",
    "/api/settings",
    "/api/health",
];

pub const HOST_PROXY_PREFIXES: &[&str] = &[
    "/api/sessions/",
    "/api/approvals/",
    "/api/questions/",
    "/api/terminals/",
    "/api/workspace/",
    "/api/planner/",
    "/api/schedules/",
    "/api/mcp/",
    "/api/tools/",
    "/api/rtk/",
    "/api/host/",
];

const HOP_BY_HOP_AND_BROWSER_ORIGIN: &[&str] = &[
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
    "origin",
    "referer",
    "sec-fetch-site",
    "sec-fetch-mode",
    "sec-fetch-dest",
];

pub fn is_host_proxy_path(pathname: &str) -> bool {
    HOST_PROXY_EXACT_PATHS.contains(&pathname) || HOST_PROXY_PREFIXES.iter().any(|p| pathname.starts_with(p))
}

pub fn host_headers(
    token: &Option<String>,
    content_type: Option<&str>,
) -> reqwest::header::HeaderMap {
    let mut headers = reqwest::header::HeaderMap::new();
    if let Some(token) = token.as_ref().filter(|t| !t.is_empty()) {
        if let Ok(v) = reqwest::header::HeaderValue::from_str(token) {
            headers.insert("x-novidia-host-token", v);
        }
        if let Ok(v) = reqwest::header::HeaderValue::from_str(&format!("Bearer {token}")) {
            headers.insert("authorization", v);
        }
    }
    if let Some(ct) = content_type {
        if let Ok(v) = reqwest::header::HeaderValue::from_str(ct) {
            headers.insert("content-type", v);
        }
    }
    headers
}

fn forward_headers(request: &HttpRequest, token: &Option<String>) -> reqwest::header::HeaderMap {
    let mut headers = reqwest::header::HeaderMap::new();
    for (key, value) in &request.headers {
        if !HOP_BY_HOP_AND_BROWSER_ORIGIN.contains(&key.to_lowercase().as_str()) {
            if let (Ok(name), Ok(val)) = (
                reqwest::header::HeaderName::from_bytes(key.as_bytes()),
                reqwest::header::HeaderValue::from_str(value),
            ) {
                headers.insert(name, val);
            }
        }
    }
    if let Some(token) = token.as_ref().filter(|t| !t.is_empty()) {
        if let Ok(v) = reqwest::header::HeaderValue::from_str(token) {
            headers.insert("x-novidia-host-token", v);
        }
        if let Ok(v) = reqwest::header::HeaderValue::from_str(&format!("Bearer {token}")) {
            headers.insert("authorization", v);
        }
    }
    headers
}

pub fn find_host_binary(override_: Option<&str>) -> Option<(PathBuf, &'static str)> {
    let label = |path: &Path| -> &'static str {
        if path.file_name().map(|n| n == "novidia").unwrap_or(false) {
            "cli"
        } else {
            "app"
        }
    };
    if let Some(raw) = override_ {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return None;
        }
        let path = PathBuf::from(trimmed);
        if !path.exists() {
            return None;
        }
        let kind = label(&path);
        return Some((path, kind));
    }
    let repo_root = updater::repo_root_from_cwd();
    let env = crate::identity::process_env();
    let candidates: Vec<(Option<PathBuf>, &'static str)> = vec![
        (env.get("NOVIDIA_HOST_BIN").map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).map(PathBuf::from), "app"),
        (Some(repo_root.join("desktop/target/release/novidia-app")), "app"),
        (Some(repo_root.join("desktop/target/debug/novidia-app")), "app"),
        (Some(repo_root.join("desktop/target/release/novidia")), "cli"),
        (Some(repo_root.join("desktop/target/debug/novidia")), "cli"),
        (which_in_path(&env, "novidia-app"), "app"),
        (which_in_path(&env, "novidia"), "cli"),
    ];
    for (path, kind) in candidates.into_iter().filter_map(|(p, k)| p.map(|p| (p, k))) {
        if path.exists() {
            let resolved_kind = if label(&path) == "cli" { "cli" } else { kind };
            return Some((path, resolved_kind));
        }
    }
    None
}

fn which_in_path(env: &HashMap<String, String>, name: &str) -> Option<PathBuf> {
    let path_var = env.get("PATH")?;
    for dir in path_var.split(':').filter(|d| !d.is_empty()) {
        let candidate = PathBuf::from(dir).join(name);
        if candidate.exists() {
            return Some(candidate);
        }
    }
    None
}

async fn probe_host(url: &str, token: &Option<String>) -> bool {
    if !is_loopback_url(url) {
        return false;
    }
    let suffix = if token.as_ref().map(|t| !t.is_empty()).unwrap_or(false) {
        "/host/identity"
    } else {
        "/health"
    };
    let target = format!("{}{suffix}", url.trim_end_matches('/'));
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap_or_else(|_| reqwest::Client::new());
    match client
        .get(&target)
        .timeout(std::time::Duration::from_millis(1_500))
        .headers(host_headers(token, None))
        .send()
        .await
    {
        Ok(resp) => resp.status().is_success(),
        Err(_) => false,
    }
}

fn candidate_host_files(hub: &BackendHub) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = Vec::new();
    if let Some(p) = &hub.options.host_file_path {
        files.push(PathBuf::from(p));
    }
    files.push(hub.novidia_home.join("host.json"));
    if hub.options.novidia_home.is_none() && hub.options.host_file_path.is_none() {
        let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
        let dot = home.join(".novidia").join("host.json");
        if !files.contains(&dot) {
            files.push(dot);
        }
        let env = crate::identity::process_env();
        let state_root = env
            .get("XDG_STATE_HOME")
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".local").join("state"));
        let xdg = state_root.join("novidia").join("host.json");
        if !files.contains(&xdg) {
            files.push(xdg);
        }
    }
    files
}

impl BackendHub {
    async fn discover_existing_host(&self) -> Option<(String, Option<String>)> {
        let (host_url, host_token) = {
            let inner = self.inner.lock().unwrap();
            (inner.host_url.clone(), inner.host_token.clone())
        };
        if let Some(url) = &host_url {
            if probe_host(url, &host_token).await {
                return Some((url.clone(), host_token.clone()));
            }
        }
        if let Some(url) = &self.options.host_url {
            let token = &self.options.host_token;
            if (host_url.as_ref() != Some(url) || &host_token != token)
                && probe_host(url, token).await
            {
                return Some((url.clone(), token.clone()));
            }
        }
        for file_path in candidate_host_files(self) {
            let Ok(raw) = std::fs::read_to_string(&file_path) else { continue };
            let Ok(parsed) = serde_json::from_str::<Value>(&raw) else { continue };
            let Some(url) = parsed.get("url").and_then(|u| u.as_str()) else { continue };
            if !is_loopback_url(url) {
                continue;
            }
            let token = parsed
                .get("token")
                .and_then(|t| t.as_str())
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty());
            if probe_host(url, &token).await {
                return Some((url.trim_end_matches('/').to_string(), token));
            }
        }
        None
    }

    fn forget_host(&self) {
        let mut inner = self.inner.lock().unwrap();
        inner.host_connected = false;
        inner.host_url = None;
        inner.host_token = None;
        inner.last_upstream_event_id = None;
    }

    pub async fn ensure_host(self: &Arc<Self>) -> bool {
        if self.inner.lock().unwrap().closing {
            return false;
        }
        {
            let inner = self.inner.lock().unwrap();
            if inner.host_connected && inner.host_url.is_some() {
                return true;
            }
        }
        // dedup simples: chamadas concorrentes convergem na redescoberta
        if let Some(existing) = self.discover_existing_host().await {
            let started = self.inner.lock().unwrap().started;
            {
                let mut inner = self.inner.lock().unwrap();
                inner.host_url = Some(existing.0);
                inner.host_token = existing.1;
                inner.host_connected = true;
            }
            if started {
                self.start_upstream_events_loop();
                self.write_backend_file().await;
            }
            return true;
        }
        if self.options.auto_spawn_host == Some(false) {
            self.inner.lock().unwrap().host_connected = false;
            return false;
        }
        match self.spawn_rust_host().await {
            Some((url, token)) => {
                let started = self.inner.lock().unwrap().started;
                {
                    let mut inner = self.inner.lock().unwrap();
                    inner.host_url = Some(url);
                    inner.host_token = Some(token);
                    inner.host_connected = true;
                }
                if started {
                    self.start_upstream_events_loop();
                    self.write_backend_file().await;
                }
                true
            }
            None => {
                self.inner.lock().unwrap().host_connected = false;
                false
            }
        }
    }

    async fn spawn_rust_host(&self) -> Option<(String, String)> {
        let (binary, kind) = find_host_binary(self.options.host_binary_path.as_deref())?;
        let _ = std::fs::create_dir_all(&self.novidia_home);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&self.novidia_home, std::fs::Permissions::from_mode(0o700));
        }
        let workspace = self
            .options
            .workspace_root
            .clone()
            .unwrap_or_else(|| std::env::current_dir().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default());
        let token = random_hex_token(32);
        let public_url = self.inner.lock().unwrap().public_url.clone();

        if kind == "app" {
            let mut command = Command::new(&binary);
            command
                .args([
                    "--internal-host",
                    "--home",
                    &self.novidia_home.to_string_lossy(),
                    "--workspace",
                    &workspace,
                    "--base-url",
                    &public_url,
                    "--port",
                    "0",
                    "--publish-endpoint",
                    "--watch-parent-stdin",
                    "--read-bootstrap-stdin",
                ])
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .kill_on_drop(true);
            let mut child = command.spawn().ok()?;
            let mut stdin_handle = child.stdin.take();
            if let Some(stdin) = stdin_handle.as_mut() {
                let _ = stdin.write_all(format!("{}\n", json!({"token": token})).as_bytes()).await;
            }
            let ready = read_host_ready_app(&mut child).await;
            let Some((url, ready_token)) = ready else {
                let _ = child.kill().await;
                return None;
            };
            if !probe_host(&url, &Some(ready_token.clone())).await {
                let _ = child.kill().await;
                return None;
            }
            let url_clean = url.trim_end_matches('/').to_string();
            self.register_managed_host_exit(child, stdin_handle, url_clean.clone(), ready_token.clone());
            return Some((url_clean, ready_token));
        }

        // Fallback CLI: [bin, serve, --port, 0, --json]
        let mut command = Command::new(&binary);
        command
            .args(["serve", "--port", "0", "--json"])
            .env("NOVIDIA_HOME", &self.novidia_home)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        let mut child = command.spawn().ok()?;
        let endpoint = read_host_ready_cli(&mut child).await;
        let Some((url, cli_token)) = endpoint else {
            let _ = child.kill().await;
            return None;
        };
        if cli_token.is_empty() || !probe_host(&url, &Some(cli_token.clone())).await {
            let _ = child.kill().await;
            return None;
        }
        let url_clean = url.trim_end_matches('/').to_string();
        self.register_managed_host_exit(child, None, url_clean.clone(), cli_token.clone());
        Some((url_clean, cli_token))
    }

    fn register_managed_host_exit(
        &self,
        child: tokio::process::Child,
        stdin: Option<tokio::process::ChildStdin>,
        url: String,
        token: String,
    ) {
        let mut inner = self.inner.lock().unwrap();
        inner.managed_host = Some(ManagedHost { child, stdin, url, token });
    }

    pub fn start_upstream_events_loop(self: &Arc<Self>) {
        {
            let mut inner = self.inner.lock().unwrap();
            if inner.closing || !inner.started || inner.upstream_running {
                return;
            }
            inner.upstream_running = true;
        }
        let this = self.clone();
        let handle = tokio::spawn(async move {
            this.upstream_loop().await;
            this.inner.lock().unwrap().upstream_running = false;
        });
        self.inner.lock().unwrap().upstream_task = Some(handle.abort_handle());
    }

    async fn upstream_loop(self: &Arc<Self>) {
        let client = match reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(5))
            .read_timeout(Duration::from_secs(45))
            .build()
        {
            Ok(client) => client,
            Err(error) => {
                eprintln!("Não foi possível iniciar a conexão de eventos do host: {error}");
                return;
            }
        };
        let mut backoff_ms: u64 = 500;
        loop {
            let (closing, started, host_url) = {
                let inner = self.inner.lock().unwrap();
                (inner.closing, inner.started, inner.host_url.clone())
            };
            if closing || !started {
                break;
            }
            let Some(host_url) = host_url else {
                if !self.ensure_host().await {
                    tokio::time::sleep(Duration::from_millis(backoff_ms)).await;
                    backoff_ms = (backoff_ms * 2).min(10_000);
                }
                continue;
            };
            let (host_token, last_id) = {
                let inner = self.inner.lock().unwrap();
                (inner.host_token.clone(), inner.last_upstream_event_id.clone())
            };
            let mut req = client
                .get(format!("{}/events", host_url.trim_end_matches('/')))
                .header("accept", "text/event-stream");
            if let Some(token) = &host_token {
                if !token.is_empty() {
                    req = req.header("x-novidia-host-token", token.clone());
                    req = req.header("authorization", format!("Bearer {token}"));
                }
            }
            if let Some(last) = &last_id {
                req = req.header("last-event-id", last.clone());
            }
            let result = req.send().await;
            match result {
                Ok(resp) if resp.status().as_u16() == 404 || resp.status().as_u16() == 501 => {
                    backoff_ms = 15_000;
                    tokio::time::sleep(std::time::Duration::from_millis(backoff_ms)).await;
                    continue;
                }
                Ok(resp) if resp.status().is_success() => {
                    backoff_ms = 500;
                    if !self.inner.lock().unwrap().host_connected {
                        self.inner.lock().unwrap().host_connected = true;
                        self.publish("host.connected", json!({"host_url": host_url}), None);
                    }
                    self.consume_upstream_sse(resp).await;
                }
                _ => {}
            }
            {
                let inner = self.inner.lock().unwrap();
                if inner.closing || !inner.started {
                    break;
                }
            }
            // Uma queda do SSE pode ocorrer com o mesmo host ainda saudável.
            if !probe_host(&host_url, &host_token).await {
                self.forget_host();
            }
            tokio::time::sleep(Duration::from_millis(backoff_ms)).await;
            backoff_ms = (backoff_ms * 2).min(10_000);
        }
    }

    async fn consume_upstream_sse(&self, response: reqwest::Response) {
        let mut stream = response.bytes_stream();
        let mut buffer = Vec::new();
        let mut event_type = String::new();
        let mut event_id = String::new();
        let mut data_lines: Vec<String> = Vec::new();
        let dispatch = |hub: &BackendHub,
                        event_type: &mut String,
                        event_id: &mut String,
                        data_lines: &mut Vec<String>| {
            if data_lines.is_empty() {
                event_type.clear();
                event_id.clear();
                return;
            }
            let raw_data = data_lines.join("\n");
            let parsed: Value = serde_json::from_str(&raw_data).unwrap_or_else(|_| Value::String(raw_data.clone()));
            let parsed_type = if !event_type.is_empty() {
                event_type.clone()
            } else if let Some(t) = parsed.as_object().and_then(|o| o.get("type")).and_then(|t| t.as_str()) {
                t.to_string()
            } else {
                "host.event".to_string()
            };
            let envelope = parsed.as_object();
            let payload = match envelope {
                Some(obj) if obj.contains_key("data") && parsed_type != "host.event" => {
                    obj.get("data").cloned().unwrap_or(Value::Null)
                }
                _ => parsed.clone(),
            };
            let session_id = envelope
                .and_then(|o| o.get("sessionId").or_else(|| o.get("session_id")))
                .and_then(|s| s.as_str())
                .map(|s| s.to_string());
            if !event_id.is_empty() {
                hub.inner.lock().unwrap().last_upstream_event_id = Some(event_id.clone());
            }
            hub.publish(&parsed_type, payload, session_id);
            event_type.clear();
            event_id.clear();
            data_lines.clear();
        };
        while let Some(chunk) = stream.next().await {
            let Ok(bytes) = chunk else { break };
            // Decode only complete lines: a packet may split a UTF-8 character.
            buffer.extend_from_slice(&bytes);
            let mut consumed = 0;
            for raw in buffer.split_inclusive(|b| *b == b'\n') {
                if !raw.ends_with(b"\n") { break; }
                consumed += raw.len();
                let raw_line = String::from_utf8_lossy(raw);
                let line = raw_line.trim_end_matches('\n').trim_end_matches('\r');
                if line.is_empty() {
                    dispatch(self, &mut event_type, &mut event_id, &mut data_lines);
                    continue;
                }
                if line.starts_with(':') {
                    continue;
                }
                if let Some(rest) = line.strip_prefix("event:") {
                    event_type = rest.trim().to_string();
                } else if let Some(rest) = line.strip_prefix("id:") {
                    event_id = rest.trim().to_string();
                } else if let Some(rest) = line.strip_prefix("data:") {
                    data_lines.push(rest.trim_start().to_string());
                }
            }
            buffer.drain(..consumed);
            if self.inner.lock().unwrap().closing {
                break;
            }
        }
    }

    pub async fn forward_to_host(self: &Arc<Self>, request: &HttpRequest) -> crate::http::types::HttpResponse {
        use crate::http::types::{HttpResponse, ResponseBody};
        let has_body = request.method != "GET" && request.method != "HEAD";
        let body = if has_body { request.body.clone() } else { Vec::new() };

        let unavailable = |message: String, code: &str, status: i64| {
            HttpResponse::json_value(status, &json!({"error": {"message": message, "code": code}})).no_store()
        };

        if self.inner.lock().unwrap().host_url.is_none() {
            self.ensure_host().await;
        }
        let Some(host_url) = self.inner.lock().unwrap().host_url.clone() else {
            return unavailable("Host Rust local indisponível.".to_string(), "host_unavailable", 503);
        };
        match forward_once(self, request, &body, host_url.clone()).await {
            Ok(resp) => return respond_forward(resp).await,
            Err(first_error) => {
                self.forget_host();
                if !self.ensure_host().await {
                    return unavailable(first_error.to_string(), "host_proxy_error", 502);
                }
                let Some(host_url2) = self.inner.lock().unwrap().host_url.clone() else {
                    return unavailable(first_error.to_string(), "host_proxy_error", 502);
                };
                match forward_once(self, request, &body, host_url2).await {
                    Ok(resp) => respond_forward(resp).await,
                    Err(retry_error) => {
                        self.forget_host();
                        unavailable(retry_error.to_string(), "host_proxy_error", 502)
                    }
                }
            }
        }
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

async fn forward_once(
    hub: &BackendHub,
    request: &HttpRequest,
    body: &[u8],
    base_url: String,
) -> Result<reqwest::Response, reqwest::Error> {
    let target_path = request.path.strip_prefix("/api").unwrap_or(&request.path).to_string();
    let query = if request.query.is_empty() {
        String::new()
    } else {
        let qs: Vec<String> = request.query.iter().map(|(k, v)| format!("{k}={v}")).collect();
        format!("?{}", qs.join("&"))
    };
    let target_url = format!("{}{}{}", base_url.trim_end_matches('/'), target_path, query);
    let token = hub.inner.lock().unwrap().host_token.clone();
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap_or_else(|_| reqwest::Client::new());
    let mut req = client.request(method_of(&request.method), &target_url);
    req = req.headers(forward_headers(request, &token));
    if request.method != "GET" && request.method != "HEAD" {
        req = req.body(body.to_vec());
    }
    req.send().await
}

async fn respond_forward(resp: reqwest::Response) -> crate::http::types::HttpResponse {
    use crate::http::types::{HttpResponse, ResponseBody};
    let status = resp.status().as_u16() as i64;
    let status_text = resp.status().canonical_reason().unwrap_or("").to_string();
    let mut headers: Vec<(String, String)> = Vec::new();
    for (k, v) in resp.headers().iter() {
        let key = k.as_str().to_lowercase();
        if key == "transfer-encoding" || key == "content-length" {
            continue;
        }
        if let Ok(s) = v.to_str() {
            headers.push((key, s.to_string()));
        }
    }
    let _ = status_text;
    let stream = resp.bytes_stream().map(|r| r.map(|b| b.to_vec()).map_err(|e| e.to_string()));
    HttpResponse { status, headers, body: ResponseBody::Stream(Box::pin(stream)) }
}

async fn read_host_ready_app(child: &mut tokio::process::Child) -> Option<(String, String)> {
    let stdout = child.stdout.take()?;
    let mut lines = BufReader::new(stdout).lines();
    loop {
        let owned = match tokio::time::timeout(std::time::Duration::from_secs(10), lines.next_line()).await { Ok(Ok(Some(line))) => line, _ => return None, };
        let line = owned.trim().to_string();
        if let Some(rest) = line.strip_prefix("NOVIDIA_HOST_READY:") {
            if let Ok(parsed) = serde_json::from_str::<Value>(rest) {
                if let Some(url) = parsed.get("url").and_then(|u| u.as_str()) {
                    if is_loopback_url(url) {
                        let token = parsed.get("token").and_then(|t| t.as_str()).unwrap_or("").to_string();
                        return Some((url.to_string(), token));
                    }
                }
            }
        }
    }
}

async fn read_host_ready_cli(child: &mut tokio::process::Child) -> Option<(String, String)> {
    let stdout = child.stdout.take()?;
    let mut lines = BufReader::new(stdout).lines();
    let mut buffer = String::new();
    loop {
        let chunk = match tokio::time::timeout(std::time::Duration::from_secs(10), lines.next_line()).await { Ok(Ok(Some(line))) => line, _ => break, };
        buffer.push_str(&chunk);
        if let Ok(parsed) = serde_json::from_str::<Value>(&buffer) {
            if let Some(url) = parsed.get("url").and_then(|u| u.as_str()) {
                if is_loopback_url(url) {
                    let token = parsed.get("token").and_then(|t| t.as_str()).unwrap_or("").to_string();
                    return Some((url.to_string(), token));
                }
            }
        }
    }
    None
}

#[allow(dead_code)]
fn _unused(_: &Path) {}

#[tokio::test]
async fn upstream_sse_preserves_split_utf8() {
    let hub = BackendHub::new(super::BackendHubOptions::default());
    let bytes = "event: delta\r\ndata: \"ação 🚀\"\r\n\r\n";
    let packets = bytes.bytes().map(|byte| Ok::<_, std::io::Error>(vec![byte]));
    let body = reqwest::Body::wrap_stream(futures::stream::iter(packets));
    hub.consume_upstream_sse(axum::http::Response::new(body).into()).await;
    let events = hub.replay_after(0);
    assert_eq!(events.last().unwrap().data, "ação 🚀");
}
