//! Página CDP: navegação, evaluate, bindings e localizadores — superfície
//! mínima equivalente à usada via Playwright em `page.ts`/`session.ts`.

use super::client::CdpClient;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub type BindingHandler = Arc<dyn Fn(Value) + Send + Sync>;

const LOCATOR_PRELUDE: &str = r#"
const __vis = el => { const r = el.getBoundingClientRect(); const s = getComputedStyle(el); return r.width > 0 && r.height > 0 && s.display !== 'none' && s.visibility !== 'hidden'; };
const __role = el => { const r = el.getAttribute('role'); if (r) return r; const t = el.tagName.toLowerCase(); if (t === 'button') return 'button'; if (t === 'textarea') return 'textbox'; if (t === 'input') { const ty = (el.getAttribute('type') || 'text').toLowerCase(); return ['text','search','email','url','tel','password'].includes(ty) ? 'textbox' : ty; } if (t === 'a' && el.hasAttribute('href')) return 'link'; if (t === 'select') return 'combobox'; if (/^h[1-6]$/.test(t)) return 'heading'; if (t === 'img') return 'img'; return ''; };
const __norm = s => (s || '').replace(/\s+/g, ' ').trim();
const __acc = el => { const al = el.getAttribute('aria-label'); if (al) return al; const lab = el.getAttribute('aria-labelledby'); if (lab) { const parts = lab.split(/\s+/).map(id => document.getElementById(id)?.textContent || '').join(' '); if (parts.trim()) return parts; } const t = el.tagName.toLowerCase(); if (t === 'input' || t === 'textarea') return el.getAttribute('placeholder') || ''; return el.innerText || el.textContent || ''; };
"#;

#[derive(Debug, Clone, PartialEq)]
pub enum Locator {
    Css(String),
    Predicate(String),
}

impl Locator {
    pub fn css(sel: &str) -> Locator {
        Locator::Css(sel.to_string())
    }
    pub fn role(role: &str, name: Option<&str>, exact: bool) -> Locator {
        let name_check = match name {
            None => "true".to_string(),
            Some(n) if exact => format!("__norm(__acc(el)) === {}", json!(n)),
            Some(n) => format!(
                "__norm(__acc(el)).toLowerCase().includes({})",
                json!(n.to_lowercase())
            ),
        };
        Locator::Predicate(format!("el => __role(el) === {} && {}", json!(role), name_check))
    }
    pub fn role_regex(role: &str, pattern_js: &str) -> Locator {
        Locator::Predicate(format!(
            "el => __role(el) === {} && new RegExp({}, 'i').test(__acc(el))",
            json!(role),
            json!(pattern_js)
        ))
    }
    pub fn css_has_text(sel: &str, pattern_js: &str) -> Locator {
        Locator::Predicate(format!(
            "el => el.matches({}) && new RegExp({}).test(el.innerText || el.textContent || '')",
            json!(sel),
            json!(pattern_js)
        ))
    }
    pub fn aria_label(value: &str) -> Locator {
        Locator::Predicate(format!("el => el.getAttribute('aria-label') === {}", json!(value)))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WaitState {
    Visible,
    Attached,
    Hidden,
}

pub struct CdpPageInner {
    pub client: Arc<CdpClient>,
    pub session_id: String,
    pub target_id: String,
    pub browser_context_id: Option<String>,
    pub closed: Mutex<bool>,
    pub current_url: Mutex<String>,
    pub bindings: Mutex<HashMap<String, BindingHandler>>,
    pub predict_handler: Mutex<Option<Arc<dyn Fn() + Send + Sync>>>,
    pub last_predict: Mutex<Option<PredictObservation>>,
    pub frame_contexts: Mutex<HashMap<String, i64>>,
}

#[derive(Debug, Clone, Default)]
pub struct PredictObservation {
    pub request_id: String,
    pub status: Option<i64>,
    pub headers: HashMap<String, String>,
    pub finished: bool,
    pub failed: Option<String>,
}

#[derive(Clone)]
pub struct CdpPage(pub Arc<CdpPageInner>);

impl CdpPage {
    pub fn new(client: Arc<CdpClient>, session_id: String, target_id: String, browser_context_id: Option<String>) -> Self {
        CdpPage(Arc::new(CdpPageInner {
            client,
            session_id,
            target_id,
            browser_context_id,
            closed: Mutex::new(false),
            current_url: Mutex::new("about:blank".to_string()),
            bindings: Mutex::new(HashMap::new()),
            predict_handler: Mutex::new(None),
            last_predict: Mutex::new(None),
            frame_contexts: Mutex::new(HashMap::new()),
        }))
    }

    pub fn session_id(&self) -> &str {
        &self.0.session_id
    }
    pub fn target_id(&self) -> &str {
        &self.0.target_id
    }
    pub fn is_closed(&self) -> bool {
        // Além do detach dirigido por evento: com o Chromium morto (kill,
        // janela fechada), o evento nunca chega — a conexão encerrada é a
        // fonte de verdade que destrava esperas como wait_for_locator.
        *self.0.closed.lock().unwrap() || self.0.client.is_closed()
    }
    pub fn mark_closed(&self) {
        *self.0.closed.lock().unwrap() = true;
    }
    pub fn set_url(&self, url: String) {
        *self.0.current_url.lock().unwrap() = url;
    }

    async fn call(&self, method: &str, params: Value) -> Result<Value, String> {
        self.0.client.send(method, params, Some(&self.0.session_id)).await
    }

    pub async fn evaluate(&self, expression: &str) -> Result<Value, String> {
        if self.is_closed() {
            return Err("Target closed".to_string());
        }
        let result = self
            .call(
                "Runtime.evaluate",
                json!({"expression": expression, "returnByValue": true, "awaitPromise": true}),
            )
            .await?;
        if let Some(exception) = result.get("exceptionDetails") {
            let text = exception
                .get("exception")
                .and_then(|e| e.get("description"))
                .and_then(|d| d.as_str())
                .or_else(|| exception.get("text").and_then(|t| t.as_str()))
                .unwrap_or("erro de avaliação JS")
                .to_string();
            return Err(text);
        }
        Ok(result.get("result").and_then(|r| r.get("value")).cloned().unwrap_or(Value::Null))
    }

    pub async fn evaluate_fn(&self, fn_source: &str, arg: &Value) -> Result<Value, String> {
        let expr = format!("({})({})", fn_source, serde_json::to_string(arg).unwrap_or_default());
        self.evaluate(&expr).await
    }

    pub async fn goto(&self, url: &str, timeout_ms: i64) -> Result<(), String> {
        let result = self.call("Page.navigate", json!({"url": url})).await?;
        if let Some(err) = result.get("errorText").and_then(|e| e.as_str()) {
            if !err.is_empty() {
                return Err(format!("net::ERR_{err}"));
            }
        }
        self.set_url(url.to_string());
        let deadline = std::time::Instant::now() + Duration::from_millis(timeout_ms.max(1) as u64);
        loop {
            if self.is_closed() {
                return Err("Target closed".to_string());
            }
            match self.evaluate("document.readyState").await {
                Ok(v) => {
                    if v == json!("interactive") || v == json!("complete") {
                        return Ok(());
                    }
                }
                Err(e) => {
                    if e.contains("Target closed") || e.contains("Inspected target navigated") || e.contains("Cannot find context") {
                        // navegação em curso: continua esperando
                    } else if std::time::Instant::now() >= deadline {
                        return Err(format!("Timeout {timeout_ms}ms aguardando navegação"));
                    }
                }
            }
            if std::time::Instant::now() >= deadline {
                return Err(format!("Timeout {timeout_ms}ms aguardando navegação"));
            }
            tokio::time::sleep(Duration::from_millis(80)).await;
        }
    }

    pub async fn url(&self) -> String {
        match self.evaluate("location.href").await {
            Ok(Value::String(s)) => {
                self.set_url(s.clone());
                s
            }
            _ => self.0.current_url.lock().unwrap().clone(),
        }
    }

    pub async fn title(&self) -> String {
        self.evaluate("document.title")
            .await
            .ok()
            .and_then(|v| v.as_str().map(|s| s.to_string()))
            .unwrap_or_default()
    }

    pub async fn close(&self) {
        self.mark_closed();
        let _ = self
            .0
            .client
            .send("Target.closeTarget", json!({"targetId": self.0.target_id}), None)
            .await;
    }

    pub async fn add_init_script(&self, source: &str) -> Result<(), String> {
        self.call("Page.addScriptToEvaluateOnNewDocument", json!({"source": source})).await?;
        Ok(())
    }

    pub async fn expose_binding(&self, name: &str, handler: BindingHandler) -> Result<(), String> {
        let previous = self.0.bindings.lock().unwrap().insert(name.to_string(), handler);
        if previous.is_none() {
            if let Err(error) = self.call("Runtime.addBinding", json!({"name": name})).await {
                self.0.bindings.lock().unwrap().remove(name);
                return Err(error);
            }
        }
        Ok(())
    }

    pub fn dispatch_binding(&self, name: &str, payload: &str) {
        let parsed: Value = serde_json::from_str(payload).unwrap_or_else(|_| Value::String(payload.to_string()));
        if let Some(handler) = self.0.bindings.lock().unwrap().get(name).cloned() {
            handler(parsed);
        }
    }

    pub fn set_predict_handler(&self, handler: Arc<dyn Fn() + Send + Sync>) {
        *self.0.predict_handler.lock().unwrap() = Some(handler);
    }

    pub fn clear_predict_handler(&self) {
        self.0.predict_handler.lock().unwrap().take();
    }

    pub fn fire_predict(&self) {
        if let Some(handler) = self.0.predict_handler.lock().unwrap().clone() {
            handler();
        }
    }

    fn locator_query_js(&self, locator: &Locator, mode: &str) -> String {
        match locator {
            Locator::Css(sel) => format!(
                "(() => {{ const els = [...document.querySelectorAll({})]; {} return {}; }})()",
                json!(sel),
                LOCATOR_PRELUDE,
                mode
            ),
            Locator::Predicate(pred) => format!(
                "(() => {{ {} const __pred = {}; const els = [...document.querySelectorAll('*')].filter(__pred); return {}; }})()",
                LOCATOR_PRELUDE, pred, mode
            ),
        }
    }

    pub async fn locator_count(&self, locator: &Locator) -> usize {
        let expr = self.locator_query_js(locator, "els.length");
        self.evaluate(&expr).await.ok().and_then(|v| v.as_i64()).unwrap_or(0) as usize
    }

    pub async fn locator_is_visible(&self, locator: &Locator) -> bool {
        let expr = self.locator_query_js(locator, "els.length > 0 && __vis(els[0])");
        self.evaluate(&expr).await.ok() == Some(Value::Bool(true))
    }

    pub async fn wait_for_locator(&self, locator: &Locator, state: WaitState, timeout_ms: i64) -> Result<(), String> {
        let deadline = std::time::Instant::now() + Duration::from_millis(timeout_ms.max(1) as u64);
        loop {
            let ok = match state {
                WaitState::Attached => self.locator_count(locator).await > 0,
                WaitState::Visible => self.locator_is_visible(locator).await,
                WaitState::Hidden => {
                    self.locator_count(locator).await == 0 || !self.locator_is_visible(locator).await
                }
            };
            if ok {
                return Ok(());
            }
            if self.is_closed() {
                return Err("Target closed".to_string());
            }
            if std::time::Instant::now() >= deadline {
                return Err(format!("Timeout {timeout_ms}ms aguardando elemento"));
            }
            tokio::time::sleep(Duration::from_millis(90)).await;
        }
    }

    pub async fn locator_bounding_box(&self, locator: &Locator) -> Option<(f64, f64, f64, f64)> {
        let expr = self.locator_query_js(
            locator,
            "els.length ? (() => { const r = els[0].getBoundingClientRect(); return {x:r.x,y:r.y,width:r.width,height:r.height}; })() : null",
        );
        let v = self.evaluate(&expr).await.ok()?;
        Some((
            v.get("x")?.as_f64()?,
            v.get("y")?.as_f64()?,
            v.get("width")?.as_f64()?,
            v.get("height")?.as_f64()?,
        ))
    }

    pub async fn locator_click(&self, locator: &Locator, timeout_ms: i64) -> Result<(), String> {
        let deadline = std::time::Instant::now() + Duration::from_millis(timeout_ms.max(1) as u64);
        // Match Playwright actionability: a dispatched mouse event alone does not
        // mean the intended button received it.
        let hit_test = r#"el => {
            if (el.matches(':disabled') || el.closest('[aria-disabled="true"]')) return null;
            el.scrollIntoView({block: 'center', inline: 'center', behavior: 'instant'});
            const r = el.getBoundingClientRect();
            const x = r.left + r.width / 2, y = r.top + r.height / 2;
            return el.contains(document.elementFromPoint(x, y)) ? [x, y] : null;
        }"#;
        loop {
            let point = self.evaluate_with_locator(locator, hit_test).await?;
            if let (Some(x), Some(y)) = (point[0].as_f64(), point[1].as_f64()) {
                for kind in ["mousePressed", "mouseReleased"] {
                    self.call(
                        "Input.dispatchMouseEvent",
                        json!({"type": kind, "x": x, "y": y, "button": "left", "clickCount": 1}),
                    )
                    .await?;
                }
                return Ok(());
            }
            if std::time::Instant::now() >= deadline {
                return Err(format!("Timeout {timeout_ms}ms aguardando elemento clicável"));
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    pub async fn evaluate_with_locator(&self, locator: &Locator, fn_source: &str) -> Result<Value, String> {
        let mode = format!("els.length ? ({})({}) : null", fn_source, "els[0]");
        let expr = self.locator_query_js(locator, &mode);
        self.evaluate(&expr).await
    }

    pub async fn locator_fill(&self, locator: &Locator, text: &str, timeout_ms: i64) -> Result<(), String> {
        self.wait_for_locator(locator, WaitState::Attached, timeout_ms).await?;
        let fill_js = format!(
            "el => {{ el.focus(); const t = {}; const isCE = el.isContentEditable; if (!isCE && 'value' in el) {{ const proto = el.tagName === 'TEXTAREA' ? HTMLTextAreaElement.prototype : HTMLInputElement.prototype; const setter = Object.getOwnPropertyDescriptor(proto, 'value')?.set; if (setter) setter.call(el, t); else el.value = t; el.dispatchEvent(new Event('input', {{bubbles: true}})); el.dispatchEvent(new Event('change', {{bubbles: true}})); }} else if (isCE) {{ document.execCommand('selectAll', false, null); }} return isCE; }}",
            json!(text)
        );
        let was_ce = self.evaluate_with_locator(locator, &fill_js).await?;
        if was_ce == Value::Bool(true) {
            self.call("Input.insertText", json!({"text": text})).await?;
        }
        Ok(())
    }

    pub async fn locator_input_value(&self, locator: &Locator) -> String {
        let expr = self.locator_query_js(
            locator,
            "els.length ? ('value' in els[0] ? String(els[0].value ?? '') : (els[0].isContentEditable ? (els[0].innerText || '') : (els[0].textContent || ''))) : ''",
        );
        self.evaluate(&expr)
            .await
            .ok()
            .and_then(|v| v.as_str().map(|s| s.to_string()))
            .unwrap_or_default()
    }

    pub async fn locator_is_enabled(&self, locator: &Locator) -> bool {
        let expr = self.locator_query_js(
            locator,
            "els.length ? (!els[0].disabled && els[0].getAttribute('aria-disabled') !== 'true') : false",
        );
        self.evaluate(&expr).await.ok() == Some(Value::Bool(true))
    }

    pub async fn locator_check(&self, locator: &Locator, timeout_ms: i64) -> Result<(), String> {
        self.wait_for_locator_settings(locator, timeout_ms).await?;
        let expr = self.locator_query_js(
            locator,
            "els.length ? (els[0].getAttribute('aria-checked') ?? els[0].checked ?? null) : null",
        );
        let checked = self.evaluate(&expr).await.unwrap_or(Value::Null);
        let is_checked = checked == Value::Bool(true) || checked == json!("true");
        if !is_checked {
            self.locator_click(locator, timeout_ms).await?;
        }
        Ok(())
    }

    async fn wait_for_locator_settings(&self, locator: &Locator, timeout_ms: i64) -> Result<(), String> {
        self.wait_for_locator(locator, WaitState::Visible, timeout_ms).await
    }

    pub async fn locator_select_option(&self, locator: &Locator, value: &str, timeout_ms: i64) -> Result<(), String> {
        self.wait_for_locator(locator, WaitState::Attached, timeout_ms).await?;
        let js = format!(
            "el => {{ el.value = {}; el.dispatchEvent(new Event('input', {{bubbles: true}})); el.dispatchEvent(new Event('change', {{bubbles: true}})); }}",
            json!(value)
        );
        self.evaluate_with_locator(locator, &js).await.map(|_| ())
    }

    pub async fn locator_press_sequentially(&self, locator: &Locator, text: &str, timeout_ms: i64, delay_ms: i64) -> Result<(), String> {
        self.locator_click(locator, timeout_ms.min(10_000)).await?;
        let _ = self.locator_fill(locator, "", 5_000).await;
        for chunk in text.chars() {
            let mut buf = [0u8; 4];
            let s = chunk.encode_utf8(&mut buf).to_string();
            self.call("Input.insertText", json!({"text": s})).await?;
            if delay_ms > 0 {
                tokio::time::sleep(Duration::from_millis(delay_ms as u64)).await;
            }
        }
        Ok(())
    }

    pub async fn locator_press(&self, locator: &Locator, key: &str, timeout_ms: i64) -> Result<(), String> {
        self.wait_for_locator(locator, WaitState::Attached, timeout_ms).await?;
        let _ = self.locator_click(locator, timeout_ms.min(10_000)).await;
        self.press_key(key).await
    }

    pub async fn press_key(&self, key: &str) -> Result<(), String> {
        let (vk, code) = match key {
            "Enter" => (13, "Enter"),
            "Escape" => (27, "Escape"),
            "Tab" => (9, "Tab"),
            "Backspace" => (8, "Backspace"),
            " " | "Space" => (32, "Space"),
            other => {
                if other.chars().count() == 1 {
                    let c = other.chars().next().unwrap();
                    self.call("Input.insertText", json!({"text": other})).await?;
                    return Ok(());
                }
                (0, other)
            }
        };
        let _ = code;
        for kind in ["keyDown", "keyUp"] {
            self.call(
                "Input.dispatchKeyEvent",
                json!({"type": kind, "key": key, "code": code, "windowsVirtualKeyCode": vk, "nativeVirtualKeyCode": vk}),
            )
            .await?;
        }
        Ok(())
    }

    pub async fn locator_blur(&self, locator: &Locator) {
        let _ = self.evaluate_with_locator(locator, "el => el.blur()").await;
    }

    pub async fn wait_for_function(&self, expression: &str, timeout_ms: i64) -> bool {
        let deadline = std::time::Instant::now() + Duration::from_millis(timeout_ms.max(1) as u64);
        loop {
            if self.evaluate(expression).await.map(|v| !matches!(v, Value::Null | Value::Bool(false))).unwrap_or(false) {
                return true;
            }
            if std::time::Instant::now() >= deadline {
                return false;
            }
            tokio::time::sleep(Duration::from_millis(90)).await;
        }
    }

    pub async fn scroll_into_view(&self, locator: &Locator) {
        let _ = self
            .evaluate_with_locator(locator, "el => el.scrollIntoView({block: 'center'})")
            .await;
    }

    pub async fn screenshot_png(&self) -> Result<Vec<u8>, String> {
        let result = self.call("Page.captureScreenshot", json!({"format": "png"})).await?;
        let data = result.get("data").and_then(|d| d.as_str()).unwrap_or("");
        use base64::Engine;
        base64::engine::general_purpose::STANDARD.decode(data).map_err(|e| e.to_string())
    }

    pub(crate) async fn call_raw(&self, method: &str, params: Value) -> Result<Value, String> {
        self.call(method, params).await
    }

    pub fn last_predict(&self) -> Option<PredictObservation> {
        self.0.last_predict.lock().unwrap().clone()
    }

    pub fn note_predict_request(&self, request_id: &str) {
        *self.0.last_predict.lock().unwrap() = Some(PredictObservation {
            request_id: request_id.to_string(),
            ..Default::default()
        });
    }

    pub fn note_predict_response(&self, request_id: &str, status: i64, headers: HashMap<String, String>) {
        let mut guard = self.0.last_predict.lock().unwrap();
        if let Some(obs) = guard.as_mut() {
            if obs.request_id == request_id {
                obs.status = Some(status);
                obs.headers = headers;
            }
        }
    }

    pub fn note_predict_finished(&self, request_id: &str) {
        let mut guard = self.0.last_predict.lock().unwrap();
        if let Some(obs) = guard.as_mut() {
            if obs.request_id == request_id {
                obs.finished = true;
            }
        }
    }

    pub fn note_predict_failed(&self, request_id: &str, error_text: &str) {
        let mut guard = self.0.last_predict.lock().unwrap();
        if let Some(obs) = guard.as_mut() {
            if obs.request_id == request_id {
                obs.finished = true;
                obs.failed = Some(error_text.to_string());
            }
        }
    }

    pub async fn predict_response_body(&self, request_id: &str) -> Result<String, String> {
        let result = self.call("Network.getResponseBody", json!({"requestId": request_id})).await?;
        let body = result.get("body").and_then(|b| b.as_str()).unwrap_or("").to_string();
        let encoded = result.get("base64Encoded").and_then(|b| b.as_bool()).unwrap_or(false);
        if encoded {
            use base64::Engine;
            let bytes = base64::engine::general_purpose::STANDARD
                .decode(body.as_bytes())
                .map_err(|e| e.to_string())?;
            Ok(String::from_utf8_lossy(&bytes).into_owned())
        } else {
            Ok(body)
        }
    }

    pub fn frame_contexts(&self) -> HashMap<String, i64> {
        self.0.frame_contexts.lock().unwrap().clone()
    }

    pub async fn evaluate_in_context(&self, context_id: i64, expression: &str) -> Result<Value, String> {
        if self.is_closed() {
            return Err("Target closed".to_string());
        }
        let result = self
            .call(
                "Runtime.evaluate",
                json!({"expression": expression, "returnByValue": true, "awaitPromise": true, "contextId": context_id}),
            )
            .await?;
        if let Some(exception) = result.get("exceptionDetails") {
            let text = exception
                .get("exception")
                .and_then(|e| e.get("description"))
                .and_then(|d| d.as_str())
                .or_else(|| exception.get("text").and_then(|t| t.as_str()))
                .unwrap_or("erro de avaliação JS")
                .to_string();
            return Err(text);
        }
        Ok(result.get("result").and_then(|r| r.get("value")).cloned().unwrap_or(Value::Null))
    }
}
