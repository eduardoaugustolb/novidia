//! Browser/contextos CDP — lançamento do Chromium e gestão de sessões.

use super::client::{CdpClient, CdpEvent};
use super::page::{BindingHandler, CdpPage};
use crate::identity::{process_env, DeviceIdentity};
use crate::identity_options::{ContextOptionsData, ProxyConfig};
use crate::playground::network::{is_blocked_noise_url, is_blocked_slim_url, noise_blocking_enabled, slim_assets_enabled};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::{Child, Command};

pub struct LaunchSpec {
    pub executable_path: Option<String>,
    pub args: Vec<String>,
    pub headless: bool,
    pub user_data_dir: PathBuf,
    pub proxy: Option<String>,
}

pub struct CdpBrowser {
    pub client: Arc<CdpClient>,
    child: Mutex<Option<Child>>,
    pub contexts: Mutex<Vec<Arc<CdpContext>>>,
    pages_by_session: Mutex<HashMap<String, CdpPage>>,
    closed: Mutex<bool>,
}

pub struct CdpContext {
    pub(crate) browser: std::sync::Weak<CdpBrowser>,
    pub browser_context_id: Option<String>,
    pub persistent: bool,
    pub options: ContextOptionsData,
    pub identity: Option<DeviceIdentity>,
    pub noise_blocking: bool,
    pub slim_assets: bool,
    pub pages: Mutex<Vec<CdpPage>>,
    pub visited_origins: Mutex<Vec<String>>,
    pub bindings: Mutex<HashMap<String, BindingHandler>>,
    pub init_scripts: Mutex<Vec<String>>,
    pub restore_origins: Mutex<Vec<(String, Vec<(String, String)>)>>,
    pub disposed: Mutex<bool>,
    pub ever_had_page: Mutex<bool>,
}

pub(crate) fn origin_of(url: &str) -> Option<String> {
    let parsed = url::Url::parse(url).ok()?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return None;
    }
    Some(parsed.origin().ascii_serialization())
}

impl CdpBrowser {
    pub async fn launch(spec: LaunchSpec) -> Result<Arc<CdpBrowser>, String> {
        let binary = match &spec.executable_path {
            Some(p) if !p.is_empty() => PathBuf::from(p),
            _ => crate::identity::resolve_chromium_binary(&process_env())
                .ok_or_else(|| "binário do Chromium não encontrado".to_string())?,
        };
        let is_headless_shell = binary.file_name().map(|n| n.to_string_lossy().contains("headless_shell")).unwrap_or(false);
        let mut args: Vec<String> = vec![
            "--remote-debugging-port=0".to_string(),
            "--remote-debugging-address=127.0.0.1".to_string(),
            format!("--user-data-dir={}", spec.user_data_dir.display()),
            "--no-first-run".to_string(),
            "--no-default-browser-check".to_string(),
        ];
        if spec.headless {
            args.push(if is_headless_shell { "--headless".to_string() } else { "--headless=new".to_string() });
        }
        if let Some(proxy) = &spec.proxy {
            args.push(format!("--proxy-server={proxy}"));
        }
        for a in &spec.args {
            if !args.contains(a) {
                args.push(a.clone());
            }
        }
        let mut child = Command::new(&binary)
            .args(&args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .process_group(0)
            .spawn()
            .map_err(|e| format!("falha ao lançar Chromium: {e}"))?;
        let stderr = child.stderr.take().expect("stderr piped");
        let ws_url = read_devtools_url(stderr).await?;
        let client = CdpClient::connect(&ws_url).await?;
        let browser = Arc::new(CdpBrowser {
            client,
            child: Mutex::new(Some(child)),
            contexts: Mutex::new(Vec::new()),
            pages_by_session: Mutex::new(HashMap::new()),
            closed: Mutex::new(false),
        });
        browser.spawn_dispatcher();
        Ok(browser)
    }

    fn spawn_dispatcher(self: &Arc<Self>) {
        // Weak: reter Arc forte aqui criaria ciclo (browser nunca dropa e o
        // processo Chromium vazaria com os testes).
        let owned = Arc::downgrade(self);
        let Some(mut rx) = self.client.take_events() else { return };
        tokio::spawn(async move {
            while let Some(event) = rx.recv().await {
                match owned.upgrade() {
                    Some(browser) => browser.dispatch(event).await,
                    None => break,
                }
            }
        });
    }

    async fn dispatch(self: &Arc<Self>, event: CdpEvent) {
        // Target events are sent on the browser connection. The detached
        // session is in params even when the envelope has no sessionId.
        if event.method == "Target.detachedFromTarget" || event.method == "Inspector.targetCrashed" {
            let id = event.params.get("sessionId").and_then(Value::as_str).or(event.session_id.as_deref());
            if let Some(id) = id {
                let page = self.pages_by_session.lock().unwrap().remove(id);
                if let Some(page) = page {
                    page.mark_closed();
                    for context in self.contexts.lock().unwrap().iter() {
                        context.pages.lock().unwrap().retain(|p| p.session_id() != id);
                    }
                }
            }
            return;
        }
        let Some(session_id) = event.session_id.clone() else { return };
        let page = self.pages_by_session.lock().unwrap().get(&session_id).cloned();
        match event.method.as_str() {
            "Runtime.bindingCalled" => {
                if let Some(page) = page {
                    let name = event.params.get("name").and_then(|n| n.as_str()).unwrap_or("").to_string();
                    let payload = event.params.get("payload").and_then(|p| p.as_str()).unwrap_or("").to_string();
                    page.dispatch_binding(&name, &payload);
                }
            }
            "Network.requestWillBeSent" => {
                if let Some(page) = page {
                    let method = event.params.get("request").and_then(|r| r.get("method")).and_then(|m| m.as_str()).unwrap_or("");
                    let url = event.params.get("request").and_then(|r| r.get("url")).and_then(|u| u.as_str()).unwrap_or("");
                    if method == "POST" {
                        if let Ok(parsed) = url::Url::parse(url) {
                            if parsed.path().starts_with("/v2/predict/") {
                                if let Some(rid) = event.params.get("requestId").and_then(|r| r.as_str()) {
                                    page.note_predict_request(rid);
                                }
                                page.fire_predict();
                            }
                        }
                    }
                }
            }
            "Network.responseReceived" => {
                if let Some(page) = page {
                    let rid = event.params.get("requestId").and_then(|r| r.as_str()).unwrap_or("");
                    let response = event.params.get("response").cloned().unwrap_or(Value::Null);
                    let status = response.get("status").and_then(|s| s.as_i64()).unwrap_or(0);
                    let mut headers = HashMap::new();
                    if let Some(h) = response.get("headers").and_then(|h| h.as_object()) {
                        for (k, v) in h {
                            if let Some(vs) = v.as_str() {
                                headers.insert(k.to_lowercase(), vs.to_string());
                            }
                        }
                    }
                    page.note_predict_response(rid, status, headers);
                }
            }
            "Network.loadingFinished" => {
                if let Some(page) = page {
                    let rid = event.params.get("requestId").and_then(|r| r.as_str()).unwrap_or("");
                    page.note_predict_finished(rid);
                }
            }
            "Network.loadingFailed" => {
                if let Some(page) = page {
                    let rid = event.params.get("requestId").and_then(|r| r.as_str()).unwrap_or("");
                    let err = event.params.get("errorText").and_then(|e| e.as_str()).unwrap_or("");
                    page.note_predict_failed(rid, err);
                }
            }
            "Runtime.executionContextCreated" => {
                if let Some(page) = page {
                    if let Some(ctx) = event.params.get("context") {
                        let cid = ctx.get("id").and_then(|i| i.as_i64()).unwrap_or(0);
                        let frame_id = ctx
                            .get("auxData")
                            .and_then(|a| a.get("frameId"))
                            .and_then(|f| f.as_str())
                            .unwrap_or("")
                            .to_string();
                        if !frame_id.is_empty() && cid != 0 {
                            page.0.frame_contexts.lock().unwrap().insert(frame_id, cid);
                        }
                    }
                }
            }
            "Page.frameNavigated" => {
                if let Some(page) = page {
                    let frame = event.params.get("frame").cloned().unwrap_or(Value::Null);
                    if frame.get("parentId").is_none() {
                        if let Some(url) = frame.get("url").and_then(|u| u.as_str()) {
                            page.set_url(url.to_string());
                            if let Some(origin) = origin_of(url) {
                                self.record_visited_origin(&page, &origin);
                            }
                        }
                    }
                }
            }
            "Fetch.requestPaused" => {
                if let Some(page) = page {
                    let browser = self.clone();
                    tokio::spawn(async move {
                        browser.handle_fetch_paused(&page, &event.params).await;
                    });
                }
            }
            _ => {}
        }
    }

    fn record_visited_origin(&self, page: &CdpPage, origin: &str) {
        let ctx_id = page.0.browser_context_id.clone();
        let contexts = self.contexts.lock().unwrap();
        for ctx in contexts.iter() {
            if ctx.browser_context_id == ctx_id {
                let mut visited = ctx.visited_origins.lock().unwrap();
                if !visited.iter().any(|o| o == origin) {
                    visited.push(origin.to_string());
                }
            }
        }
    }

    async fn handle_fetch_paused(&self, page: &CdpPage, params: &Value) {
        let request_id = params.get("requestId").and_then(|r| r.as_str()).unwrap_or("").to_string();
        let url = params
            .get("request")
            .and_then(|r| r.get("url"))
            .and_then(|u| u.as_str())
            .unwrap_or("")
            .to_string();
        let env = process_env();
        let ctx_id = page.0.browser_context_id.clone();
        let (noise, slim) = {
            let contexts = self.contexts.lock().unwrap();
            let ctx = contexts.iter().find(|c| c.browser_context_id == ctx_id);
            match ctx {
                Some(c) => (c.noise_blocking, c.slim_assets),
                None => (true, false),
            }
        };
        let blocked = (noise && noise_blocking_enabled(&env) && is_blocked_noise_url(&url))
            || (slim && slim_assets_enabled(&env) && is_blocked_slim_url(&url));
        let session = page.session_id().to_string();
        if blocked {
            let _ = self
                .client
                .send(
                    "Fetch.failRequest",
                    json!({"requestId": request_id, "errorReason": "BlockedByClient"}),
                    Some(&session),
                )
                .await;
        } else {
            let _ = self
                .client
                .send("Fetch.continueRequest", json!({"requestId": request_id}), Some(&session))
                .await;
        }
    }

    pub fn is_closed(&self) -> bool {
        *self.closed.lock().unwrap() || self.client.is_closed()
    }

    pub async fn new_context(
        self: &Arc<Self>,
        options: ContextOptionsData,
        identity: Option<DeviceIdentity>,
        noise_blocking: bool,
        slim_assets: bool,
        storage_state: Option<&Value>,
    ) -> Result<Arc<CdpContext>, String> {
        // Sempre um contexto isolado (como o newContext do Playwright no TS):
        // sem proxy, pular a criação fazia todas as contas compartilharem o
        // contexto padrão, misturando cookies e storage entre perfis.
        let browser_context_id = {
            let mut params = json!({});
            if let Some(proxy) = &options.proxy {
                if !proxy.server.is_empty() && proxy.server != "http://per-context" {
                    params["proxyServer"] = json!(proxy.server);
                    params["proxyBypassList"] = json!(proxy.bypass.clone().unwrap_or_default());
                }
            }
            let result = self
                .client
                .send("Target.createBrowserContext", params, None)
                .await?;
            result.get("browserContextId").and_then(|v| v.as_str()).map(|s| s.to_string())
        };
        let ctx = Arc::new(CdpContext {
            browser: Arc::downgrade(&self),
            browser_context_id: browser_context_id.clone(),
            persistent: false,
            options,
            identity,
            noise_blocking,
            slim_assets,
            pages: Mutex::new(Vec::new()),
            visited_origins: Mutex::new(Vec::new()),
            bindings: Mutex::new(HashMap::new()),
            init_scripts: Mutex::new(Vec::new()),
            restore_origins: Mutex::new(Vec::new()),
            disposed: Mutex::new(false),
            ever_had_page: Mutex::new(false),
        });
        self.contexts.lock().unwrap().push(ctx.clone());
        if let Some(state) = storage_state {
            ctx.restore_storage_state(state).await?;
        }
        Ok(ctx)
    }

    pub async fn close(&self) {
        *self.closed.lock().unwrap() = true;
        let _ = self.client.send("Browser.close", json!({}), None).await;
        let child = self.child.lock().unwrap().take();
        if let Some(mut child) = child {
            let _ = child.kill().await;
        }
    }

    async fn create_page(&self, ctx: &CdpContext) -> Result<CdpPage, String> {
        let mut params = json!({"url": "about:blank"});
        if let Some(id) = &ctx.browser_context_id {
            params["browserContextId"] = json!(id);
        }
        let created = self.client.send("Target.createTarget", params, None).await?;
        let target_id = created
            .get("targetId")
            .and_then(|t| t.as_str())
            .ok_or_else(|| "Target.createTarget sem targetId".to_string())?
            .to_string();
        let attached = self
            .client
            .send("Target.attachToTarget", json!({"targetId": target_id, "flatten": true}), None)
            .await?;
        let session_id = attached
            .get("sessionId")
            .and_then(|s| s.as_str())
            .ok_or_else(|| "attachToTarget sem sessionId".to_string())?
            .to_string();
        let page = CdpPage::new(self.client.clone(), session_id.clone(), target_id, ctx.browser_context_id.clone());
        self.pages_by_session.lock().unwrap().insert(session_id.clone(), page.clone());
        ctx.pages.lock().unwrap().push(page.clone());
        *ctx.ever_had_page.lock().unwrap() = true;

        for domain in ["Page", "Runtime", "Network"] {
            let _ = self.client.send(&format!("{domain}.enable"), json!({}), Some(&session_id)).await;
        }
        if ctx.noise_blocking {
            let _ = self
                .client
                .send("Fetch.enable", json!({"patterns": [{"urlPattern": "*"}]}), Some(&session_id))
                .await;
        }
        apply_context_options(&page, ctx).await;
        let init_scripts = ctx.init_scripts.lock().unwrap().clone();
        for source in &init_scripts {
            let _ = page.add_init_script(source).await;
        }
        // Script de restauração de localStorage (antes da primeira navegação).
        let restore = ctx.restore_origins.lock().unwrap().clone();
        if !restore.is_empty() {
            for (origin, items) in &restore {
                let entries: Vec<Value> = items
                    .iter()
                    .map(|(k, v)| json!({"k": k, "v": v}))
                    .collect();
                let script = format!(
                    "try {{ if (location.origin === {}) {{ for (const e of {}) {{ try {{ localStorage.setItem(e.k, e.v); }} catch (err) {{}} }} }} }} catch (err) {{}}",
                    json!(origin),
                    json!(entries)
                );
                let _ = page.add_init_script(&script).await;
            }
        }
        let bindings: Vec<(String, BindingHandler)> =
            ctx.bindings.lock().unwrap().iter().map(|(k, v)| (k.clone(), v.clone())).collect();
        for (name, handler) in &bindings {
            let _ = page.expose_binding(name, handler.clone()).await;
        }
        Ok(page)
    }
}

async fn apply_context_options(page: &CdpPage, ctx: &CdpContext) {
    let options = &ctx.options;
    let client = &page.0.client;
    let session = page.session_id().to_string();
    let send = |method: &'static str, params: Value| {
        let client = client.clone();
        let session = session.clone();
        async move {
            let _ = client.send(method, params, Some(&session)).await;
        }
    };
    if let Some(ua) = &options.user_agent {
        let accept_language = options
            .extra_http_headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case("accept-language"))
            .map(|(_, v)| v.clone());
        let mut params = json!({"userAgent": ua});
        if let Some(al) = accept_language {
            params["acceptLanguage"] = json!(al);
        }
        if let Some(identity) = &ctx.identity {
            params["platform"] = json!(crate::identity::navigator_platform(identity.os));
            if let Some(major) = identity.build.as_ref().and_then(|b| b.split('.').next()) {
                let brands = json!([
                    {"brand": "Chromium", "version": major},
                    {"brand": "Not_A Brand", "version": "24"}
                ]);
                let full = json!([
                    {"brand": "Chromium", "version": identity.build},
                    {"brand": "Not_A Brand", "version": identity.build}
                ]);
                params["userAgentMetadata"] = json!({
                    "brands": brands,
                    "fullVersionList": full,
                    "platform": crate::identity::client_hint_platform(identity.os),
                    "platformVersion": match identity.os.as_str() { "macos" => "14.5.0", "windows" => "15.0.0", _ => "6.5.0" },
                    "architecture": "x86",
                    "bitness": "64",
                    "model": "",
                    "mobile": false
                });
            }
        }
        send("Emulation.setUserAgentOverride", params).await;
    }
    if let Some(Some(viewport)) = &options.viewport {
        let mut params = json!({
            "width": viewport.width,
            "height": viewport.height,
            "deviceScaleFactor": options.device_scale_factor.unwrap_or(1.0),
            "mobile": false
        });
        if let Some(screen) = &options.screen {
            params["screenWidth"] = json!(screen.width);
            params["screenHeight"] = json!(screen.height);
        }
        send("Emulation.setDeviceMetricsOverride", params).await;
    }
    if let Some(tz) = &options.timezone_id {
        send("Emulation.setTimezoneOverride", json!({"timezoneId": tz})).await;
    }
    if let Some(locale) = &options.locale {
        send("Emulation.setLocaleOverride", json!({"locale": locale})).await;
    }
    if let Some(geo) = &options.geolocation {
        send(
            "Emulation.setGeolocationOverride",
            json!({"latitude": geo.latitude, "longitude": geo.longitude}),
        )
        .await;
    }
    if !options.extra_http_headers.is_empty() {
        let mut headers = serde_json::Map::new();
        for (k, v) in &options.extra_http_headers {
            headers.insert(k.clone(), Value::String(v.clone()));
        }
        send("Network.setExtraHTTPHeaders", json!({"headers": Value::Object(headers)})).await;
    }
}

impl CdpContext {
    pub fn browser(&self) -> Arc<CdpBrowser> {
        self.browser.upgrade().expect("CdpBrowser vivo enquanto o contexto existe")
    }

    pub async fn new_page(&self) -> Result<CdpPage, String> {
        self.browser().create_page(self).await
    }

    pub fn pages(&self) -> Vec<CdpPage> {
        self.pages.lock().unwrap().iter().filter(|p| !p.is_closed()).cloned().collect()
    }

    pub fn is_closed(&self) -> bool {
        if *self.disposed.lock().unwrap() {
            return true;
        }
        if self.browser().is_closed() {
            return true;
        }
        *self.ever_had_page.lock().unwrap() && self.pages().is_empty()
    }

    pub async fn expose_binding(&self, name: &str, handler: BindingHandler) -> Result<(), String> {
        self.bindings.lock().unwrap().insert(name.to_string(), handler.clone());
        for page in self.pages() {
            let _ = page.expose_binding(name, handler.clone()).await;
        }
        Ok(())
    }

    pub async fn add_init_script(&self, source: &str) {
        self.init_scripts.lock().unwrap().push(source.to_string());
        for page in self.pages() {
            let _ = page.add_init_script(source).await;
        }
    }

    pub async fn close(&self) {
        *self.disposed.lock().unwrap() = true;
        if self.persistent {
            self.browser().close().await;
            return;
        }
        for page in self.pages() {
            page.close().await;
        }
        if let Some(id) = &self.browser_context_id {
            let _ = self
                .browser()
                .client
                .send("Target.disposeBrowserContext", json!({"browserContextId": id}), None)
                .await;
        }
        let self_ptr = self as *const CdpContext;
        if let Some(browser) = self.browser.upgrade() {
            browser.contexts.lock().unwrap().retain(|c| Arc::as_ptr(c) != self_ptr);
        }
    }

    async fn restore_storage_state(&self, state: &Value) -> Result<(), String> {
        if let Some(cookies) = state.get("cookies").and_then(|c| c.as_array()) {
            let converted: Vec<Value> = cookies.iter().filter_map(playwright_cookie_to_cdp).collect();
            if !converted.is_empty() {
                let mut params = json!({"cookies": converted});
                if let Some(id) = &self.browser_context_id {
                    params["browserContextId"] = json!(id);
                }
                let _ = self.browser().client.send("Storage.setCookies", params, None).await;
            }
        }
        if let Some(origins) = state.get("origins").and_then(|o| o.as_array()) {
            let mut restore = self.restore_origins.lock().unwrap();
            for origin in origins {
                let Some(origin_str) = origin.get("origin").and_then(|o| o.as_str()) else { continue };
                if origin_of(origin_str).as_deref() != Some(origin_str) { continue; }
                let items: Vec<(String, String)> = origin
                    .get("localStorage")
                    .and_then(|l| l.as_array())
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|e| {
                                Some((
                                    e.get("name")?.as_str()?.to_string(),
                                    e.get("value")?.as_str()?.to_string(),
                                ))
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                if !items.is_empty() {
                    restore.push((origin_str.to_string(), items));
                }
            }
            let mut visited = self.visited_origins.lock().unwrap();
            for origin in origins.iter().filter_map(|o| o.get("origin").and_then(|v| v.as_str())) {
                if origin_of(origin).as_deref() == Some(origin) && !visited.iter().any(|v| v == origin) {
                    visited.push(origin.to_string());
                }
            }
        }
        Ok(())
    }

    pub async fn storage_state(&self) -> Result<Value, String> {
        let mut cookies_params = json!({});
        if let Some(id) = &self.browser_context_id {
            cookies_params["browserContextId"] = json!(id);
        }
        let cookies_result = self.browser().client.send("Storage.getCookies", cookies_params, None).await?;
        let cookies: Vec<Value> = cookies_result
            .get("cookies")
            .and_then(|c| c.as_array())
            .map(|arr| arr.iter().filter_map(cdp_cookie_to_playwright).collect())
            .unwrap_or_default();

        let mut origins: Vec<Value> = Vec::new();
        let visited = self.visited_origins.lock().unwrap().clone();
        for origin in &visited {
            let local = self.dump_local_storage(origin).await;
            origins.push(json!({"origin": origin, "localStorage": local}));
        }
        Ok(json!({"cookies": cookies, "origins": origins}))
    }

    async fn dump_local_storage(&self, origin: &str) -> Vec<Value> {
        let dump_js = "(() => { const out = []; for (let i = 0; i < localStorage.length; i++) { const k = localStorage.key(i); out.push({name: k, value: localStorage.getItem(k)}); } return out; })()";
        for page in self.pages() {
            if origin_of(&page.url().await).as_deref() == Some(origin) {
                if let Ok(v) = page.evaluate(dump_js).await {
                    if let Some(arr) = v.as_array() {
                        return arr.clone();
                    }
                }
            }
        }
        // Persisting a session must not navigate a new tab to every saved origin.
        self.restore_origins.lock().unwrap().iter()
            .find(|(saved, _)| saved == origin)
            .map(|(_, entries)| entries.iter().map(|(name, value)| json!({"name":name,"value":value})).collect())
            .unwrap_or_default()
    }
}

/// Cookies de sensor de bot (Akamai) e de WAF: são gerados pela sessão do
/// navegador e o servidor os valida contra a impressão digital dela.
/// Restaurar o par salvo de outra sessão faz o servidor derrubar o stream
/// HTTP/2 na primeira navegação (ERR_HTTP2_PROTOCOL_ERROR). Eles são
/// reemitidos pelo servidor na navegação, por isso ficam de fora do restore.
const SENSOR_COOKIE_NAMES: &[&str] = &["ak_bmsc", "bm_sv", "_abck", "bm_sz", "bm_lso", "aws-waf-token"];

fn playwright_cookie_to_cdp(cookie: &Value) -> Option<Value> {
    let name = cookie.get("name")?.as_str()?;
    if SENSOR_COOKIE_NAMES.contains(&name) {
        return None;
    }
    let value = cookie.get("value")?.as_str()?;
    let mut out = json!({
        "name": name,
        "value": value,
        "domain": cookie.get("domain").and_then(|v| v.as_str()).unwrap_or(""),
        "path": cookie.get("path").and_then(|v| v.as_str()).unwrap_or("/"),
        "secure": cookie.get("secure").and_then(|v| v.as_bool()).unwrap_or(false),
        "httpOnly": cookie.get("httpOnly").and_then(|v| v.as_bool()).unwrap_or(false),
    });
    match cookie.get("expires").and_then(|v| v.as_i64()) {
        Some(-1) | None => {
            out["session"] = json!(true);
        }
        Some(exp) => {
            out["expires"] = json!(exp);
        }
    }
    if let Some(same) = cookie.get("sameSite").and_then(|v| v.as_str()) {
        out["sameSite"] = json!(same);
    }
    Some(out)
}

fn cdp_cookie_to_playwright(cookie: &Value) -> Option<Value> {
    let name = cookie.get("name")?.as_str()?;
    let value = cookie.get("value")?.as_str()?;
    let expires = match cookie.get("expires").and_then(|v| v.as_f64()) {
        Some(v) if v > 0.0 => v as i64,
        _ => -1,
    };
    let mut out = json!({
        "name": name,
        "value": value,
        "domain": cookie.get("domain").and_then(|v| v.as_str()).unwrap_or(""),
        "path": cookie.get("path").and_then(|v| v.as_str()).unwrap_or("/"),
        "expires": expires,
        "httpOnly": cookie.get("httpOnly").and_then(|v| v.as_bool()).unwrap_or(false),
        "secure": cookie.get("secure").and_then(|v| v.as_bool()).unwrap_or(false),
    });
    if let Some(same) = cookie.get("sameSite").and_then(|v| v.as_str()) {
        out["sameSite"] = json!(same);
    }
    Some(out)
}

async fn read_devtools_url(stderr: tokio::process::ChildStderr) -> Result<String, String> {
    let mut lines = BufReader::new(stderr).lines();
    let read = tokio::time::timeout(std::time::Duration::from_secs(25), async {
        while let Some(line) = lines.next_line().await.map_err(|e| e.to_string())? {
            if let Some(idx) = line.find("DevTools listening on ") {
                return Ok::<String, String>(line[idx + "DevTools listening on ".len()..].trim().to_string());
            }
        }
        Err("Chromium encerrou antes de expor o DevTools".to_string())
    })
    .await;
    match read {
        Ok(Ok(url)) => Ok(url),
        Ok(Err(e)) => Err(e),
        Err(_) => Err("tempo esgotado aguardando o Chromium".to_string()),
    }
}

pub fn proxy_server_string(proxy: &ProxyConfig) -> String {
    if proxy.server == "http://per-context" {
        return String::new();
    }
    // Chromium aceita credenciais embutidas na URL do --proxy-server.
    if let (Some(user), Some(pass)) = (&proxy.username, &proxy.password) {
        if let Ok(mut url) = url::Url::parse(&proxy.server) {
            let _ = url.set_username(user);
            let _ = url.set_password(Some(pass));
            return url.to_string().trim_end_matches('/').to_string();
        }
    }
    proxy.server.clone()
}

pub fn temp_user_data_dir(prefix: &str) -> PathBuf {
    use rand::Rng;
    let suffix: u64 = rand::rng().random();
    std::env::temp_dir().join(format!("{prefix}{suffix}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restore_filtra_cookies_de_sensor() {
        for name in SENSOR_COOKIE_NAMES {
            let cookie = json!({"name": name, "value": "x", "domain": ".nvidia.com", "path": "/"});
            assert!(playwright_cookie_to_cdp(&cookie).is_none(), "{name} deveria ser filtrado");
        }
        let auth = json!({"name": "__ngc_ui", "value": "abc", "domain": ".nvidia.com", "path": "/", "expires": -1, "sameSite": "Lax"});
        let converted = playwright_cookie_to_cdp(&auth).expect("cookie de auth passa");
        assert_eq!(converted["name"], "__ngc_ui");
        assert_eq!(converted["sameSite"], "Lax");
    }
}

impl Drop for CdpBrowser {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.lock().unwrap().take() {
            // O Chromium é líder do próprio grupo (process_group(0)):
            // matar o grupo leva renderers/GPU junto em vez de órfãos.
            #[cfg(unix)]
            {
                let pid = child.id();
                if let Some(pid) = pid {
                    unsafe {
                        libc::killpg(pid as libc::pid_t, libc::SIGKILL);
                    }
                }
            }
            let _ = child.start_kill();
        }
    }
}
