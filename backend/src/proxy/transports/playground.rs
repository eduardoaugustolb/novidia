//! Transporte Playground via Chromium/CDP — port de
//! `backend/proxy/transports/playground.ts`.

use crate::models::{playground_page_for_model, AnyModel};
use crate::playground::cdp::{CdpContext, CdpPage, Locator};
use crate::playground::page::{accept_consent, submit_prompt};
use crate::proxy::config::{integer, LiveSetting};
use crate::proxy::errors::UpstreamError;
use crate::proxy::signal::abort_error;
use crate::proxy::generation::StepStream;
use crate::proxy::signal::AbortSignal;
use crate::proxy::sse::SseParser;
use crate::proxy::types::{Step, TimingBreakdown, TimingPageMode};
use async_trait::async_trait;
use futures::StreamExt;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use tokio::sync::mpsc;

pub type SettingsFn = Arc<dyn Fn(LiveSetting) -> Option<String> + Send + Sync>;

pub fn env_settings(id: LiveSetting) -> Option<String> {
    crate::proxy::config::read_environment_setting(id)
}

pub fn default_settings() -> SettingsFn {
    Arc::new(env_settings)
}

#[async_trait]
pub trait BrowserSourcePort: Send + Sync {
    async fn launch(&self, signal: &AbortSignal) -> Result<Arc<CdpContext>, String>;
    async fn persist(&self, context: &CdpContext) -> Result<(), String>;
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

/* ------------------------------------------------------------------ *
 * Captura incremental dentro da página
 *
 * O TAP instrumenta o fetch do Playground: recebe o nosso payload, entrega
 * uma cópia intacta ao site e empurra os bytes do SSE ao proxy em tempo
 * real. No CDP o binding exige um único argumento string, então as
 * mensagens são serializadas em JSON.
 * ------------------------------------------------------------------ */

pub const TAP: &str = r#"(payloadJson) => {
  window.__aureaPayload = payloadJson ? JSON.parse(payloadJson) : null;
  if (window.__aureaTapInstalled) return;
  window.__aureaTapInstalled = true;
  const original = window.fetch;
  let reporting = Promise.resolve();
  const report = (message) => {
    reporting = reporting.then(() => {
      if (typeof window.__aurea === "function") return window.__aurea(JSON.stringify(message));
    }).catch(() => {});
  };
  window.fetch = async function (input, init) {
    let url = "";
    try { url = typeof input === "string" ? input : (input && input.url) || ""; } catch (error) { url = ""; }
    const method = String((init && init.method) || (input && input.method) || "GET").toUpperCase();
    if (method !== "POST" || url.indexOf("/v2/predict/") === -1) return original.apply(this, arguments);
    const payload = window.__aureaPayload;
    if (!payload) return original.apply(this, arguments);
    let originalBody = {};
    try { originalBody = typeof init.body === "string" ? JSON.parse(init.body) : {}; } catch (error) { originalBody = {}; }
    if (!payload.tools) { delete originalBody.tools; delete originalBody.tool_choice; }
    const body = JSON.stringify({ ...originalBody, ...payload });
    let response;
    try {
      response = await original.call(this, input, Object.assign({}, init, { body }));
    } catch (error) {
      report({ type: "fail", message: String((error && error.message) || error) });
      throw error;
    }
    report({ type: "res", status: response.status, headers: {
      "content-type": response.headers.get("content-type") || "",
      "retry-after": response.headers.get("retry-after") || "",
    } });
    if (!response.body) {
      report({ type: "end" });
      return response;
    }
    if (!response.ok) {
      try {
        const text = await response.text();
        report({ type: "data", text });
        report({ type: "end" });
        return new Response(text, { status: response.status, statusText: response.statusText, headers: response.headers });
      } catch (error) {
        report({ type: "fail" });
        throw error;
      }
    }
    const pair = response.body.tee();
    (async () => {
      const reader = pair[1].getReader();
      const decoder = new TextDecoder();
      for (;;) {
        const chunk = await reader.read();
        if (chunk.done) break;
        report({ type: "data", text: decoder.decode(chunk.value, { stream: true }) });
      }
      report({ type: "end" });
    })().catch((error) => report({ type: "fail", message: String((error && error.message) || error) }));
    return new Response(pair[0], { status: response.status, statusText: response.statusText, headers: response.headers });
  };
}"#;

fn chat_text(input: &Value) -> String {
    let empty: Vec<Value> = Vec::new();
    let messages = input.get("messages").and_then(|m| m.as_array()).unwrap_or(&empty);
    let last_user = messages.iter().rev().find(|m| m.get("role").and_then(|r| r.as_str()) == Some("user"));
    let content = match last_user.and_then(|m| m.get("content")) {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Array(parts)) => parts
            .iter()
            .filter(|p| p.get("type").and_then(|t| t.as_str()) == Some("text"))
            .map(|p| match p.get("text") {
                Some(Value::String(s)) => s.clone(),
                Some(other) => other.to_string(),
                None => String::new(),
            })
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    };
    let trimmed = content.trim();
    let sliced: String = trimmed.chars().take(1000).collect();
    if sliced.is_empty() {
        "Continue.".to_string()
    } else {
        sliced
    }
}

/**
 * Extrai a mensagem de um corpo de erro, que pode ser JSON ou texto puro.
 * O Playground devolve `{detail}` em 4xx e `{error:{message}}` em falhas do stream.
 */
pub fn problem_text(raw: &str) -> String {
    let mut text = raw.trim();
    if let Some(rest) = text.strip_prefix("data:") {
        text = rest.trim();
    }
    if text.is_empty() {
        return String::new();
    }
    match serde_json::from_str::<Value>(text) {
        Ok(body) => {
            let detail = body
                .get("detail")
                .filter(|v| !v.is_null())
                .or_else(|| body.get("error").and_then(|e| e.get("message")))
                .or_else(|| body.get("error").filter(|e| !e.is_null()))
                .or_else(|| body.get("message"))
                .or_else(|| body.get("title"));
            match detail {
                Some(Value::Array(issues)) => issues
                    .iter()
                    .filter_map(|issue| {
                        let msg = issue.get("msg")?.as_str()?;
                        let loc = issue.get("loc").and_then(|l| l.as_array());
                        match loc {
                            Some(parts) => {
                                let joined = parts
                                    .iter()
                                    .map(|p| match p {
                                        Value::String(s) => s.clone(),
                                        other => other.to_string().trim_matches('"').to_string(),
                                    })
                                    .collect::<Vec<_>>()
                                    .join(".");
                                Some(format!("{joined}: {msg}"))
                            }
                            None => Some(msg.to_string()),
                        }
                    })
                    .collect::<Vec<_>>()
                    .join("; ")
                    .chars()
                    .take(300)
                    .collect(),
                Some(Value::String(s)) => s.chars().take(300).collect(),
                _ => String::new(),
            }
        }
        Err(_) => text.chars().take(300).collect(),
    }
}

/* ------------------------------------------------------------------ *
 * Pool de páginas pré-hidratadas
 * ------------------------------------------------------------------ */

pub struct SpareInner {
    result: tokio::sync::watch::Receiver<Option<Result<CdpPage, String>>>,
    pub taken: Mutex<bool>,
    pub timer: Mutex<Option<tokio::task::JoinHandle<()>>>,
}

impl SpareInner {
    fn is_taken(&self) -> bool {
        *self.taken.lock().unwrap()
    }
    fn mark_taken(&self) {
        *self.taken.lock().unwrap() = true;
    }
    fn set_timer(&self, handle: tokio::task::JoinHandle<()>) {
        if let Some(old) = self.timer.lock().unwrap().replace(handle) {
            old.abort();
        }
    }
    fn abort_timer(&self) {
        if let Some(handle) = self.timer.lock().unwrap().take() {
            handle.abort();
        }
    }
}

pub struct Spare {
    pub model: AnyModel,
    pub inner: Arc<SpareInner>,
    pub recycled: bool,
}

struct PoolState {
    by_context: HashMap<usize, Vec<Arc<Spare>>>,
    global: Vec<(usize, Arc<Spare>)>,
    page_reuses: HashMap<String, i64>,
}

impl PoolState {
    fn new() -> Self {
        PoolState {
            by_context: HashMap::new(),
            global: Vec::new(),
            page_reuses: HashMap::new(),
        }
    }
}

static POOL: std::sync::OnceLock<Mutex<PoolState>> = std::sync::OnceLock::new();

fn pool_get() -> std::sync::MutexGuard<'static, PoolState> {
    POOL.get_or_init(|| Mutex::new(PoolState::new())).lock().unwrap()
}

const MAX_PAGE_REUSES: i64 = 20;

fn context_key(context: &CdpContext) -> usize {
    context as *const CdpContext as usize
}

pub fn spare_target(settings: &SettingsFn) -> i64 {
    let value = settings(LiveSetting::WarmPages).and_then(|v| v.trim().parse::<f64>().ok());
    match value {
        Some(v) if v.fract() == 0.0 && v >= 0.0 => (v as i64).min(6),
        _ => 1,
    }
}

/// Limite global de renderers aquecidos somando todas as contas ativas.
pub fn warm_pool_capacity(settings: &SettingsFn) -> i64 {
    let per_context = spare_target(settings);
    if per_context <= 0 {
        return 0;
    }
    if let Some(raw) = settings(LiveSetting::WarmPool) {
        if !raw.trim().is_empty() {
            if let Ok(v) = raw.trim().parse::<f64>() {
                if v.fract() == 0.0 && v >= 0.0 {
                    return (v as i64).min(16);
                }
            }
        }
    }
    per_context.max(2)
}

fn spare_ttl(settings: &SettingsFn) -> i64 {
    match settings(LiveSetting::WarmTtl).and_then(|v| v.trim().parse::<f64>().ok()) {
        Some(v) if v >= 0.0 => v as i64,
        _ => 120_000,
    }
}

fn context_idle_ttl(settings: &SettingsFn) -> i64 {
    if let Some(raw) = settings(LiveSetting::ContextIdleTtl) {
        if !raw.trim().is_empty() {
            if let Ok(v) = raw.trim().parse::<f64>() {
                if v.is_finite() && v >= 0.0 {
                    return v as i64;
                }
            }
        }
    }
    300_000
}

pub fn has_warm_page(context: &CdpContext) -> bool {
    let key = context_key(context);
    pool_get().by_context.get(&key).map(|l| !l.is_empty()).unwrap_or(false)
}

pub fn warm_page_count(context: &CdpContext) -> i64 {
    let key = context_key(context);
    pool_get().by_context.get(&key).map(|l| l.len() as i64).unwrap_or(0)
}

fn remove_spare(context_key: usize, spare: &Arc<Spare>) {
    let mut pool = pool_get();
    if let Some(list) = pool.by_context.get_mut(&context_key) {
        list.retain(|s| !Arc::ptr_eq(s, spare));
    }
    pool.global.retain(|(_, s)| !Arc::ptr_eq(s, spare));
    spare.inner.abort_timer();
}

fn close_spare(context_key: usize, spare: Arc<Spare>) {
    let mut pool = pool_get();
    if spare.inner.is_taken() {
        return;
    }
    if let Some(list) = pool.by_context.get_mut(&context_key) {
        list.retain(|s| !Arc::ptr_eq(s, &spare));
    }
    pool.global.retain(|(_, s)| !Arc::ptr_eq(s, &spare));
    spare.inner.abort_timer();
    drop(pool);
    let inner = spare.inner.clone();
    tokio::spawn(async move {
        let res = inner.result.borrow().clone();
        if let Some(Ok(page)) = res {
            pool_get().page_reuses.remove(page.target_id());
            page.close().await;
        }
    });
}

pub fn close_spares(context: &CdpContext) {
    let key = context_key(context);
    let spares: Vec<Arc<Spare>> = {
        let mut pool = pool_get();
        pool.by_context.remove(&key).unwrap_or_default()
    };
    for spare in spares {
        remove_spare(key, &spare);
        let inner = spare.inner.clone();
        tokio::spawn(async move {
            let res = inner.result.borrow().clone();
            if let Some(Ok(page)) = res {
                pool_get().page_reuses.remove(page.target_id());
                page.close().await;
            }
        });
    }
}

async fn wait_page_ready(page: &CdpPage) {
    let _ = page
        .wait_for_locator(&Locator::role("textbox", Some("chat prompt"), true), crate::playground::cdp::WaitState::Attached, 20_000)
        .await;
    let either = Locator::Predicate(
        "el => el.matches('button[aria-controls=\"tools-side-panel\"]') || (__role(el) === 'button' && __norm(__acc(el)) === 'Send' && !el.disabled)".to_string(),
    );
    let _ = page.wait_for_locator(&either, crate::playground::cdp::WaitState::Attached, 25_000).await;
    let _ = accept_consent(page, 5_000).await;
    let url = page.url().await;
    if let Ok(parsed) = url::Url::parse(&url) {
        if parsed.origin().ascii_serialization() == "https://build.nvidia.com" {
            let _ = page.wait_for_function("typeof window.hcaptcha !== 'undefined'", 5_000).await;
        }
    }
}

/// Deixa até `target` páginas prontas no perfil, respeitando o teto global.
pub fn warm_page(context: &Arc<CdpContext>, model: AnyModel, target: Option<i64>, settings: &SettingsFn) {
    let Some(page_url) = playground_page_for_model(model.as_str()) else {
        return;
    };
    let page_url = page_url.to_string();
    let target = target.unwrap_or_else(|| spare_target(settings));
    let key = context_key(context);
    let pool_limit = warm_pool_capacity(settings);
    {
        let mut pool = pool_get();
        if target <= 0 || pool_limit <= 0 {
            drop(pool);
            close_spares(context);
            return;
        }
        let list = pool.by_context.entry(key).or_default();
        while list.len() as i64 > target {
            let first = list[0].clone();
            drop(pool);
            close_spare(key, first);
            pool = pool_get();
            let list = pool.by_context.entry(key).or_default();
            let _ = list;
            break;
        }
        let list = pool.by_context.entry(key).or_default();
        if list.len() as i64 >= target {
            if list.iter().any(|s| s.model == model) {
                return;
            }
            let first = list[0].clone();
            drop(pool);
            close_spare(key, first);
            pool = pool_get();
        }
        while pool.global.len() as i64 >= pool_limit {
            let (oldest_key, oldest) = pool.global[0].clone();
            drop(pool);
            close_spare(oldest_key, oldest);
            pool = pool_get();
        }
    }

    let (ready, result) = tokio::sync::watch::channel(None);
    let inner = Arc::new(SpareInner { result, taken: Mutex::new(false), timer: Mutex::new(None) });
    let spare = Arc::new(Spare { model, inner: inner.clone(), recycled: false });
    {
        let mut pool = pool_get();
        pool.by_context.entry(key).or_default().push(spare.clone());
        pool.global.push((key, spare.clone()));
    }
    let ctx = context.clone();
    let settings2 = settings.clone();
    tokio::spawn(async move {
        let result: Result<CdpPage, String> = async {
            let page = ctx.new_page().await?;
            let tap_init = format!("({TAP})(null);");
            if let Err(e) = page.add_init_script(&tap_init).await { page.close().await; return Err(e); }
            if let Err(e) = page.goto(&page_url, 30_000).await { page.close().await; return Err(e); }
            wait_page_ready(&page).await;
            Ok(page)
        }
        .await;
        ready.send_replace(Some(result.clone()));
        match &result {
            Ok(page) => {
                let still_listed = {
                    let pool = pool_get();
                    pool.global.iter().any(|(_, item)| Arc::ptr_eq(item, &spare))
                };
                if inner.is_taken() { return; }
                if !still_listed {
                    page.close().await;
                    return;
                }
                let ttl = spare_ttl(&settings2);
                if ttl == 0 {
                    close_spare(key, spare.clone());
                    return;
                }
                let spare2 = spare.clone();
                let handle = tokio::spawn(async move {
                    tokio::time::sleep(std::time::Duration::from_millis(ttl as u64)).await;
                    close_spare(key, spare2);
                });
                spare.inner.set_timer(handle);
            }
            Err(_) => {
                remove_spare(key, &spare);
            }
        }
    });
}

fn recycle_page(context: &Arc<CdpContext>, model: AnyModel, page: CdpPage, settings: &SettingsFn) -> bool {
    let target = spare_target(settings);
    let pool_limit = warm_pool_capacity(settings);
    if target <= 0 || pool_limit <= 0 || page.is_closed() {
        return false;
    }
    let key = context_key(context);
    let target_id = page.target_id().to_string();
    let reuses = {
        let mut pool = pool_get();
        let v = pool.page_reuses.get(&target_id).copied().unwrap_or(0) + 1;
        v
    };
    if reuses > MAX_PAGE_REUSES {
        return false;
    }
    {
        let mut pool = pool_get();
        let list = pool.by_context.entry(key).or_default();
        while list.len() as i64 > target {
            let first = list[0].clone();
            drop(pool);
            close_spare(key, first);
            pool = pool_get();
            let _ = pool.by_context.entry(key).or_default();
            break;
        }
        let list = pool.by_context.entry(key).or_default();
        if list.len() as i64 >= target {
            if list.iter().any(|s| s.model == model) {
                return false;
            }
            let first = list[0].clone();
            drop(pool);
            close_spare(key, first);
            pool = pool_get();
        }
        while pool.global.len() as i64 >= pool_limit {
            let (oldest_key, oldest) = pool.global[0].clone();
            drop(pool);
            close_spare(oldest_key, oldest);
            pool = pool_get();
        }
    }
    let (ready, result) = tokio::sync::watch::channel(None);
    let inner = Arc::new(SpareInner { result, taken: Mutex::new(false), timer: Mutex::new(None) });
    let spare = Arc::new(Spare { model, inner: inner.clone(), recycled: true });
    {
        let mut pool = pool_get();
        pool.by_context.entry(key).or_default().push(spare.clone());
        pool.global.push((key, spare.clone()));
    }
    let settings2 = settings.clone();
    let context2 = context.clone();
    let model2 = model;
    tokio::spawn(async move {
        let context = &context2;
        let result: Result<CdpPage, String> = async {
            page.evaluate("window.__aureaPayload = null").await?;
            let reset_locator = Locator::css("button[aria-label=\"Reset\"]:not([disabled])");
            page.wait_for_locator(&reset_locator, crate::playground::cdp::WaitState::Visible, 5_000).await?;
            page.locator_click(&Locator::role("button", Some("Reset"), true), 5_000).await?;
            let _ = accept_consent(&page, 2_000).await;
            page.wait_for_locator(
                &Locator::role("textbox", Some("chat prompt"), true),
                crate::playground::cdp::WaitState::Attached,
                5_000,
            )
            .await?;
            {
                let mut pool = pool_get();
                pool.page_reuses.insert(target_id.clone(), reuses);
            }
            Ok(page.clone())
        }
        .await;
        // The next turn can claim the spare while Reset is still running.
        // Always resolve its receiver, including on failure, before checking ownership.
        ready.send_replace(Some(result.clone()));
        match &result {
            Ok(opened) => {
                let still_listed = {
                    let pool = pool_get();
                    pool.global.iter().any(|(_, item)| Arc::ptr_eq(item, &spare))
                };
                if inner.is_taken() { return; }
                if !still_listed {
                    pool_get().page_reuses.remove(opened.target_id());
                    opened.close().await;
                    return;
                }
                let ttl = spare_ttl(&settings2);
                if ttl == 0 {
                    close_spare(key, spare.clone());
                    return;
                }
                let spare2 = spare.clone();
                let handle = tokio::spawn(async move {
                    tokio::time::sleep(std::time::Duration::from_millis(ttl as u64)).await;
                    close_spare(key, spare2);
                });
                spare.inner.set_timer(handle);
            }
            Err(_) => {
                remove_spare(key, &spare);
                pool_get().page_reuses.remove(page.target_id());
                page.close().await;
                warm_page(context, model2, None, &settings2);
            }
        }
    });
    true
}

async fn take_page(context: &Arc<CdpContext>, model: AnyModel) -> Result<(CdpPage, bool, bool), UpstreamError> {
    let Some(page_url) = playground_page_for_model(model.as_str()) else {
        return Err(UpstreamError::new(502, format!("O modelo {} não possui página do Playground.", model.as_str())));
    };
    let page_url = page_url.to_string();
    let key = context_key(context);
    let spare: Option<Arc<Spare>> = {
        let mut pool = pool_get();
        let list = pool.by_context.entry(key).or_default();
        let index = list.iter().position(|s| s.model == model);
        let chosen = match index {
            Some(i) => list.get(i).cloned(),
            None => list.first().cloned(),
        };
        if let Some(spare) = &chosen {
            spare.inner.mark_taken();
            list.retain(|s| !Arc::ptr_eq(s, spare));
            pool.global.retain(|(_, s)| !Arc::ptr_eq(s, spare));
        }
        chosen
    };
    if let Some(spare) = spare {
        spare.inner.abort_timer();
        // A dropped producer also wakes the receiver and falls back to a cold tab.
        let mut ready = spare.inner.result.clone();
        let page_result = ready.wait_for(Option::is_some).await.ok().and_then(|r| r.clone());
        if let Some(Ok(page)) = page_result {
            if !page.is_closed() {
                let mut recycled = spare.recycled;
                if spare.model != model {
                    if let Err(e) = page.goto(&page_url, 30_000).await {
                        pool_get().page_reuses.remove(page.target_id());
                        page.close().await;
                        return Err(UpstreamError::new(502, e));
                    }
                    wait_page_ready(&page).await;
                    recycled = false;
                }
                return Ok((page, true, recycled));
            }
        }
    }
    let page = context
        .new_page()
        .await
        .map_err(|e| UpstreamError::new(502, e))?;
    Ok((page, false, false))
}

struct GenState {
    settled: Mutex<bool>,
    status: Mutex<i64>,
    headers: Mutex<Vec<(String, String)>>,
    content_type: Mutex<String>,
    raw: Mutex<String>,
    parser: Mutex<SseParser>,
    started: i64,
    mode: TimingPageMode,
    submit_start: Mutex<Option<i64>>,
    t_res: Mutex<Option<i64>>,
    t_post_sent: Mutex<Option<i64>>,
    t_submit_done: Mutex<Option<i64>>,
    timer: Mutex<Option<tokio::task::JoinHandle<()>>>,
}

impl GenState {
    fn timing(&self) -> TimingBreakdown {
        let submit = *self.submit_start.lock().unwrap();
        let done = *self.t_submit_done.lock().unwrap();
        let post = *self.t_post_sent.lock().unwrap();
        let response = *self.t_res.lock().unwrap();
        let status = *self.status.lock().unwrap();
        TimingBreakdown {
            page_mode: Some(self.mode),
            page_prep_ms: Some(submit.unwrap_or_else(now_ms) - self.started),
            submit_ms: done.zip(submit).map(|(end, start)| end - start),
            dispatch_ms: post.zip(done.or(submit)).map(|(end, start)| end - start),
            upstream_wait_ms: response.zip(post).map(|(end, start)| end - start),
            http_status: (status != 0).then_some(status),
            ..Default::default()
        }
    }
}

pub async fn generate(
    context: &Arc<CdpContext>,
    model: AnyModel,
    input: Value,
    signal: AbortSignal,
    settings: SettingsFn,
) -> StepStream {
    let (tx, rx) = mpsc::unbounded_channel::<Result<Step, UpstreamError>>();
    let context = context.clone();
    tokio::spawn(async move {
        let mut failed = false;
        let mut status_final = 0i64;
        let mut can_recycle = false;
        let mut page_opt: Option<CdpPage> = None;
        let result: Result<(), UpstreamError> = async {
            if signal.aborted() {
                return Err(abort_error(&signal));
            }
            let t_start = now_ms();
            let (page, warm, recycled) = take_page(&context, model).await?;
            page_opt = Some(page.clone());
            let page_mode = if recycled {
                TimingPageMode::Recycled
            } else if warm {
                TimingPageMode::Warm
            } else {
                TimingPageMode::Cold
            };
            let state = Arc::new(GenState {
                settled: Mutex::new(false),
                status: Mutex::new(0),
                headers: Mutex::new(Vec::new()),
                content_type: Mutex::new(String::new()),
                raw: Mutex::new(String::new()),
                parser: Mutex::new(SseParser::default()),
                started: t_start,
                mode: page_mode,
                submit_start: Mutex::new(None),
                t_res: Mutex::new(None),
                t_post_sent: Mutex::new(None),
                t_submit_done: Mutex::new(None),
                timer: Mutex::new(None),
            });
            let stall_ms = integer(settings(LiveSetting::StallTimeout).as_deref(), 300_000);
            let problem: Arc<dyn Fn() -> Option<UpstreamError> + Send + Sync> = {
                let state = state.clone();
                Arc::new(move || -> Option<UpstreamError> {
                    let status = *state.status.lock().unwrap();
                    let raw = state.raw.lock().unwrap().clone();
                    let headers = state.headers.lock().unwrap().clone();
                    let content_type = state.content_type.lock().unwrap().clone();
                    let mut with_headers = |code: i64, message: String, extra: &[(&str, String)]| {
                        let mut err = UpstreamError::new(code, message);
                        for (k, v) in &headers {
                            err = err.with_header(k, v.clone());
                        }
                        for (k, v) in extra {
                            err = err.with_header(k, v.clone());
                        }
                        err
                    };
                    if status >= 400 {
                        let text = problem_text(&raw);
                        return Some(with_headers(
                            status,
                            if text.is_empty() { "O Playground recusou a requisição.".to_string() } else { text },
                            &[],
                        ));
                    }
                    if !raw.is_empty() && content_type.contains("json") {
                        if let Ok(body) = serde_json::from_str::<Value>(&raw) {
                            if body.get("queues").and_then(|q| q.as_array()).is_some() {
                                let depth = body
                                    .get("queues")
                                    .and_then(|q| q.as_array())
                                    .and_then(|a| a.first())
                                    .and_then(|q| q.get("queueDepth"))
                                    .and_then(|d| d.as_i64())
                                    .unwrap_or(0);
                                return Some(with_headers(
                                    529,
                                    format!("O Playground enfileirou a requisição ({depth} na fila)."),
                                    &[("retry-after", "5".to_string())],
                                ));
                            }
                        }
                    }
                    None
                })
            };

            // sink do TAP
            let sink_state = state.clone();
            let sink_problem = problem.clone();
            let sink_tx = tx.clone();
            let sink = Arc::new(move |message: Value| {
                if *sink_state.settled.lock().unwrap() {
                    return;
                }
                let ty = message.get("type").and_then(|t| t.as_str()).unwrap_or("").to_string();
                match ty.as_str() {
                    "res" => {
                        *sink_state.t_res.lock().unwrap() = Some(now_ms());
                        let status = message.get("status").and_then(|s| s.as_i64()).unwrap_or(0);
                        *sink_state.status.lock().unwrap() = status;
                        let headers_value = message.get("headers").cloned().unwrap_or(Value::Null);
                        let mut headers: Vec<(String, String)> = Vec::new();
                        if let Some(obj) = headers_value.as_object() {
                            for (k, v) in obj {
                                if let Some(s) = v.as_str() {
                                    headers.push((k.clone(), s.to_string()));
                                }
                            }
                        }
                        let content_type = headers
                            .iter()
                            .find(|(k, _)| k == "content-type")
                            .map(|(_, v)| v.clone())
                            .unwrap_or_default();
                        *sink_state.headers.lock().unwrap() = headers.clone();
                        *sink_state.content_type.lock().unwrap() = content_type;
                        arm_timer(&sink_state, stall_ms, "O Playground parou de enviar dados.", sink_tx.clone());
                        let snap = sink_state.timing();
                        let _ = sink_tx.send(Ok(Step::Timing { timing: snap }));
                        let _ = sink_tx.send(Ok(Step::Meta { status, headers }));
                    }
                    "data" => {
                        arm_timer(&sink_state, stall_ms, "O Playground parou de enviar dados.", sink_tx.clone());
                        let text = message.get("text").and_then(|t| t.as_str()).unwrap_or("").to_string();
                        let status = *sink_state.status.lock().unwrap();
                        let content_type = sink_state.content_type.lock().unwrap().clone();
                        if status >= 400 || content_type.contains("json") {
                            sink_state.raw.lock().unwrap().push_str(&text);
                        } else {
                            let events = sink_state.parser.lock().unwrap().push(&text);
                            let done = sink_state.parser.lock().unwrap().done();
                            for event in events {
                                let _ = sink_tx.send(Ok(Step::Event { event }));
                            }
                            if done {
                                *sink_state.settled.lock().unwrap() = true;
                                // canal fecha ao fim do spawn (drop tx no sink não);
                                // sinalizamos via envio de fim tratado pelo loop externo
                            }
                        }
                    }
                    "end" => {
                        *sink_state.settled.lock().unwrap() = true;
                        if let Some(err) = sink_problem() {
                            let snap = sink_state.timing();
                            let _ = sink_tx.send(Ok(Step::Timing { timing: snap }));
                            let _ = sink_tx.send(Err(err));
                        }
                    }
                    "fail" => {
                        *sink_state.settled.lock().unwrap() = true;
                        let err = sink_problem().unwrap_or_else(|| UpstreamError::new(502, "O navegador interrompeu a requisição do Playground.".to_string()));
                        let snap = sink_state.timing();
                        let _ = sink_tx.send(Ok(Step::Timing { timing: snap }));
                        let _ = sink_tx.send(Err(err));
                    }
                    _ => {}
                }
            });

            page.expose_binding("__aurea", sink).await.map_err(|e| UpstreamError::new(502, e))?;

            if !warm {
                let page_url = playground_page_for_model(model.as_str())
                    .ok_or_else(|| UpstreamError::new(502, format!("O modelo {} não possui página do Playground.", model.as_str())))?;
                page.add_init_script(&format!("({TAP})(null);")).await.map_err(|e| UpstreamError::new(502, e))?;
                page.goto(page_url, 30_000).await.map_err(|e| UpstreamError::new(502, e))?;
            }
            can_recycle = page.locator_count(&Locator::css("button[aria-label=\"Reset\"]")).await > 0;
            page.evaluate_fn("(payload) => { window.__aureaPayload = payload; }", &input)
                .await
                .map_err(|e| UpstreamError::new(502, e))?;
            if signal.aborted() {
                return Err(abort_error(&signal));
            }

            arm_timer(&state, integer(settings(LiveSetting::FirstByteTimeout).as_deref(), 300_000), "O Playground não iniciou a geração.", tx.clone());
            let predict_state = state.clone();
            let predict_context = Arc::downgrade(&context);
            let predict_settings = settings.clone();
            let post_seen = Arc::new(std::sync::atomic::AtomicBool::new(false));
            let post_seen2 = post_seen.clone();
            page.set_predict_handler(Arc::new(move || {
                if !post_seen2.swap(true, std::sync::atomic::Ordering::SeqCst) {
                    *predict_state.t_post_sent.lock().unwrap() = Some(now_ms());
                    if !can_recycle || spare_target(&predict_settings) > 1 {
                        if let Some(context) = predict_context.upgrade() {
                            warm_page(&context, model, None, &predict_settings);
                        }
                    }
                }
            }));
            let page_submit = page.clone();
            let state_submit = state.clone();
            let tx_submit = tx.clone();
            *state.submit_start.lock().unwrap() = Some(now_ms());
            let chat = chat_text(&input);
            let submit_handle = tokio::spawn(async move {
                let stage_state = state_submit.clone();
                let result = submit_prompt(
                    &page_submit,
                    &chat,
                    false,
                    false,
                    &move |stage: &str| {
                        if stage == "aguardar a requisição de geração" {
                            *stage_state.t_submit_done.lock().unwrap() = Some(now_ms());
                        }
                    },
                )
                .await;
                if let Err(error) = result {
                    if !*state_submit.settled.lock().unwrap() {
                        *state_submit.settled.lock().unwrap() = true;
                        let err = UpstreamError::new(502, error);
                        let _ = tx_submit.send(Ok(Step::Timing { timing: state_submit.timing() }));
                        let _ = tx_submit.send(Err(err));
                    }
                }
            });

            let mut dispatch_deadline = None;
            let wait_deadline = std::time::Instant::now() + std::time::Duration::from_secs(3600);
            loop {
                if *state.settled.lock().unwrap() {
                    break;
                }
                if signal.aborted() || tx.is_closed() {
                    can_recycle = false;
                    break;
                }
                if submit_handle.is_finished() {
                    // A valid POST may take the full first-byte timeout. A click
                    // that produced no request must release the page for fallback.
                    let deadline = dispatch_deadline.get_or_insert_with(|| {
                        std::time::Instant::now() + std::time::Duration::from_secs(15)
                    });
                    if std::time::Instant::now() >= *deadline
                        && !post_seen.load(std::sync::atomic::Ordering::SeqCst)
                        && state.t_res.lock().unwrap().is_none()
                    {
                        can_recycle = false;
                        let _ = tx.send(Err(UpstreamError::new(
                            502, "O navegador não enviou o POST de geração após clicar em Send.".to_string(),
                        )));
                        break;
                    }
                    // submit terminou: se a geração não assentou, aguarda
                    // brevemente o TAP (res/end pode estar em voo)
                    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
                    if *state.settled.lock().unwrap() {
                        break;
                    }
                    if page.is_closed() {
                        if let Some(err) = problem() {
                            let _ = tx.send(Err(err));
                        } else {
                            let _ = tx.send(Err(UpstreamError::new(502, "O navegador interrompeu a requisição do Playground.".to_string())));
                        }
                        break;
                    }
                }
                if page.is_closed() {
                    if *state.settled.lock().unwrap() {
                        break;
                    }
                    *state.settled.lock().unwrap() = true;
                    let err = problem().unwrap_or_else(|| UpstreamError::new(502, "O navegador interrompeu a requisição do Playground.".to_string()));
                    let _ = tx.send(Err(err));
                    break;
                }
                if std::time::Instant::now() >= wait_deadline {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(60)).await;
            }
            *state.settled.lock().unwrap() = true;
            submit_handle.abort();
            let _ = submit_handle.await;
            // O timer de stall pendente segura um clone do canal; sem
            // cancelá-lo, o stream nunca fecharia para o consumidor.
            if let Some(handle) = state.timer.lock().unwrap().take() {
                handle.abort();
            }
            status_final = *state.status.lock().unwrap();
            if signal.aborted() {
                return Err(abort_error(&signal));
            }
            Ok(())
        }
        .await;

        match &result {
            Err(e) => {
                failed = true;
                let _ = tx.send(Err(e.clone()));
            }
            Ok(()) => {}
        }
        if let Some(page) = &page_opt {
            page.clear_predict_handler();
            page.expose_binding("__aurea", Arc::new(|_| {})).await.ok();
            let mut recycled = false;
            if !failed
                && !signal.aborted()
                && (200..400).contains(&status_final)
                && can_recycle
                && !page.is_closed()
            {
                recycled = recycle_page(&context, model, page.clone(), &settings);
            }
            if !recycled {
                pool_get().page_reuses.remove(page.target_id());
                page.close().await;
                if !failed && !signal.aborted() {
                    warm_page(&context, model, None, &settings);
                }
            }
        }
        let _ = &input;
    });
    Box::pin(futures::stream::unfold(rx, |mut rx| async move {
        match rx.recv().await {
            Some(item) => Some((item, rx)),
            None => None,
        }
    }))
}

fn arm_timer(state: &Arc<GenState>, ms: i64, reason: &str, tx: mpsc::UnboundedSender<Result<Step, UpstreamError>>) {
    if let Some(handle) = state.timer.lock().unwrap().take() {
        handle.abort();
    }
    let state2 = state.clone();
    let reason = reason.to_string();
    let handle = tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(ms.max(0) as u64)).await;
        if !*state2.settled.lock().unwrap() {
            *state2.settled.lock().unwrap() = true;
            let _ = tx.send(Ok(Step::Timing { timing: state2.timing() }));
            let _ = tx.send(Err(UpstreamError::new(504, reason)));
        }
    });
    *state.timer.lock().unwrap() = Some(handle);
}

pub fn context_gone(error: &str) -> bool {
    let lower = error.to_lowercase();
    ["browsercontextid", "target closed", "has been closed", "context or browser has been closed", "browser has been closed"]
        .iter()
        .any(|p| lower.contains(p))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BrowserStateKind {
    Open,
    Opening,
    Closed,
}

pub struct BrowserLifecycle {
    direct: Option<Arc<CdpContext>>,
    source: Option<Arc<dyn BrowserSourcePort>>,
    settings: SettingsFn,
    transition: tokio::sync::Mutex<()>,
    state: Mutex<LifecycleState>,
}

struct LifecycleState {
    current: Option<Arc<CdpContext>>,
    active_uses: i64,
    last_persist_ms: i64,
    disposed: bool,
    pending_rotate: bool,
    idle_gen: i64,
    idle_task: Option<tokio::task::JoinHandle<()>>,
}

pub enum BrowserHandle {
    Context(Arc<CdpContext>),
    Source(Arc<dyn BrowserSourcePort>),
}

pub fn create_browser(source: BrowserHandle, settings: SettingsFn) -> Arc<BrowserLifecycle> {
    match source {
        BrowserHandle::Context(context) => Arc::new(BrowserLifecycle {
            direct: Some(context),
            source: None,
            settings,
            transition: tokio::sync::Mutex::new(()),
            state: Mutex::new(LifecycleState {
                current: None,
                active_uses: 0,
                last_persist_ms: 0,
                disposed: false,
                pending_rotate: false,
                idle_gen: 0,
                idle_task: None,
            }),
        }),
        BrowserHandle::Source(source) => Arc::new(BrowserLifecycle {
            direct: None,
            source: Some(source),
            settings,
            transition: tokio::sync::Mutex::new(()),
            state: Mutex::new(LifecycleState {
                current: None,
                active_uses: 0,
                last_persist_ms: 0,
                disposed: false,
                pending_rotate: false,
                idle_gen: 0,
                idle_task: None,
            }),
        }),
    }
}

pub struct BrowserLease {
    pub context: Arc<CdpContext>,
    lifecycle: Arc<BrowserLifecycle>,
    released: Mutex<bool>,
}

impl BrowserLease {
    pub fn release(&self) {
        {
            let mut released = self.released.lock().unwrap();
            if *released {
                return;
            }
            *released = true;
        }
        self.lifecycle.release_use(self.lifecycle.clone());
    }
}

impl Drop for BrowserLease {
    fn drop(&mut self) {
        self.release();
    }
}

impl BrowserLifecycle {
    pub fn state(&self) -> BrowserStateKind {
        if self.direct.is_some() {
            return BrowserStateKind::Open;
        }
        let st = self.state.lock().unwrap();
        if st.current.is_some() {
            BrowserStateKind::Open
        } else if self.transition.try_lock().is_err() {
            BrowserStateKind::Opening
        } else {
            BrowserStateKind::Closed
        }
    }

    pub fn pages_count(&self) -> i64 {
        if let Some(ctx) = &self.direct {
            return ctx.pages().len() as i64;
        }
        self.state.lock().unwrap().current.as_ref().map(|c| c.pages().len() as i64).unwrap_or(0)
    }

    pub fn warm_pages(&self) -> i64 {
        if let Some(ctx) = &self.direct {
            return warm_page_count(ctx);
        }
        match self.state.lock().unwrap().current.clone() {
            Some(ctx) => warm_page_count(&ctx),
            None => 0,
        }
    }

    async fn current_context(&self) -> Option<Arc<CdpContext>> {
        if let Some(ctx) = &self.direct {
            return Some(ctx.clone());
        }
        self.state.lock().unwrap().current.clone()
    }

    pub async fn get(self: &Arc<Self>, signal: &AbortSignal) -> Result<Arc<CdpContext>, String> {
        if let Some(ctx) = &self.direct {
            return Ok(ctx.clone());
        }
        // Dropping a cancelled launch releases the lock for the next caller.
        let _transition = tokio::select! {
            biased;
            () = signal.wait_aborted() => return Err(abort_error(signal).to_string()),
            guard = self.transition.lock() => guard,
        };
        if self.state.lock().unwrap().disposed {
            return Err("O proxy está encerrando.".to_string());
        }
        let current_and_uses = {
            let st = self.state.lock().unwrap();
            (st.current.clone(), st.active_uses)
        };
        if let Some(ctx) = current_and_uses.0 {
            if current_and_uses.1 == 0 {
                self.schedule_idle();
            }
            return Ok(ctx);
        }
        let source = self.source.clone().expect("source presente");
        let result = source.launch(signal).await;
        let disposed_close: Option<Arc<CdpContext>> = {
            let mut st = self.state.lock().unwrap();
            match &result {
                Ok(ctx) => {
                    if st.disposed {
                        Some(ctx.clone())
                    } else {
                        st.current = Some(ctx.clone());
                        st.last_persist_ms = now_ms();
                        None
                    }
                }
                Err(_) => None,
            }
        };
        if let Some(ctx) = disposed_close {
            ctx.close().await;
            return Err("O proxy está encerrando.".to_string());
        }
        let ctx = result?;
        let uses_zero = self.state.lock().unwrap().active_uses == 0;
        if uses_zero {
            self.schedule_idle();
        }
        Ok(ctx)
    }

    pub async fn acquire(self: &Arc<Self>, signal: &AbortSignal) -> Result<BrowserLease, String> {
        if let Some(ctx) = &self.direct {
            return Ok(BrowserLease {
                context: ctx.clone(),
                lifecycle: self.clone(),
                released: Mutex::new(false),
            });
        }
        {
            let mut st = self.state.lock().unwrap();
            st.active_uses += 1;
            if let Some(task) = st.idle_task.take() {
                task.abort();
            }
        }
        struct PendingUse<'a>(&'a Arc<BrowserLifecycle>);
        impl Drop for PendingUse<'_> {
            fn drop(&mut self) {
                self.0.release_use(self.0.clone());
            }
        }
        let pending = PendingUse(self);
        let context = self.get(signal).await?;
        // The lease takes over the pending use count.
        std::mem::forget(pending);
        Ok(BrowserLease {
            context,
            lifecycle: self.clone(),
            released: Mutex::new(false),
        })
    }

    fn release_use(&self, arc: Arc<BrowserLifecycle>) {
        if self.direct.is_some() {
            return;
        }
        let (pending_rotate, uses_zero) = {
            let mut st = self.state.lock().unwrap();
            st.active_uses = (st.active_uses - 1).max(0);
            (st.pending_rotate, st.active_uses == 0)
        };
        if uses_zero && pending_rotate {
            tokio::spawn(async move {
                arc.rotate().await;
            });
            return;
        }
        let arc2 = arc.clone();
        tokio::spawn(async move {
            arc2.persist_now(false).await;
        });
        if uses_zero {
            arc.schedule_idle();
        }
    }

    async fn persist_now(&self, force: bool) {
        if self.direct.is_some() {
            return;
        }
        let target = {
            let st = self.state.lock().unwrap();
            if st.disposed && !force {
                return;
            }
            st.current.clone()
        };
        let Some(target) = target else { return };
        let Some(source) = &self.source else { return };
        let last = self.state.lock().unwrap().last_persist_ms;
        if !force && now_ms() - last < 30_000 {
            return;
        }
        self.state.lock().unwrap().last_persist_ms = now_ms();
        match source.persist(&target).await {
            Ok(()) => {}
            Err(e) => {
                if !context_gone(&e) {
                    eprintln!("Playground: falha ao salvar sessão: {e}");
                }
            }
        }
    }

    fn schedule_idle(self: &Arc<Self>) {
        if self.direct.is_some() {
            return;
        }
        let ttl = context_idle_ttl(&self.settings);
        let (gen, should) = {
            let mut st = self.state.lock().unwrap();
            if st.disposed || st.current.is_none() || st.active_uses > 0 || ttl <= 0 {
                (st.idle_gen, false)
            } else {
                st.idle_gen += 1;
                if let Some(task) = st.idle_task.take() {
                    task.abort();
                }
                (st.idle_gen, true)
            }
        };
        if !should {
            return;
        }
        let this = self.clone();
        let handle = tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(ttl as u64)).await;
            this.evict_idle(gen).await;
        });
        let mut st = self.state.lock().unwrap();
        if st.idle_gen == gen {
            st.idle_task = Some(handle);
        }
    }

    async fn evict_idle(&self, gen: i64) {
        let target = {
            let mut st = self.state.lock().unwrap();
            if st.idle_gen != gen || st.disposed || st.active_uses > 0 {
                return;
            }
            st.idle_task = None;
            st.current.clone()
        };
        let Some(target) = target else { return };
        close_spares(&target);
        self.persist_now(true).await;
        let should_close = {
            let mut st = self.state.lock().unwrap();
            if st.disposed || st.active_uses > 0 {
                false
            } else if st.current.as_ref().map(|c| Arc::ptr_eq(c, &target)).unwrap_or(false) {
                st.current = None;
                true
            } else {
                false
            }
        };
        if should_close {
            target.close().await;
        }
    }

    pub async fn rotate(self: &Arc<Self>) -> bool {
        if self.direct.is_some() {
            return false;
        }
        if self.state.lock().unwrap().disposed {
            return false;
        }
        let _transition = self.transition.lock().await;
        let target = {
            let mut st = self.state.lock().unwrap();
            st.pending_rotate = st.active_uses > 0;
            if st.pending_rotate || st.disposed { return false; }
            st.current.clone()
        };
        let Some(target) = target else { return false };
        close_spares(&target);
        self.persist_now(true).await;
        let is_current = self
            .state
            .lock()
            .unwrap()
            .current
            .as_ref()
            .map(|c| Arc::ptr_eq(c, &target))
            .unwrap_or(false);
        if !is_current {
            return false;
        }
        self.state.lock().unwrap().current = None;
        {
            let mut st = self.state.lock().unwrap();
            st.idle_gen += 1;
            if let Some(task) = st.idle_task.take() {
                task.abort();
            }
        }
        target.close().await;
        true
    }

    pub async fn close(&self) {
        if let Some(ctx) = &self.direct {
            close_spares(ctx);
            ctx.close().await;
            return;
        }
        {
            let mut st = self.state.lock().unwrap();
            st.disposed = true;
            st.idle_gen += 1;
            if let Some(task) = st.idle_task.take() {
                task.abort();
            }
        }
        let target = self.state.lock().unwrap().current.clone();
        if let Some(t) = &target {
            close_spares(t);
            self.persist_now(true).await;
        }
        self.state.lock().unwrap().current = None;
        if let Some(t) = target {
            t.close().await;
        }
        let _transition = self.transition.lock().await;
        self.state.lock().unwrap().current = None;
    }
}

#[tokio::test]
async fn dropping_launch_releases_browser_and_use_count() {
    struct Stalled;
    #[async_trait]
    impl BrowserSourcePort for Stalled {
        async fn launch(&self, _: &AbortSignal) -> Result<Arc<CdpContext>, String> {
            std::future::pending().await
        }
        async fn persist(&self, _: &CdpContext) -> Result<(), String> {
            Ok(())
        }
    }
    let browser = create_browser(BrowserHandle::Source(Arc::new(Stalled)), Arc::new(|_| None));
    let signal = AbortSignal::new();
    let mut launch = Box::pin(browser.acquire(&signal));
    assert!(futures::poll!(&mut launch).is_pending());
    assert_eq!(browser.state(), BrowserStateKind::Opening);
    drop(launch);
    assert_eq!(browser.state(), BrowserStateKind::Closed);
    assert_eq!(browser.state.lock().unwrap().active_uses, 0);
    tokio::time::timeout(std::time::Duration::from_secs(1), browser.close()).await.unwrap();
}

#[tokio::test]
async fn next_turn_can_claim_page_during_reset() {
    use crate::playground::cdp::{CdpBrowser, LaunchSpec, temp_user_data_dir};
    use std::time::Duration;
    // Sem binário do Chromium o `quality` deve pular, não panicar: o teste
    // cobre o reset de páginas e exige browser real apenas quando presente.
    if crate::identity::resolve_chromium_binary(&crate::identity::process_env()).is_none() {
        eprintln!("skipping next_turn_can_claim_page_during_reset: Chromium binary not found");
        return;
    }
    let dir = temp_user_data_dir("ivvo-reset-");
    let browser = CdpBrowser::launch(LaunchSpec {
        executable_path: None,
        args: vec!["--no-sandbox".into(), "--disable-gpu".into()],
        headless: true,
        user_data_dir: dir.clone(),
        proxy: None,
    }).await.unwrap();
    let ctx = browser.new_context(Default::default(), None, false, false, None).await.unwrap();
    let page = ctx.new_page().await.unwrap();
    let html = r#"data:text/html,<textarea aria-label="chat prompt"></textarea><button aria-label="Reset" onclick="window.count++">Reset</button>"#;
    page.goto(html, 15_000).await.unwrap();
    page.evaluate("window.count = 0").await.unwrap();
    let model = AnyModel::Playground(crate::models::ModelId::Kimi);
    let settings: SettingsFn = Arc::new(|_| None);
    for turn in 1..=7 {
        assert!(recycle_page(&ctx, model, page.clone(), &settings));
        let (next, warm, recycled) = tokio::time::timeout(Duration::from_secs(10), take_page(&ctx, model))
            .await.expect("stalled reset").unwrap();
        assert!(warm && recycled);
        assert_eq!(next.target_id(), page.target_id());
        assert_eq!(next.evaluate("window.count").await.unwrap(), serde_json::json!(turn));
    }
    assert_eq!(ctx.pages().len(), 1);
    // Closing the target mid-reset must also resolve the next turn.
    let enabled = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let flag = enabled.clone();
    let settings: SettingsFn = Arc::new(move |_| {
        if flag.load(std::sync::atomic::Ordering::SeqCst) { None } else { Some("0".into()) }
    });
    assert!(recycle_page(&ctx, model, page.clone(), &settings));
    enabled.store(false, std::sync::atomic::Ordering::SeqCst);
    let mut next = Box::pin(take_page(&ctx, model));
    assert!(futures::poll!(&mut next).is_pending());
    page.close().await;
    let (fresh, warm, recycled) = tokio::time::timeout(Duration::from_secs(10), next)
        .await.expect("stalled failed reset").unwrap();
    assert!(!warm && !recycled);
    assert_ne!(fresh.target_id(), page.target_id());
    ctx.close().await;
    browser.close().await;
    let _ = std::fs::remove_dir_all(dir);
}
