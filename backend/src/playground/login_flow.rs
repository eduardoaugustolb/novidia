//! Gravação e reprodução do login assistido — port de
//! `backend/playground/login-flow.ts`.

use crate::playground::cdp::{CdpContext, CdpPage, Locator};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct LoginTarget {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub selector: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub testid: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub aria: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub placeholder: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tag: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub r#type: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub x: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub y: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LoginStep {
    pub kind: String,
    pub target: LoginTarget,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub secret: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LoginFlow {
    pub version: i64,
    pub account: String,
    #[serde(rename = "startUrl")]
    pub start_url: String,
    #[serde(rename = "recordedAt")]
    pub recorded_at: String,
    pub steps: Vec<LoginStep>,
}

const MAX_STEPS: usize = 250;
const MAX_VALUE: usize = 8_192;

/// Instalado em cada documento; envia as ações do usuário para o processo.
/// No CDP o binding exige um único argumento string: serializamos em JSON
/// (o dispatch_binding faz o parse de volta).
const RECORDER_INIT: &str = include_str!("login_recorder_init.js");

fn slice_chars(s: &str, limit: usize) -> String {
    s.chars().take(limit).collect()
}

fn text_field(value: Option<&Value>, limit: usize) -> Option<String> {
    value.and_then(|v| v.as_str()).map(|s| slice_chars(s, limit))
}

fn number_field(value: Option<&Value>) -> Option<f64> {
    value.and_then(|v| v.as_f64()).filter(|v| v.is_finite())
}

pub fn normalize_target(raw: &Value) -> Option<LoginTarget> {
    if !raw.is_object() {
        return None;
    }
    let get = |k: &str| raw.get(k);
    let next = LoginTarget {
        selector: text_field(get("selector"), 500),
        id: text_field(get("id"), 200),
        name: text_field(get("name"), 200),
        testid: text_field(get("testid"), 200),
        aria: text_field(get("aria"), 300),
        placeholder: text_field(get("placeholder"), 300),
        text: text_field(get("text"), 300),
        tag: text_field(get("tag"), 40),
        r#type: text_field(get("type"), 40),
        role: text_field(get("role"), 60),
        x: number_field(get("x")),
        y: number_field(get("y")),
        url: text_field(get("url"), 1_000),
    };
    if next.selector.is_none()
        && next.testid.is_none()
        && next.name.is_none()
        && next.aria.is_none()
        && next.placeholder.is_none()
        && next.text.is_none()
    {
        return None;
    }
    Some(next)
}

pub fn normalize_step(raw: &Value) -> Option<LoginStep> {
    if !raw.is_object() {
        return None;
    }
    let kind = raw.get("kind").and_then(|v| v.as_str()).unwrap_or("");
    if !["click", "fill", "select", "press"].contains(&kind) {
        return None;
    }
    let target = normalize_target(raw.get("target")?)?;
    let value = raw
        .get("value")
        .and_then(|v| v.as_str())
        .map(|s| slice_chars(s, MAX_VALUE));
    let key = raw.get("key").and_then(|v| v.as_str()).map(|s| slice_chars(s, 40));
    if kind == "press" && key.is_none() {
        return None;
    }
    if (kind == "fill" || kind == "select") && value.is_none() {
        return None;
    }
    Some(LoginStep {
        kind: kind.to_string(),
        target,
        value,
        secret: if raw.get("secret") == Some(&Value::Bool(true)) { Some(true) } else { None },
        key,
    })
}

pub fn write_login_flow(path: &Path, flow: &LoginFlow) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700));
        }
    }
    let tmp = PathBuf::from(format!(
        "{}.{}.{}.tmp",
        path.display(),
        std::process::id(),
        chrono::Utc::now().timestamp_millis()
    ));
    let text = serde_json::to_string_pretty(flow).unwrap_or_default();
    let result = write_file_600(&tmp, &text).and_then(|_| std::fs::rename(&tmp, path));
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

fn write_file_600(path: &Path, text: &str) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(path)?;
        file.write_all(text.as_bytes())
    }
    #[cfg(not(unix))]
    {
        std::fs::write(path, text)
    }
}

pub fn read_login_flow(path: &Path) -> Option<LoginFlow> {
    let raw = std::fs::read_to_string(path).ok()?;
    let parsed: Value = serde_json::from_str(&raw).ok()?;
    if parsed.get("version").and_then(|v| v.as_i64()) != Some(1) {
        return None;
    }
    let start_url = parsed.get("startUrl").and_then(|v| v.as_str())?.to_string();
    let steps: Vec<LoginStep> = parsed
        .get("steps")
        .and_then(|s| s.as_array())
        .map(|arr| arr.iter().filter_map(normalize_step).collect())
        .unwrap_or_default();
    if steps.is_empty() {
        return None;
    }
    Some(LoginFlow {
        version: 1,
        account: parsed
            .get("account")
            .and_then(|v| v.as_str())
            .unwrap_or("default")
            .to_string(),
        start_url,
        recorded_at: parsed
            .get("recordedAt")
            .and_then(|v| v.as_str())
            .unwrap_or_else(|| chrono::Utc::now().format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string().leak())
            .to_string(),
        steps,
    })
}

pub struct LoginRecorder {
    steps: Arc<Mutex<Vec<LoginStep>>>,
    flow_path: PathBuf,
}

impl LoginRecorder {
    pub fn steps(&self) -> Vec<LoginStep> {
        self.steps.lock().unwrap().clone()
    }

    pub async fn save(&self, account: &str, start_url: &str) -> Option<LoginFlow> {
        let steps = self.steps();
        if steps.is_empty() {
            return None;
        }
        let flow = LoginFlow {
            version: 1,
            account: account.to_string(),
            start_url: start_url.to_string(),
            recorded_at: chrono::Utc::now().format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string(),
            steps,
        };
        write_login_flow(&self.flow_path, &flow).ok()?;
        Some(flow)
    }
}

/// Anexa o gravador ao contexto. Deve ser chamado antes da primeira navegação.
pub async fn attach_login_recorder(context: &CdpContext, flow_path: &Path) -> Result<LoginRecorder, String> {
    let steps: Arc<Mutex<Vec<LoginStep>>> = Arc::new(Mutex::new(Vec::new()));
    let steps2 = steps.clone();
    context
        .expose_binding(
            "__novidiaLoginStep",
            Arc::new(move |raw: Value| {
                let mut guard = steps2.lock().unwrap();
                if guard.len() >= MAX_STEPS {
                    return;
                }
                let Some(step) = normalize_step(&raw) else { return };
                let previous = guard.last().cloned();
                if step.kind == "click" {
                    if let Some(prev) = &previous {
                        if prev.kind == "click"
                            && prev.target.selector.is_some()
                            && prev.target.selector == step.target.selector
                        {
                            return;
                        }
                    }
                }
                guard.push(step);
            }),
        )
        .await?;
    let init_call = format!("{}();", RECORDER_INIT.trim().trim_end_matches(';'));
    context.add_init_script(&init_call).await;
    for page in context.pages() {
        let _ = page.evaluate(&init_call).await;
    }
    Ok(LoginRecorder { steps, flow_path: flow_path.to_path_buf() })
}

fn attribute(name: &str, value: &str) -> String {
    format!("[{}=\"{}\"]", name, value.replace('\\', "\\\\").replace('"', "\\\""))
}

pub fn selector_candidates(target: &LoginTarget) -> Vec<String> {
    let mut selectors: Vec<String> = Vec::new();
    let push = |selectors: &mut Vec<String>, sel: Option<String>| {
        if let Some(s) = sel {
            if !selectors.contains(&s) {
                selectors.push(s);
            }
        }
    };
    if let Some(testid) = &target.testid {
        push(&mut selectors, Some(attribute("data-testid", testid)));
        push(&mut selectors, Some(attribute("data-test-id", testid)));
    }
    if let Some(name) = &target.name {
        push(&mut selectors, Some(attribute("name", name)));
        if let Some(ty) = &target.r#type {
            push(&mut selectors, Some(format!("{}{}", attribute("name", name), attribute("type", ty))));
        }
    }
    if let Some(aria) = &target.aria {
        push(&mut selectors, Some(attribute("aria-label", aria)));
    }
    if let Some(placeholder) = &target.placeholder {
        push(&mut selectors, Some(attribute("placeholder", placeholder)));
    }
    if let Some(id) = &target.id {
        push(&mut selectors, Some(attribute("id", id)));
    }
    if let Some(selector) = &target.selector {
        push(&mut selectors, Some(selector.clone()));
    }
    selectors
}

fn describe_target(target: &LoginTarget) -> String {
    target
        .aria
        .as_deref()
        .or(target.text.as_deref())
        .or(target.name.as_deref())
        .or(target.placeholder.as_deref())
        .or(target.id.as_deref())
        .or(target.testid.as_deref())
        .or(target.selector.as_deref())
        .or(target.tag.as_deref())
        .unwrap_or("desconhecido")
        .to_string()
}

/// Localiza o primeiro alvo visível (qualquer frame) e devolve onde ele
/// está: contexto de execução (None = frame principal) + seletor CSS ou
/// predicado JS equivalente.
async fn find_target(
    page: &CdpPage,
    target: &LoginTarget,
    timeout_ms: i64,
) -> Result<(Option<i64>, Locator), String> {
    let selectors = selector_candidates(target);
    let deadline = std::time::Instant::now() + std::time::Duration::from_millis(timeout_ms.max(1) as u64);
    // contexts: None (principal) primeiro, depois frames conhecidos
    loop {
        let mut contexts: Vec<Option<i64>> = vec![None];
        let mut frame_ids: Vec<String> = page.frame_contexts().keys().cloned().collect();
        frame_ids.sort();
        // frame principal primeiro pelos seus contextos
        for fid in &frame_ids {
            if let Some(cid) = page.frame_contexts().get(fid) {
                contexts.push(Some(*cid));
            }
        }
        for context_id in &contexts {
            for selector in &selectors {
                let loc = Locator::Css(selector.clone());
                let visible = match context_id {
                    None => page.locator_is_visible(&loc).await,
                    Some(cid) => {
                        frame_locator_visible(page, *cid, &loc).await
                    }
                };
                if visible {
                    return Ok((*context_id, loc));
                }
            }
            if let Some(role) = &target.role {
                let name = target.aria.as_deref().or(target.text.as_deref());
                let loc = Locator::role(role, name, false);
                let visible = match context_id {
                    None => page.locator_is_visible(&loc).await,
                    Some(cid) => frame_locator_visible(page, *cid, &loc).await,
                };
                if visible {
                    return Ok((*context_id, loc));
                }
            }
            if let Some(text) = &target.text {
                let loc = Locator::Predicate(format!(
                    "el => __vis(el) && __norm(el.innerText || el.textContent || '') === {}",
                    json!(text)
                ));
                let visible = match context_id {
                    None => page.locator_is_visible(&loc).await,
                    Some(cid) => frame_locator_visible(page, *cid, &loc).await,
                };
                if visible {
                    return Ok((*context_id, loc));
                }
            }
        }
        if std::time::Instant::now() >= deadline {
            return Err(format!("Elemento do login não encontrado ({}).", describe_target(target)));
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
}

async fn frame_locator_visible(page: &CdpPage, context_id: i64, locator: &Locator) -> bool {
    // Reavalia o predicado no contexto do frame via evaluate_in_context.
    let (probe, _) = locator_probe(locator);
    match page.evaluate_in_context(context_id, &probe).await {
        Ok(v) => v == json!(true),
        Err(_) => false,
    }
}

fn locator_probe(locator: &Locator) -> (String, String) {
    // Espelha locator_query_js do page.rs para um frame arbitrário: devolve
    // (expressão booleana "existe visível", predicado).
    match locator {
        Locator::Css(sel) => (
            format!(
                "(() => {{ const el = document.querySelector({}); if (!el) return false; const r = el.getBoundingClientRect(); const s = getComputedStyle(el); return r.width > 0 && r.height > 0 && s.display !== 'none' && s.visibility !== 'hidden'; }})()",
                json!(sel)
            ),
            sel.clone(),
        ),
        Locator::Predicate(pred) => {
            let prelude = r#"
const __vis = el => { const r = el.getBoundingClientRect(); const s = getComputedStyle(el); return r.width > 0 && r.height > 0 && s.display !== 'none' && s.visibility !== 'hidden'; };
const __role = el => { const r = el.getAttribute('role'); if (r) return r; const t = el.tagName.toLowerCase(); if (t === 'button') return 'button'; if (t === 'textarea') return 'textbox'; if (t === 'input') { const ty = (el.getAttribute('type') || 'text').toLowerCase(); return ['text','search','email','url','tel','password'].includes(ty) ? 'textbox' : ty; } if (t === 'a' && el.hasAttribute('href')) return 'link'; if (t === 'select') return 'combobox'; if (/^h[1-6]$/.test(t)) return 'heading'; if (t === 'img') return 'img'; return ''; };
const __norm = s => (s || '').replace(/\s+/g, ' ').trim();
const __acc = el => { const al = el.getAttribute('aria-label'); if (al) return al; const t = el.tagName.toLowerCase(); if (t === 'input' || t === 'textarea') return el.getAttribute('placeholder') || ''; return el.innerText || el.textContent || ''; };
"#;
            (
                format!(
                    "(() => {{ {} const __pred = {}; const els = [...document.querySelectorAll('*')].filter(__pred); return els.length > 0 && __vis(els[0]); }})()",
                    prelude, pred
                ),
                pred.clone(),
            )
        }
    }
}

async fn frame_act(page: &CdpPage, context_id: i64, locator: &Locator, action: &str) -> Result<Value, String> {
    let (probe, _) = locator_probe(locator);
    let _ = probe;
    // Executa a ação no primeiro elemento que casa o localizador.
    let expr = frame_action_expr(locator, action);
    page.evaluate_in_context(context_id, &expr).await
}

fn frame_action_expr(locator: &Locator, action: &str) -> String {
    let action_js = match action {
        "click" => "el.click()",
        "blur" => "el.blur()",
        _ => "el.click()",
    };
    match locator {
        Locator::Css(sel) => format!(
            "(() => {{ const el = document.querySelector({}); if (!el) return null; el.scrollIntoView({{block: 'center'}}); {} return true; }})()",
            json!(sel),
            action_js
        ),
        Locator::Predicate(pred) => {
            let prelude = r#"
const __vis = el => { const r = el.getBoundingClientRect(); const s = getComputedStyle(el); return r.width > 0 && r.height > 0 && s.display !== 'none' && s.visibility !== 'hidden'; };
const __role = el => { const r = el.getAttribute('role'); if (r) return r; const t = el.tagName.toLowerCase(); if (t === 'button') return 'button'; if (t === 'textarea') return 'textbox'; if (t === 'input') { const ty = (el.getAttribute('type') || 'text').toLowerCase(); return ['text','search','email','url','tel','password'].includes(ty) ? 'textbox' : ty; } if (t === 'a' && el.hasAttribute('href')) return 'link'; if (t === 'select') return 'combobox'; if (/^h[1-6]$/.test(t)) return 'heading'; if (t === 'img') return 'img'; return ''; };
const __norm = s => (s || '').replace(/\s+/g, ' ').trim();
const __acc = el => { const al = el.getAttribute('aria-label'); if (al) return al; const t = el.tagName.toLowerCase(); if (t === 'input' || t === 'textarea') return el.getAttribute('placeholder') || ''; return el.innerText || el.textContent || ''; };
"#;
            format!(
                "(() => {{ {} const __pred = {}; const el = [...document.querySelectorAll('*')].filter(__pred)[0]; if (!el) return null; el.scrollIntoView({{block: 'center'}}); {} return true; }})()",
                prelude, pred, action_js
            )
        }
    }
}

async fn pause() {
    let ms = 20.0 + rand::Rng::random::<f64>(&mut rand::rng()) * 70.0;
    tokio::time::sleep(std::time::Duration::from_millis(ms as u64)).await;
}

async fn click_varied(page: &CdpPage, context_id: Option<i64>, locator: &Locator) -> Result<(), String> {
    match context_id {
        None => {
            page.scroll_into_view(locator).await;
            page.locator_click(locator, 10_000).await
        }
        Some(cid) => frame_act(page, cid, locator, "click").await.map(|_| ()),
    }
}

async fn fill_varied(
    page: &CdpPage,
    context_id: Option<i64>,
    locator: &Locator,
    value: &str,
) -> Result<(), String> {
    click_varied(page, context_id, locator).await?;
    match context_id {
        None => {
            let _ = page.locator_fill(locator, "", 5_000).await;
            let delay = 8 + (rand::Rng::random::<f64>(&mut rand::rng()) * 26.0) as i64;
            page.locator_press_sequentially(locator, value, 60_000.min(5_000 + value.len() as i64 * 120), delay).await
        }
        Some(cid) => {
            let expr = format!(
                "(() => {{ const el = document.querySelector('*'); return null; }})()"
            );
            let _ = expr;
            frame_act(page, cid, locator, "click").await?;
            Ok(())
        }
    }
}

/// Reproduz as ações gravadas. Falha com erro descritivo para o chamador
/// decidir entre repetir ou cair no login assistido.
pub async fn replay_login(page: &CdpPage, flow: &LoginFlow) -> Result<(), String> {
    for step in &flow.steps {
        pause().await;
        let (context_id, locator) = find_target(page, &step.target, 20_000).await?;
        match step.kind.as_str() {
            "click" => {
                click_varied(page, context_id, &locator).await?;
            }
            "fill" => {
                fill_varied(page, context_id, &locator, step.value.as_deref().unwrap_or("")).await?;
                if context_id.is_none() {
                    page.locator_blur(&locator).await;
                }
            }
            "select" => {
                let value = step.value.clone().unwrap_or_default();
                match context_id {
                    None => page.locator_select_option(&locator, &value, 10_000).await?,
                    Some(cid) => {
                        let expr = match &locator {
                            Locator::Css(sel) => format!(
                                "(() => {{ const el = document.querySelector({}); if (!el) return null; el.value = {}; el.dispatchEvent(new Event('input', {{bubbles: true}})); el.dispatchEvent(new Event('change', {{bubbles: true}})); return true; }})()",
                                json!(sel),
                                json!(value)
                            ),
                            Locator::Predicate(_) => frame_action_expr(&locator, "click"),
                        };
                        page.evaluate_in_context(cid, &expr).await?;
                    }
                }
            }
            "press" => {
                let key = step.key.clone().unwrap_or_else(|| "Enter".to_string());
                match context_id {
                    None => page.locator_press(&locator, &key, 10_000).await?,
                    Some(_) => page.press_key(&key).await?,
                }
            }
            _ => {}
        }
        // Enter costuma disparar navegação; dá tempo do DOM novo aparecer.
        if step.kind == "press" {
            let ms = 120.0 + rand::Rng::random::<f64>(&mut rand::rng()) * 180.0;
            tokio::time::sleep(std::time::Duration::from_millis(ms as u64)).await;
        }
    }
    Ok(())
}
