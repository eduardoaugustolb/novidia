//! Interação com a página do Playground — port de
//! `backend/playground/page.ts` sobre o adaptador CDP.

use crate::models::{adapter, ModelId};
use crate::playground::cdp::{CdpPage, Locator, WaitState};
use serde_json::Value;
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub const PREDICTION_PATTERN_PREFIX: &str = "https://buildapi.ngc.nvidia.com/v2/predict/";

#[derive(Debug)]
pub struct GenerationNotStartedError(pub String);

impl std::fmt::Display for GenerationNotStartedError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}
impl std::error::Error for GenerationNotStartedError {}

async fn sleep_ms(ms: u64) {
    tokio::time::sleep(Duration::from_millis(ms)).await;
}

pub async fn playground_signed_in(page: &CdpPage) -> Result<bool, String> {
    let url = page.url().await;
    let Ok(parsed) = url::Url::parse(&url) else {
        return Ok(false);
    };
    if parsed.origin().ascii_serialization() != "https://build.nvidia.com" {
        return Ok(false);
    }
    // shortcut: usa o botão autenticado da NVIDIA, revise o seletor se o cabeçalho mudar.
    Ok(page.locator_is_visible(&Locator::css("header button[aria-label=\"Profile\"]")).await)
}

fn generation_events(body: &str, streaming: bool) -> Result<Vec<Value>, String> {
    let payloads: Vec<String> = if streaming {
        body.lines()
            .filter(|line| line.starts_with("data:"))
            .map(|line| line[5..].trim().to_string())
            .collect()
    } else {
        vec![body.to_string()]
    };
    let mut out = Vec::new();
    for data in payloads {
        if data.is_empty() || data == "[DONE]" {
            continue;
        }
        out.push(serde_json::from_str::<Value>(&data).map_err(|e| e.to_string())?);
    }
    Ok(out)
}

fn acknowledge_locator() -> Locator {
    Locator::css_has_text("dialog[open] button", "^Acknowledge & Continue$")
}

fn privacy_locator() -> Locator {
    Locator::Predicate(
        "el => __vis(el) && el.matches('#onetrust-banner-sdk, #onetrust-pc-sdk')".to_string(),
    )
}

fn accept_locator() -> Locator {
    Locator::css("#onetrust-accept-btn-handler")
}

/**
 * Os avisos do Playground aparecem por modelo, não por sessão. Sem isto, o
 * primeiro acesso a um modelo novo quebra a geração em vez de seguir viagem.
 */
pub async fn accept_consent(page: &CdpPage, timeout_ms: i64) {
    let deadline = std::time::Instant::now() + Duration::from_millis(timeout_ms.max(0) as u64);
    while std::time::Instant::now() < deadline {
        let mut acted = false;
        if page.locator_is_visible(&acknowledge_locator()).await {
            if page.locator_click(&acknowledge_locator(), 5_000).await.is_ok() {
                acted = true;
            }
        }
        if page.locator_count(&privacy_locator()).await > 0 {
            if page.locator_is_visible(&accept_locator()).await {
                if page.locator_click(&accept_locator(), 5_000).await.is_ok() {
                    acted = true;
                }
            }
        }
        if !acted {
            return;
        }
        sleep_ms(150).await;
    }
}

fn chat_textbox() -> Locator {
    Locator::role("textbox", Some("chat prompt"), true)
}
fn send_button() -> Locator {
    Locator::role("button", Some("Send"), true)
}
fn tools_button() -> Locator {
    Locator::css("button[aria-controls=\"tools-side-panel\"]")
}

async fn wait_send_enabled(page: &CdpPage, timeout_ms: i64) -> bool {
    let deadline = std::time::Instant::now() + Duration::from_millis(timeout_ms.max(0) as u64);
    loop {
        if page.locator_is_enabled(&send_button()).await {
            return true;
        }
        if std::time::Instant::now() >= deadline {
            return false;
        }
        sleep_ms(90).await;
    }
}

async fn clear_notices(
    page: &CdpPage,
    headed: bool,
    consent: &Locator,
    privacy: &Locator,
) -> Result<(), String> {
    if headed {
        page.wait_for_locator(consent, WaitState::Hidden, 60_000).await?;
        page.wait_for_locator(privacy, WaitState::Hidden, 60_000).await?;
        return Ok(());
    }
    accept_consent(page, 20_000).await;
    if page.locator_is_visible(consent).await {
        return Err("Aviso de uso pendente (Acknowledge & Continue).".to_string());
    }
    if page.locator_count(privacy).await > 0 {
        return Err("O aviso de privacidade está aberto. Escolha sua preferência na janela.".to_string());
    }
    Ok(())
}

pub async fn submit_prompt(
    page: &CdpPage,
    prompt: &str,
    headed: bool,
    tools: bool,
    set_stage: &(dyn Fn(&str) + Send + Sync),
) -> Result<(), String> {
    let consent = acknowledge_locator();
    let privacy = privacy_locator();

    if tools {
        page.wait_for_locator(&tools_button(), WaitState::Attached, 30_000).await?;
    }
    if headed {
        eprintln!("O CLI vai preencher e enviar o prompt. Conclua qualquer aviso ou verificação na janela.");
    }
    clear_notices(page, headed, &consent, &privacy).await?;

    if tools {
        set_stage("ativar as ferramentas");
        let panel = Locator::css("#tools-side-panel");
        let toggle = Locator::role_regex("switch", "Activate All Tools|tools enabled");
        let mut attempt = 0;
        loop {
            page.locator_click(&tools_button(), 10_000).await?;
            match page.locator_check(&toggle, 5_000).await {
                Ok(()) => break,
                Err(e) => {
                    if attempt > 0 || page.locator_is_visible(&panel).await {
                        return Err(e);
                    }
                }
            }
            attempt += 1;
        }
        page.locator_click(&Locator::role("button", Some("Close Side Panel"), true), 10_000).await?;
        page.wait_for_locator(&panel, WaitState::Hidden, 10_000).await?;
    }

    set_stage("preencher o campo do chat");
    let textbox = chat_textbox();
    let send = send_button();
    let text: String = prompt.replace("\r\n", "\n").replace('\r', "\n");
    page.locator_fill(&textbox, &text, 10_000).await?;
    if !tools {
        // O textarea pode aceitar o texto antes de o React processar eventos de input.
        let either = || async {
            let deadline = std::time::Instant::now() + Duration::from_millis(30_000);
            loop {
                if page.locator_count(&send).await > 0 || page.locator_count(&tools_button()).await > 0 {
                    return Ok::<(), String>(());
                }
                if std::time::Instant::now() >= deadline {
                    return Err("Timeout 30000ms aguardando elemento".to_string());
                }
                sleep_ms(90).await;
            }
        };
        either().await?;
        clear_notices(page, headed, &consent, &privacy).await?;
        if !page.locator_is_enabled(&send).await || page.locator_input_value(&textbox).await != text {
            page.locator_fill(&textbox, "", 10_000).await?;
            page.locator_fill(&textbox, &text, 10_000).await?;
        }
        if !page.locator_is_enabled(&send).await {
            let _ = wait_send_enabled(page, 1_500).await;
            if !page.locator_is_enabled(&send).await {
                clear_notices(page, headed, &consent, &privacy).await?;
                page.locator_fill(&textbox, "", 10_000).await?;
                page.locator_fill(&textbox, &text, 10_000).await?;
            }
        }
    }
    if page.locator_input_value(&textbox).await != text {
        return Err("O campo do chat não reteve o prompt completo.".to_string());
    }
    set_stage("clicar em Send");
    page.locator_click(&send, 10_000).await?;
    set_stage("aguardar a requisição de geração");
    Ok(())
}

pub async fn ask(
    page: &CdpPage,
    prompt: &str,
    headed: bool,
    tools: bool,
    navigate: bool,
    model: ModelId,
    timeout_ms: Option<i64>,
) -> Result<String, AskError> {
    let timeout = timeout_ms.unwrap_or(if headed {
        300_000
    } else if tools {
        180_000
    } else {
        90_000
    });
    if navigate {
        let url = adapter(model.as_str()).map(|a| a.page).unwrap_or("");
        page.goto(url, 30_000).await.map_err(|e| AskError::Other(format!("Falha ao preparar o chat. {e}")))?;
    }
    let hint = "Para interagir com a página, use bun run playground ask --headed com o mesmo prompt.";
    let stage = Arc::new(Mutex::new("preparar o chat".to_string()));
    let stage2 = stage.clone();
    let page2 = page.clone();
    let prompt_owned = prompt.to_string();
    let submit_handle = tokio::spawn(async move {
        let page_ref = page2.clone();
        let stage_ref = stage2.clone();
        submit_prompt(
            &page_ref,
            &prompt_owned,
            headed,
            tools,
            &move |s: &str| {
                *stage_ref.lock().unwrap() = s.to_string();
            },
        )
        .await
    });

    let deadline = std::time::Instant::now() + Duration::from_millis(timeout.max(1) as u64);
    let mut submit_handle = Some(submit_handle);
    let mut submit_error: Option<String> = None;
    loop {
        if submit_handle.as_ref().map(|h| h.is_finished()).unwrap_or(false) {
            match submit_handle.take().unwrap().await {
                Ok(Ok(())) => {}
                Ok(Err(e)) => {
                    let current_stage = stage.lock().unwrap().clone();
                    if headed && !page.is_closed() && current_stage == "clicar em Send" {
                        eprintln!("O prompt foi preenchido. Se necessário, feche os avisos e clique em Send na janela.");
                    } else {
                        submit_error = Some(e);
                    }
                }
                Err(e) => {
                    submit_error = Some(e.to_string());
                }
            }
        }
        if let Some(detail) = &submit_error {
            let current_stage = stage.lock().unwrap().clone();
            if headed && page.is_closed() {
                return Err(AskError::Other(
                    "A janela fechou antes de o CLI receber a resposta. Na próxima execução, deixe a janela aberta até a resposta aparecer no terminal.".to_string(),
                ));
            }
            let first = detail.split('\n').next().unwrap_or("");
            return Err(AskError::Other(format!("Falha ao {current_stage}. {first} {hint}")));
        }
        let obs = page.last_predict();
        if let Some(obs) = &obs {
            if let Some(failed) = &obs.failed {
                let current_stage = stage.lock().unwrap().clone();
                let first = format!("Requisição interrompida pelo navegador ({failed}).");
                return Err(AskError::Other(format!("Falha ao {current_stage}. {first} {hint}")));
            }
            if obs.finished {
                let status = obs.status.unwrap_or(0);
                let headers = obs.headers.clone();
                let body = page.predict_response_body(&obs.request_id).await.unwrap_or_default();
                let content_type = headers.get("content-type").cloned().unwrap_or_default();
                let streaming = content_type.contains("text/event-stream");
                let is_final = if status >= 400 || !(200..300).contains(&status) && status != 0 {
                    true
                } else {
                    match generation_events(&body, streaming) {
                        Ok(events) => {
                            if events.iter().any(|e| e.get("error").is_some()) {
                                true
                            } else if !events.iter().any(|e| {
                                e.get("choices")
                                    .and_then(|c| c.as_array())
                                    .and_then(|a| a.first())
                                    .and_then(|c| c.get("finish_reason"))
                                    .and_then(|f| f.as_str())
                                    == Some("tool_calls")
                            }) {
                                true
                            } else {
                                *stage.lock().unwrap() = "aguardar a resposta após a chamada de ferramenta".to_string();
                                false
                            }
                        }
                        Err(_) => true,
                    }
                };
                if is_final {
                    return finish_ask(body, status, &headers, navigate, hint).await;
                }
                // tool_calls: aguarda a próxima requisição de geração
                *page.0.last_predict.lock().unwrap() = None;
            }
        }
        if std::time::Instant::now() >= deadline {
            let current_stage = stage.lock().unwrap().clone();
            let request_started = page.last_predict().is_some();
            if headed && page.is_closed() {
                return Err(AskError::Other(
                    "A janela fechou antes de o CLI receber a resposta. Na próxima execução, deixe a janela aberta até a resposta aparecer no terminal.".to_string(),
                ));
            }
            if !request_started && current_stage == "aguardar a requisição de geração" {
                return Err(AskError::NotStarted(format!(
                    "O navegador não registrou o POST de geração. Timeout {timeout}ms {hint}"
                )));
            }
            return Err(AskError::Other(format!("Falha ao {current_stage}. Timeout {timeout}ms {hint}")));
        }
        if page.is_closed() && headed {
            return Err(AskError::Other(
                "A janela fechou antes de o CLI receber a resposta. Na próxima execução, deixe a janela aberta até a resposta aparecer no terminal.".to_string(),
            ));
        }
        sleep_ms(120).await;
    }
}

#[derive(Debug)]
pub enum AskError {
    NotStarted(String),
    Other(String),
}

impl std::fmt::Display for AskError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            AskError::NotStarted(s) | AskError::Other(s) => write!(f, "{s}"),
        }
    }
}
impl std::error::Error for AskError {}

async fn finish_ask(body: String, status: i64, headers: &std::collections::HashMap<String, String>, navigate: bool, hint: &str) -> Result<String, AskError> {
    let ok = (200..300).contains(&status);
    if !ok {
        let problem: Option<Value> = serde_json::from_str(&body).ok();
        let captcha = if problem.as_ref().and_then(|p| p.get("detail")).and_then(|d| d.as_str()) == Some("Captcha required") {
            " CAPTCHA exigido."
        } else {
            ""
        };
        let status_text = if status == 0 { "indisponível".to_string() } else { status.to_string() };
        return Err(AskError::Other(format!("A NVIDIA recusou a requisição (HTTP {status_text}).{captcha} {hint}")));
    }
    let content_type = headers.get("content-type").cloned().unwrap_or_default();
    if !content_type.contains("text/event-stream") {
        if !navigate {
            return Ok(body);
        }
        let result: Value = serde_json::from_str(&body).map_err(|_| AskError::Other("Resposta de geração incompleta.".to_string()))?;
        let choice = result.get("choices").and_then(|c| c.as_array()).and_then(|a| a.first());
        let finish = choice.and_then(|c| c.get("finish_reason")).and_then(|f| f.as_str()).unwrap_or("");
        let content = choice
            .and_then(|c| c.get("message"))
            .and_then(|m| m.get("content"))
            .and_then(|c| c.as_str());
        return match (finish, content) {
            ("stop", Some(text)) => Ok(text.to_string()),
            _ => Err(AskError::Other("Resposta de geração incompleta.".to_string())),
        };
    }
    let events = generation_events(&body, true).map_err(|e| AskError::Other(e))?;
    let mut answer = String::new();
    let mut finish_reason: Option<String> = None;
    for event in &events {
        if event.get("error").is_some() {
            return Err(AskError::Other("A NVIDIA retornou um erro durante a geração.".to_string()));
        }
        if let Some(fr) = event
            .get("choices")
            .and_then(|c| c.as_array())
            .and_then(|a| a.first())
            .and_then(|c| c.get("finish_reason"))
            .and_then(|f| f.as_str())
        {
            finish_reason = Some(fr.to_string());
        }
        if let Some(text) = event
            .get("choices")
            .and_then(|c| c.as_array())
            .and_then(|a| a.first())
            .and_then(|c| c.get("delta"))
            .and_then(|d| d.get("content"))
            .and_then(|c| c.as_str())
        {
            answer.push_str(text);
        }
    }
    if answer.is_empty() || (navigate && finish_reason.as_deref() != Some("stop")) {
        return Err(AskError::Other("Resposta de geração incompleta.".to_string()));
    }
    Ok(answer)
}
