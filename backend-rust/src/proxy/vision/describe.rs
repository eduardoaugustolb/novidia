//! Descrição de imagens, bridge de mensagens e benchmark — port das
//! funções de `createVisionManager` em `backend/proxy/vision.ts`.

use super::images::{extract_image_url, has_images_in_messages, parse_data_url, ParsedDataUrl};
use super::stats;
use super::{VisionManager, VisionModelPolicy};
use crate::dashboard_state::VisionOutcomeRecord;
use crate::models::{vision_adapter, ModelId, VisionModelId};
use crate::proxy::errors::{classify, UpstreamError};
use crate::proxy::signal::AbortSignal;
use async_trait::async_trait;
use base64::Engine;
use serde::Serialize;
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};
use tokio::sync::Notify;

pub type FetchBytes = (i64, Option<String>, Vec<u8>);

#[async_trait]
pub trait ImageFetcher: Send + Sync {
    async fn fetch(&self, url: &str, signal: &AbortSignal) -> Result<FetchBytes, String>;
}

pub struct ReqwestImageFetcher {
    pub client: reqwest::Client,
}

impl ReqwestImageFetcher {
    pub fn new() -> Self {
        ReqwestImageFetcher { client: reqwest::Client::new() }
    }
}

impl Default for ReqwestImageFetcher {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl ImageFetcher for ReqwestImageFetcher {
    async fn fetch(&self, url: &str, signal: &AbortSignal) -> Result<FetchBytes, String> {
        if signal.aborted() {
            return Err("abortado".to_string());
        }
        let resp = self
            .client
            .get(url)
            .timeout(std::time::Duration::from_millis(4_000))
            .send()
            .await
            .map_err(|e| e.to_string())?;
        let status = resp.status().as_u16() as i64;
        let content_type = resp
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .map(|s| s.to_string());
        let bytes = resp.bytes().await.map_err(|e| e.to_string())?.to_vec();
        Ok((status, content_type, bytes))
    }
}

#[async_trait]
pub trait VisionInvoker: Send + Sync {
    async fn invoke(
        &self,
        model: VisionModelId,
        payload: Value,
        signal: AbortSignal,
    ) -> Result<super::VisionInvokeResult, UpstreamError>;
}

#[derive(Debug, Clone)]
pub struct DescribeOutcome {
    pub description: String,
    pub vision_model: VisionModelId,
    pub duration_ms: i64,
    pub cache_hit: bool,
}

pub struct InflightEntry {
    pub result: Mutex<Option<Result<DescribeOutcome, UpstreamError>>>,
    pub notify: Notify,
}

struct Resolved {
    url: Option<String>,
    approx_bytes: Option<i64>,
    ineligible_reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct BenchmarkResult {
    pub model: String,
    pub ok: bool,
    pub ttft_ms: Option<i64>,
    pub duration_ms: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub transport: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub preview: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

pub struct BridgeResult {
    pub messages: Vec<Value>,
    pub described_images: usize,
    pub cache_hits: usize,
    pub total_vision_ms: i64,
}

fn utf16_take(s: &str, n: usize) -> String {
    let units: Vec<u16> = s.encode_utf16().take(n).collect();
    String::from_utf16_lossy(&units)
}

fn deterministic_hash36(text: &str) -> String {
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};
    let mut hasher = DefaultHasher::new();
    text.hash(&mut hasher);
    let mut n = hasher.finish();
    if n == 0 {
        return "0".to_string();
    }
    let mut out = String::new();
    while n > 0 {
        let d = (n % 36) as u8;
        out.push(if d < 10 { (b'0' + d) as char } else { (b'a' + d - 10) as char });
        n /= 36;
    }
    out.chars().rev().collect()
}

/// Sinal combinado cliente+timeout, com a razão do timeout quando estoura.
fn attempt_signals(client: &AbortSignal, timeout_ms: i64, model: VisionModelId) -> (AbortSignal, tokio::task::JoinHandle<()>, tokio::task::JoinHandle<()>) {
    let attempt = AbortSignal::new();
    let client2 = client.clone();
    let attempt2 = attempt.clone();
    let watcher = tokio::spawn(async move {
        client2.wait_aborted().await;
        attempt2.abort();
    });
    let attempt3 = attempt.clone();
    let timer = tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(timeout_ms.max(0) as u64)).await;
        attempt3.abort_with(Some(UpstreamError::new(
            504,
            format!("Timeout no modelo de visão {}.", model.as_str()),
        )));
    });
    (attempt, watcher, timer)
}

impl VisionManager {
    async fn resolve_url_for_model(
        &self,
        model: VisionModelId,
        raw_url: &str,
        signal: &AbortSignal,
    ) -> Resolved {
        let parsed: Option<ParsedDataUrl> = parse_data_url(raw_url);
        if model == VisionModelId::NemotronOmni {
            return Resolved { url: Some(raw_url.to_string()), approx_bytes: parsed.as_ref().map(|p| p.approx_bytes), ineligible_reason: None };
        }
        let max_b64 = vision_adapter(VisionModelId::PaliGemma.as_str()).and_then(|a| a.max_base64_chars).unwrap_or(180_000);
        if let Some(data) = &parsed {
            if data.base64.encode_utf16().count() > max_b64 {
                return Resolved {
                    url: None,
                    approx_bytes: Some(data.approx_bytes),
                    ineligible_reason: Some("Imagem excede 180 KB base64 (limite do PaliGemma)".to_string()),
                };
            }
            return Resolved { url: Some(raw_url.to_string()), approx_bytes: Some(data.approx_bytes), ineligible_reason: None };
        }
        if raw_url.to_ascii_lowercase().starts_with("http://") || raw_url.to_ascii_lowercase().starts_with("https://") {
            match self.fetcher.fetch(raw_url, signal).await {
                Ok((status, content_type, bytes)) => {
                    if !(200..300).contains(&status) {
                        return Resolved {
                            url: None,
                            approx_bytes: None,
                            ineligible_reason: Some(format!("HTTP {status} ao baixar imagem para PaliGemma")),
                        };
                    }
                    let b64 = base64::engine::general_purpose::STANDARD.encode(&bytes);
                    if b64.len() > max_b64 {
                        return Resolved {
                            url: None,
                            approx_bytes: Some(bytes.len() as i64),
                            ineligible_reason: Some("Imagem remota excede 180 KB base64 (limite do PaliGemma)".to_string()),
                        };
                    }
                    let mime = content_type
                        .unwrap_or_else(|| "image/jpeg".to_string())
                        .split(';')
                        .next()
                        .unwrap_or("image/jpeg")
                        .trim()
                        .to_string();
                    Resolved {
                        url: Some(format!("data:{mime};base64,{b64}")),
                        approx_bytes: Some(bytes.len() as i64),
                        ineligible_reason: None,
                    }
                }
                Err(_) => Resolved {
                    url: None,
                    approx_bytes: None,
                    ineligible_reason: Some("Falha ao baixar URL de imagem para PaliGemma".to_string()),
                },
            }
        } else {
            Resolved {
                url: None,
                approx_bytes: None,
                ineligible_reason: Some("Formato de URL de imagem não suportado pelo PaliGemma".to_string()),
            }
        }
    }

    fn build_vision_payload(&self, model: VisionModelId, image_url: &str, context_text: &str) -> Value {
        let config = self.inner.lock().unwrap().config.clone();
        let prompt = if context_text.is_empty() {
            config.vision_prompt.clone()
        } else {
            format!("{}\n\nContexto do usuário: {}", config.vision_prompt, utf16_take(context_text, 300))
        };
        if model == VisionModelId::PaliGemma {
            json!({
                "messages": [{
                    "role": "user",
                    "content": [
                        {"type": "text", "text": prompt},
                        {"type": "image_url", "image_url": image_url}
                    ]
                }],
                "max_tokens": config.paligemma_max_tokens,
                "temperature": config.paligemma_temperature,
                "top_p": 0.7,
                "stream": true
            })
        } else {
            json!({
                "model": "nvidia/nemotron-3-nano-omni-30b-a3b-reasoning",
                "messages": [{
                    "role": "user",
                    "content": [
                        {"type": "text", "text": prompt},
                        {"type": "image_url", "image_url": {"url": image_url}}
                    ]
                }],
                "max_tokens": config.nemotron_max_tokens,
                "reasoning_budget": config.nemotron_reasoning_budget,
                "temperature": config.nemotron_temperature,
                "top_p": 0.95,
                "stream": true
            })
        }
    }

    pub async fn describe_single_image(
        self: &Arc<Self>,
        raw_url: &str,
        context_text: &str,
        signal: &AbortSignal,
        target_model: Option<ModelId>,
        source: &str,
        skip_cache: bool,
    ) -> Result<DescribeOutcome, UpstreamError> {
        let invoker = self.invoker.lock().unwrap().clone();
        if invoker.is_none() {
            return Err(UpstreamError::new(503, "Executor de visão não configurado.".to_string()));
        }
        let invoker = invoker.unwrap();
        let parsed = parse_data_url(raw_url);
        let approx_bytes = parsed.as_ref().map(|p| p.approx_bytes);
        let (cache_enabled, cache_ttl) = {
            let inner = self.inner.lock().unwrap();
            (inner.config.cache_enabled, inner.config.cache_ttl_ms)
        };
        let use_cache = !skip_cache && cache_enabled && cache_ttl > 0;
        let cache_key = deterministic_hash36(&format!(
            "{}\0{}\0{}",
            raw_url,
            utf16_take(context_text, 300),
            self.inner.lock().unwrap().config.vision_prompt
        ));

        if use_cache {
            let now = self.now();
            let hit = {
                let mut inner = self.inner.lock().unwrap();
                match inner.cache.iter().position(|(k, _)| *k == cache_key) {
                    Some(pos) if now < inner.cache[pos].1.expires_at => Some(inner.cache[pos].1.clone()),
                    Some(pos) => {
                        inner.cache.remove(pos);
                        None
                    }
                    None => None,
                }
            };
            if let Some(hit) = hit {
                self.record_outcome(
                    &VisionOutcomeRecord {
                        at: None,
                        vision_model: hit.model.as_str().to_string(),
                        target_model: target_model.map(|m| m.as_str().to_string()),
                        account: None,
                        transport: None,
                        source: source.to_string(),
                        decision_reason: Some("cache".to_string()),
                        ok: true,
                        timed_out: Some(false),
                        cache_hit: Some(true),
                        failure_kind: None,
                        ttft_ms: None,
                        duration_ms: 0.0,
                        image_bytes: approx_bytes.map(|v| v as f64),
                        output_chars: Some(hit.text.encode_utf16().count() as f64),
                        failover_from: None,
                    },
                    None,
                );
                return Ok(DescribeOutcome {
                    description: hit.text,
                    vision_model: hit.model,
                    duration_ms: 0,
                    cache_hit: true,
                });
            }
            let pending = self.inflight.lock().unwrap().get(&cache_key).cloned();
            if let Some(entry) = pending {
                loop {
                    if let Some(result) = entry.result.lock().unwrap().clone() {
                        return result;
                    }
                    entry.notify.notified().await;
                }
            }
        }

        let entry = Arc::new(InflightEntry { result: Mutex::new(None), notify: Notify::new() });
        if use_cache {
            let existing = {
                let mut map = self.inflight.lock().unwrap();
                match map.get(&cache_key).cloned() {
                    Some(existing) => Some(existing),
                    None => {
                        map.insert(cache_key.clone(), entry.clone());
                        None
                    }
                }
            };
            if let Some(existing) = existing {
                loop {
                    if let Some(result) = existing.result.lock().unwrap().clone() {
                        return result;
                    }
                    let notified = existing.notify.notified();
                    tokio::pin!(notified);
                    let _ = notified.as_mut().enable();
                    if let Some(result) = existing.result.lock().unwrap().clone() {
                        return result;
                    }
                    notified.await;
                }
            }
        }

        let outcome = self
            .describe_task(raw_url, context_text, signal, target_model, source, approx_bytes, &cache_key, use_cache, invoker)
            .await;
        {
            *entry.result.lock().unwrap() = Some(outcome.clone());
            entry.notify.notify_waiters();
        }
        if use_cache {
            let mut map = self.inflight.lock().unwrap();
            if map.get(&cache_key).map(|e| Arc::ptr_eq(e, &entry)).unwrap_or(false) {
                map.remove(&cache_key);
            }
        }
        outcome
    }

    #[allow(clippy::too_many_arguments)]
    async fn describe_task(
        self: &Arc<Self>,
        raw_url: &str,
        context_text: &str,
        signal: &AbortSignal,
        target_model: Option<ModelId>,
        source: &str,
        approx_bytes: Option<i64>,
        cache_key: &str,
        use_cache: bool,
        invoker: Arc<dyn VisionInvoker>,
    ) -> Result<DescribeOutcome, UpstreamError> {
        let config = self.inner.lock().unwrap().config.clone();
        let enabled_available: Vec<VisionModelId> = config
            .models
            .iter()
            .map(|m| m.id())
            .filter(|m| (self.is_available)(*m))
            .collect();
        if enabled_available.is_empty() {
            return Err(UpstreamError::new(
                503,
                "Nenhum modelo de visão configurado está disponível nas conexões ativas.".to_string(),
            ));
        }
        let parsed = parse_data_url(raw_url);
        let prefilter: Vec<VisionModelId> = enabled_available
            .iter()
            .filter(|m| {
                if **m == VisionModelId::PaliGemma {
                    if let Some(data) = &parsed {
                        let max_b64 = vision_adapter(VisionModelId::PaliGemma.as_str())
                            .and_then(|a| a.max_base64_chars)
                            .unwrap_or(180_000);
                        if data.base64.encode_utf16().count() > max_b64 {
                            return false;
                        }
                    }
                }
                true
            })
            .copied()
            .collect();
        let plan_source = if prefilter.is_empty() { enabled_available.clone() } else { prefilter };
        let now = self.now();
        let plan = {
            let mut inner = self.inner.lock().unwrap();
            let mut calls_since_probe = inner.calls_since_probe;
            let mut rr = inner.rr_cursor;
            let mut cold = inner.cold_cursor;
            let planned = stats::plan_models(
                &inner.config.clone(),
                &inner.stats,
                &plan_source,
                now,
                &mut calls_since_probe,
                &mut rr,
                &mut cold,
            );
            inner.calls_since_probe = calls_since_probe;
            inner.rr_cursor = rr;
            inner.cold_cursor = cold;
            planned
        };

        let mut last_error: Option<UpstreamError> = None;
        let mut failover_from: Option<VisionModelId> = None;
        let mut skip_reason: Option<String> = None;

        for candidate in plan {
            if signal.aborted() {
                return Err(UpstreamError::new(499, "O cliente cancelou a requisição.".to_string()));
            }
            let resolved = self.resolve_url_for_model(candidate.model, raw_url, signal).await;
            let Some(resolved_url) = resolved.url.clone() else {
                skip_reason = resolved.ineligible_reason.clone();
                if failover_from.is_none() {
                    failover_from = Some(candidate.model);
                }
                continue;
            };
            let payload = self.build_vision_payload(candidate.model, &resolved_url, context_text);
            let (attempt_signal, watcher, timer) = attempt_signals(signal, config.timeout_ms, candidate.model);
            let started_at = self.now();
            {
                let mut inner = self.inner.lock().unwrap();
                inner.stats.entry(candidate.model).or_default().in_flight += 1;
            }
            self.notify();
            let attempt_result = invoker.invoke(candidate.model, payload, attempt_signal.clone()).await;
            watcher.abort();
            timer.abort();
            // decrementa in_flight em todos os caminhos (finally do TS)
            {
                let mut inner = self.inner.lock().unwrap();
                let st = inner.stats.entry(candidate.model).or_default();
                st.in_flight = (st.in_flight - 1).max(0);
            }
            match attempt_result {
                Ok(result) => {
                    self.notify();
                    let text = result.text.trim().to_string();
                    if text.is_empty() {
                        let err = UpstreamError::new(
                            502,
                            format!("O modelo de visão {} retornou descrição vazia.", candidate.model.as_str()),
                        );
                        self.record_vision_failure(
                            candidate.model,
                            target_model,
                            source,
                            &candidate.reason,
                            failover_from,
                            &err,
                            (self.now() - started_at).max(1),
                            resolved.approx_bytes.or(approx_bytes),
                        );
                        failover_from = Some(candidate.model);
                        last_error = Some(err);
                        continue;
                    }
                    let duration_ms = result.duration_ms.max(1);
                    let duration_ms = if result.duration_ms > 0 {
                        duration_ms
                    } else {
                        (self.now() - started_at).max(1)
                    };
                    let reason = if source == "benchmark" {
                        "benchmark".to_string()
                    } else if failover_from.is_some() {
                        if skip_reason.is_some() { "oversize_fallback".to_string() } else { "failover".to_string() }
                    } else {
                        candidate.reason.as_str().to_string()
                    };
                    self.record_outcome(
                        &VisionOutcomeRecord {
                            at: None,
                            vision_model: candidate.model.as_str().to_string(),
                            target_model: target_model.map(|m| m.as_str().to_string()),
                            account: result.account.clone(),
                            transport: result.transport.clone(),
                            source: source.to_string(),
                            decision_reason: Some(reason),
                            ok: true,
                            timed_out: Some(false),
                            cache_hit: Some(false),
                            failure_kind: None,
                            ttft_ms: result.ttft_ms.map(|v| v as f64),
                            duration_ms: duration_ms as f64,
                            image_bytes: resolved.approx_bytes.or(approx_bytes).map(|v| v as f64),
                            output_chars: Some(text.encode_utf16().count() as f64),
                            failover_from: failover_from.map(|m| m.as_str().to_string()),
                        },
                        None,
                    );
                    if use_cache {
                        let mut inner = self.inner.lock().unwrap();
                        if inner.cache.len() >= super::MAX_CACHE_ENTRIES {
                            inner.cache.remove(0);
                        }
                        let entry = super::CacheEntry {
                            text: text.clone(),
                            model: candidate.model,
                            duration_ms,
                            expires_at: self.now() + inner.config.cache_ttl_ms,
                        };
                        if let Some(slot) = inner.cache.iter_mut().find(|(k, _)| k == cache_key) {
                            slot.1 = entry;
                        } else {
                            inner.cache.push((cache_key.to_string(), entry));
                        }
                    }
                    return Ok(DescribeOutcome {
                        description: text,
                        vision_model: candidate.model,
                        duration_ms,
                        cache_hit: false,
                    });
                }
                Err(error) => {
                    self.notify();
                    if signal.aborted() {
                        return Err(error);
                    }
                    let actual = attempt_signal.reason().unwrap_or(error);
                    let duration_ms = (self.now() - started_at).max(1);
                    self.record_vision_failure(
                        candidate.model,
                        target_model,
                        source,
                        &candidate.reason,
                        failover_from,
                        &actual,
                        duration_ms,
                        resolved.approx_bytes.or(approx_bytes),
                    );
                    failover_from = Some(candidate.model);
                    last_error = Some(actual);
                }
            }
        }
        if let Some(err) = last_error {
            return Err(err);
        }
        Err(UpstreamError::new(
            422,
            skip_reason.unwrap_or_else(|| "Nenhum modelo de visão aceitou a imagem.".to_string()),
        ))
    }

    #[allow(clippy::too_many_arguments)]
    fn record_vision_failure(
        &self,
        model: VisionModelId,
        target_model: Option<ModelId>,
        source: &str,
        candidate_reason: &super::VisionDecisionReason,
        failover_from: Option<VisionModelId>,
        actual: &UpstreamError,
        duration_ms: i64,
        image_bytes: Option<i64>,
    ) {
        let failure = classify(actual);
        let timed_out = actual.status() == 504 || failure == crate::proxy::errors::FailureKind::Stall;
        let message = actual.message().split('\n').next().unwrap_or("").to_string();
        let reason = if source == "benchmark" {
            "benchmark".to_string()
        } else if failover_from.is_some() {
            "failover".to_string()
        } else {
            candidate_reason.as_str().to_string()
        };
        self.record_outcome(
            &VisionOutcomeRecord {
                at: None,
                vision_model: model.as_str().to_string(),
                target_model: target_model.map(|m| m.as_str().to_string()),
                account: None,
                transport: None,
                source: source.to_string(),
                decision_reason: Some(reason),
                ok: false,
                timed_out: Some(timed_out),
                cache_hit: Some(false),
                failure_kind: Some(failure.as_str().to_string()),
                ttft_ms: None,
                duration_ms: duration_ms as f64,
                image_bytes: image_bytes.map(|v| v as f64),
                output_chars: None,
                failover_from: failover_from.map(|m| m.as_str().to_string()),
            },
            Some(&message),
        );
    }

    pub async fn bridge_messages(
        self: &Arc<Self>,
        target_model: ModelId,
        messages: Vec<Value>,
        signal: &AbortSignal,
    ) -> Result<BridgeResult, UpstreamError> {
        if !has_images_in_messages(&Value::Array(messages.clone())) {
            return Ok(BridgeResult {
                messages,
                described_images: 0,
                cache_hits: 0,
                total_vision_ms: 0,
            });
        }
        struct ImageTask {
            msg_index: usize,
            part_index: usize,
            raw_url: String,
            context_text: String,
        }
        let mut tasks: Vec<ImageTask> = Vec::new();
        for (msg_index, msg) in messages.iter().enumerate() {
            let Some(content) = msg.get("content").and_then(|c| c.as_array()) else { continue };
            let context_text = content
                .iter()
                .filter(|p| p.get("type").and_then(|t| t.as_str()) == Some("text") && p.get("text").and_then(|t| t.as_str()).is_some())
                .map(|p| p.get("text").and_then(|t| t.as_str()).unwrap_or("").to_string())
                .collect::<Vec<_>>()
                .join(" ")
                .trim()
                .to_string();
            for (part_index, part) in content.iter().enumerate() {
                if let Some(raw_url) = extract_image_url(part) {
                    tasks.push(ImageTask { msg_index, part_index, raw_url, context_text: context_text.clone() });
                }
            }
        }
        if tasks.is_empty() {
            return Ok(BridgeResult { messages, described_images: 0, cache_hits: 0, total_vision_ms: 0 });
        }
        let config = self.inner.lock().unwrap().config.clone();
        let limit = (config.max_concurrent_images.max(1) as usize).min(tasks.len()).max(1);
        let started = self.now();
        let next_task = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let results: Arc<Mutex<Vec<Option<Result<DescribeOutcome, UpstreamError>>>>> =
            Arc::new(Mutex::new(vec![None; tasks.len()]));
        let tasks = Arc::new(tasks);
        let mut workers = Vec::new();
        for _ in 0..limit {
            let manager = self.clone();
            let tasks2 = tasks.clone();
            let results2 = results.clone();
            let next2 = next_task.clone();
            let signal2 = signal.clone();
            workers.push(tokio::spawn(async move {
                loop {
                    let idx = next2.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    if idx >= tasks2.len() {
                        break;
                    }
                    let item = &tasks2[idx];
                    let out = manager
                        .describe_single_image(&item.raw_url, &item.context_text, &signal2, Some(target_model), "bridge", false)
                        .await;
                    results2.lock().unwrap()[idx] = Some(out);
                }
            }));
        }
        for w in workers {
            let _ = w.await;
        }
        let results = results.lock().unwrap().clone();
        // Propaga o primeiro erro encontrado (ordem das tarefas), como o Promise.all do TS.
        let mut ok_results: Vec<Option<DescribeOutcome>> = Vec::with_capacity(results.len());
        for r in &results {
            match r {
                Some(Ok(o)) => ok_results.push(Some(o.clone())),
                Some(Err(e)) => return Err(e.clone()),
                None => ok_results.push(None),
            }
        }
        let results = ok_results;
        let mut hits = 0usize;
        let mut by_msg: std::collections::HashMap<usize, std::collections::HashMap<usize, DescribeOutcome>> =
            std::collections::HashMap::new();
        for (i, task) in tasks.iter().enumerate() {
            let Some(result) = &results[i] else { continue };
            if result.cache_hit {
                hits += 1;
            }
            by_msg
                .entry(task.msg_index)
                .or_default()
                .insert(task.part_index, result.clone());
        }
        let keep_original = self.inner.lock().unwrap().config.keep_original_image_with_description;
        let transformed: Vec<Value> = messages
            .iter()
            .enumerate()
            .map(|(msg_index, msg)| {
                let Some(replacements) = by_msg.get(&msg_index) else {
                    return msg.clone();
                };
                let Some(content) = msg.get("content").and_then(|c| c.as_array()) else {
                    return msg.clone();
                };
                let mut new_parts: Vec<Value> = Vec::new();
                for (part_index, original) in content.iter().enumerate() {
                    match replacements.get(&part_index) {
                        Some(desc) => {
                            let tag = if desc.cache_hit {
                                format!("[Descrição da imagem ({}, cache)]", desc.vision_model.as_str())
                            } else {
                                format!("[Descrição da imagem ({}, {}ms)]", desc.vision_model.as_str(), desc.duration_ms)
                            };
                            new_parts.push(json!({"type": "text", "text": format!("{tag}\n{}", desc.description)}));
                            if keep_original {
                                new_parts.push(original.clone());
                            }
                        }
                        None => new_parts.push(original.clone()),
                    }
                }
                let all_text = new_parts
                    .iter()
                    .all(|p| p.get("type").and_then(|t| t.as_str()) == Some("text") && p.get("text").and_then(|t| t.as_str()).is_some());
                let new_content = if all_text {
                    Value::String(
                        new_parts
                            .iter()
                            .map(|p| p.get("text").and_then(|t| t.as_str()).unwrap_or(""))
                            .collect::<Vec<_>>()
                            .join("\n\n"),
                    )
                } else {
                    Value::Array(new_parts)
                };
                let mut out = msg.as_object().cloned().unwrap_or_default();
                out.insert("content".to_string(), new_content);
                Value::Object(out)
            })
            .collect();
        Ok(BridgeResult {
            messages: transformed,
            described_images: tasks.len(),
            cache_hits: hits,
            total_vision_ms: self.now() - started,
        })
    }

    pub async fn benchmark(
        self: &Arc<Self>,
        requested_models: Vec<VisionModelId>,
        image_url: Option<&str>,
        prompt: Option<&str>,
        signal: &AbortSignal,
    ) -> Result<Vec<BenchmarkResult>, UpstreamError> {
        {
            let mut inner = self.inner.lock().unwrap();
            if inner.benchmark_running {
                return Err(UpstreamError::new(409, "Já existe um teste de latência de visão em andamento.".to_string()));
            }
        }
        let invoker = self.invoker.lock().unwrap().clone();
        let Some(invoker) = invoker else {
            return Err(UpstreamError::new(503, "Executor de visão não configurado.".to_string()));
        };
        let config = self.inner.lock().unwrap().config.clone();
        let mut candidates: Vec<VisionModelId> = if requested_models.is_empty() {
            config.models.iter().map(|m| m.id()).collect()
        } else {
            requested_models.clone()
        };
        candidates.retain(|m| (self.is_available)(*m));
        if candidates.is_empty() {
            return Err(UpstreamError::new(503, "Nenhum modelo de visão disponível para teste.".to_string()));
        }
        {
            let mut inner = self.inner.lock().unwrap();
            inner.benchmark_running = true;
        }
        self.notify();
        let test_url = image_url.unwrap_or(super::SAMPLE_BENCHMARK_IMAGE_DATA_URL).to_string();
        let bench_prompt = prompt.unwrap_or("Descreva brevemente esta imagem de teste.");
        let mut results: Vec<BenchmarkResult> = Vec::new();
        let finish = |manager: &VisionManager| {
            manager.inner.lock().unwrap().benchmark_running = false;
            manager.notify();
        };
        for model in &candidates {
            let resolved = self.resolve_url_for_model(*model, &test_url, signal).await;
            let Some(resolved_url) = resolved.url.clone() else {
                results.push(BenchmarkResult {
                    model: model.as_str().to_string(),
                    ok: false,
                    ttft_ms: None,
                    duration_ms: 0,
                    account: None,
                    transport: None,
                    preview: None,
                    error: Some(resolved.ineligible_reason.unwrap_or_else(|| "Imagem incompatível.".to_string())),
                });
                continue;
            };
            let payload = self.build_vision_payload(*model, &resolved_url, bench_prompt);
            let (attempt_signal, watcher, timer) = attempt_signals(signal, config.timeout_ms, *model);
            let started_at = self.now();
            {
                let mut inner = self.inner.lock().unwrap();
                inner.stats.entry(*model).or_default().in_flight += 1;
            }
            self.notify();
            let attempt_result = invoker.invoke(*model, payload, attempt_signal.clone()).await;
            watcher.abort();
            timer.abort();
            {
                let mut inner = self.inner.lock().unwrap();
                let st = inner.stats.entry(*model).or_default();
                st.in_flight = (st.in_flight - 1).max(0);
            }
            self.notify();
            match attempt_result {
                Ok(res) => {
                    let duration_ms = if res.duration_ms > 0 {
                        res.duration_ms.max(1)
                    } else {
                        (self.now() - started_at).max(1)
                    };
                    self.record_outcome(
                        &VisionOutcomeRecord {
                            at: None,
                            vision_model: model.as_str().to_string(),
                            target_model: None,
                            account: res.account.clone(),
                            transport: res.transport.clone(),
                            source: "benchmark".to_string(),
                            decision_reason: Some("benchmark".to_string()),
                            ok: true,
                            timed_out: Some(false),
                            cache_hit: Some(false),
                            failure_kind: None,
                            ttft_ms: res.ttft_ms.map(|v| v as f64),
                            duration_ms: duration_ms as f64,
                            image_bytes: resolved.approx_bytes.map(|v| v as f64),
                            output_chars: Some(res.text.encode_utf16().count() as f64),
                            failover_from: None,
                        },
                        None,
                    );
                    results.push(BenchmarkResult {
                        model: model.as_str().to_string(),
                        ok: true,
                        ttft_ms: res.ttft_ms,
                        duration_ms,
                        account: res.account.clone(),
                        transport: res.transport.clone(),
                        preview: Some(res.text.trim().chars().take(140).collect::<String>()),
                        error: None,
                    });
                }
                Err(error) => {
                    let actual = attempt_signal.reason().unwrap_or(error);
                    let duration_ms = (self.now() - started_at).max(1);
                    let failure = classify(&actual);
                    let message = actual.message().split('\n').next().unwrap_or("").to_string();
                    self.record_outcome(
                        &VisionOutcomeRecord {
                            at: None,
                            vision_model: model.as_str().to_string(),
                            target_model: None,
                            account: None,
                            transport: None,
                            source: "benchmark".to_string(),
                            decision_reason: Some("benchmark".to_string()),
                            ok: false,
                            timed_out: Some(actual.status() == 504 || failure == crate::proxy::errors::FailureKind::Stall),
                            cache_hit: Some(false),
                            failure_kind: Some(failure.as_str().to_string()),
                            ttft_ms: None,
                            duration_ms: duration_ms as f64,
                            image_bytes: resolved.approx_bytes.map(|v| v as f64),
                            output_chars: None,
                            failover_from: None,
                        },
                        Some(&message),
                    );
                    results.push(BenchmarkResult {
                        model: model.as_str().to_string(),
                        ok: false,
                        ttft_ms: None,
                        duration_ms,
                        account: None,
                        transport: None,
                        preview: None,
                        error: Some(message),
                    });
                    if signal.aborted() {
                        break;
                    }
                }
            }
        }
        finish(self);
        Ok(results)
    }

    #[allow(dead_code)]
    fn _policy_unused(&self, _p: VisionModelPolicy) {}
}
