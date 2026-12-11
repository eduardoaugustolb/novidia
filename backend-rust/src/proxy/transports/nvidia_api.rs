//! Transporte da API NVIDIA — port de `backend/proxy/transports/nvidia-api.ts`.

use crate::identity::{api_headers_env, api_proxy_env, process_env};
use crate::models::{ModelId, VisionModelId};
use crate::proxy::config::{integer, LiveSetting};
use crate::proxy::errors::{is_client_validation_message, UpstreamError};
use crate::proxy::generation::StepStream;
use crate::proxy::signal::{abort_error, AbortSignal};
use crate::proxy::sse::SseParser;
use crate::proxy::types::{Step, TimingBreakdown, TimingPageMode};
use futures::{Stream, StreamExt};
use serde_json::{json, Value};
use sha2::Digest;
use std::collections::{HashMap, HashSet, VecDeque};
use std::pin::Pin;
use std::sync::Mutex;

pub const NVIDIA_API: &str = "https://integrate.api.nvidia.com/v1";
const REQUESTS_PER_MINUTE: usize = 40;
const MINUTE_MS: i64 = 60_000;

static REQUESTS_BY_KEY: Mutex<Option<HashMap<u64, VecDeque<i64>>>> = Mutex::new(None);

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

pub fn key_fingerprint_u64(key: &str) -> u64 {
    let digest = sha2::Sha256::digest(key.as_bytes());
    u64::from_be_bytes(digest[..8].try_into().unwrap())
}

fn hash36(mut n: u64) -> String {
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

fn is_redirect_status(status: i64) -> bool {
    (300..400).contains(&status)
}

fn build_client(proxy: Option<&str>) -> reqwest::Client {
    let mut builder = reqwest::Client::builder().redirect(reqwest::redirect::Policy::none());
    if let Some(p) = proxy {
        if let Ok(proxy) = reqwest::Proxy::all(p) {
            builder = builder.proxy(proxy);
        }
    }
    builder.build().unwrap_or_else(|_| reqwest::Client::new())
}

pub fn is_key_name(name: &str) -> bool {
    // /^NVIDIA_API_KEY(?:_[1-9]\d*)?$/
    crate::proxy::keys::is_nvidia_key_name(name)
}

#[derive(Debug, Clone)]
pub struct NvidiaApiSource {
    pub account: String,
    pub models: Vec<ModelId>,
    pub fingerprint: String,
    fingerprint_u64: u64,
    key: String,
    pub base_url: String,
}

impl NvidiaApiSource {
    pub fn new(account: String, key: String, models: Vec<ModelId>) -> Self {
        Self::with_base(account, key, models, NVIDIA_API.to_string())
    }

    pub fn with_base(account: String, key: String, models: Vec<ModelId>, base_url: String) -> Self {
        let fingerprint_u64 = key_fingerprint_u64(&key);
        NvidiaApiSource {
            fingerprint: hash36(fingerprint_u64),
            account,
            models,
            fingerprint_u64,
            key,
            base_url,
        }
    }

    pub fn fingerprint(&self) -> &str {
        &self.fingerprint
    }

    pub async fn predict(
        &self,
        payload: Value,
        signal: AbortSignal,
        settings: &(dyn Fn(LiveSetting) -> Option<String> + Send + Sync),
        env: &HashMap<String, String>,
    ) -> StepStream {
        invoke_endpoint(
            &format!("{}/chat/completions", self.base_url.trim_end_matches('/')),
            true,
            &self.account,
            &self.key,
            self.fingerprint_u64,
            payload,
            signal,
            settings,
            env,
        )
        .await
    }

    pub async fn predict_vision(
        &self,
        model: VisionModelId,
        payload: Value,
        signal: AbortSignal,
        settings: &(dyn Fn(LiveSetting) -> Option<String> + Send + Sync),
        env: &HashMap<String, String>,
    ) -> StepStream {
        let spec = model.adapter();
        let endpoint = spec.endpoint.to_string();
        let is_chat = endpoint == format!("{NVIDIA_API}/chat/completions");
        invoke_endpoint(&endpoint, is_chat, &self.account, &self.key, self.fingerprint_u64, payload, signal, settings, env)
            .await
    }
}

struct StreamState {
    parser: SseParser,
    decoder: IncrementalDecoder,
    events: VecDeque<Result<Step, UpstreamError>>,
    body: Option<Pin<Box<dyn Stream<Item = Result<Vec<u8>, reqwest::Error>> + Send>>>,
    stall_ms: i64,
    signal: AbortSignal,
    finished: bool,
}

/// Decodificador UTF-8 incremental (equivalente a TextDecoder com stream:true).
#[derive(Default)]
struct IncrementalDecoder {
    pending: Vec<u8>,
}

impl IncrementalDecoder {
    fn push(&mut self, bytes: &[u8]) -> String {
        self.pending.extend_from_slice(bytes);
        match std::str::from_utf8(&self.pending) {
            Ok(valid) => {
                let text = valid.to_string();
                self.pending.clear();
                text
            }
            Err(e) => {
                let valid_up_to = e.valid_up_to();
                let text = String::from_utf8_lossy(&self.pending[..valid_up_to]).into_owned();
                self.pending.drain(..valid_up_to);
                text
            }
        }
    }
    fn finish(&mut self) -> String {
        let text = String::from_utf8_lossy(&self.pending).into_owned();
        self.pending.clear();
        text
    }
}

enum SetupOut {
    Done(Vec<Step>),
    Stream {
        body: Pin<Box<dyn Stream<Item = Result<Vec<u8>, reqwest::Error>> + Send>>,
        initial: VecDeque<Result<Step, UpstreamError>>,
        stall_ms: i64,
        signal: AbortSignal,
    },
}

async fn invoke_setup(
    endpoint: &str,
    include_usage: bool,
    name: &str,
    key: &str,
    fingerprint: u64,
    payload: Value,
    signal: AbortSignal,
    settings: &(dyn Fn(LiveSetting) -> Option<String> + Send + Sync),
    env: &HashMap<String, String>,
) -> Result<SetupOut, UpstreamError> {
    let t_start = now_ms();
    if signal.aborted() {
        return Err(abort_error(&signal));
    }
    // Limpa chaves ociosas e aplica o limite local por chave.
    {
        let mut guard = REQUESTS_BY_KEY.lock().unwrap();
        let map = guard.get_or_insert_with(HashMap::new);
        map.retain(|_, requests| requests.back().map(|last| *last > t_start - MINUTE_MS).unwrap_or(false));
        let requests = map.entry(fingerprint).or_default();
        while requests.front().map(|f| *f <= t_start - MINUTE_MS).unwrap_or(false) {
            requests.pop_front();
        }
        if requests.len() >= REQUESTS_PER_MINUTE {
            let retry_after = (((requests[0] + MINUTE_MS - t_start) as f64) / 1000.0).ceil() as i64;
            return Err(UpstreamError::new(
                429,
                "A chave da API NVIDIA atingiu o limite local de 40 gerações por minuto.".to_string(),
            )
            .with_header("retry-after", retry_after.to_string()));
        }
        requests.push_back(now_ms());
    }

    let identity_headers = api_headers_env(name, env);
    let proxy = api_proxy_env(name, env);
    let client = build_client(proxy.as_deref());
    let streaming = payload.get("stream").map(|s| s != &Value::Bool(false)).unwrap_or(true);
    let mut body_payload = payload.clone();
    if include_usage && payload.get("stream_options").is_none() {
        if let Some(obj) = body_payload.as_object_mut() {
            obj.insert("stream_options".to_string(), json!({"include_usage": true}));
        }
    }
    let mut req = client
        .post(endpoint)
        .header("authorization", format!("Bearer {key}"))
        .header("content-type", "application/json")
        .header("accept", if streaming { "text/event-stream" } else { "application/json" })
        .body(serde_json::to_string(&body_payload).unwrap_or_default());
    for (k, v) in &identity_headers {
        req = req.header(k.as_str(), v.as_str());
    }
    let first_byte_ms = integer(settings(LiveSetting::FirstByteTimeout).as_deref(), 300_000);
    let send_fut = req.send();
    tokio::pin!(send_fut);
    let response = tokio::select! {
        biased;
        () = signal.wait_aborted() => return Err(abort_error(&signal)),
        _ = tokio::time::sleep(std::time::Duration::from_millis(first_byte_ms.max(0) as u64)) => {
            return Err(UpstreamError::new(504, "A API da NVIDIA parou de enviar dados.".to_string()));
        }
        res = &mut send_fut => {
            match res {
                Ok(r) => r,
                Err(_) => {
                    if signal.aborted() {
                        return Err(abort_error(&signal));
                    }
                    return Err(UpstreamError::new(502, "Não foi possível conectar à API da NVIDIA.".to_string()));
                }
            }
        }
    };
    if is_redirect_status(response.status().as_u16() as i64) {
        return Err(UpstreamError::new(502, "Não foi possível conectar à API da NVIDIA.".to_string()));
    }
    let upstream_wait_ms = now_ms() - t_start;
    let status = response.status().as_u16() as i64;
    let retry_after_header = response
        .headers()
        .get("retry-after")
        .and_then(|v| v.to_str().ok())
        .map(|s| s.to_string());
    let mut timing_headers: Vec<(String, String)> = Vec::new();
    if let Some(ra) = &retry_after_header {
        timing_headers.push(("retry-after".to_string(), ra.clone()));
    }
    let mut steps: Vec<Step> = vec![Step::Timing {
        timing: TimingBreakdown {
            page_mode: Some(TimingPageMode::Api),
            upstream_wait_ms: Some(upstream_wait_ms),
            http_status: Some(status),
            ..Default::default()
        },
    }];
    if !response.status().is_success() {
        let mut err = UpstreamError::new(status, format!("A API da NVIDIA recusou a requisição (HTTP {status})."));
        if let Some(ra) = &retry_after_header {
            err = err.with_header("retry-after", ra.clone());
        }
        return Err(err);
    }
    let content_type = response
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();
    if content_type.contains("application/json") {
        let data: Value = match response.json().await {
            Ok(v) => v,
            Err(_) => return Err(UpstreamError::new(502, "Não foi possível conectar à API da NVIDIA.".to_string())),
        };
        if let Some(error) = data.get("error").filter(|e| !e.is_null()) {
            let msg = error
                .get("message")
                .map(|m| match m {
                    Value::String(s) => s.clone(),
                    other => other.to_string(),
                })
                .unwrap_or_else(|| "A API da NVIDIA retornou erro.".to_string());
            return Err(UpstreamError::new(if is_client_validation_message(&msg) { 400 } else { 502 }, msg));
        }
        steps.push(Step::Meta { status, headers: timing_headers });
        let choice = data.get("choices").and_then(|c| c.as_array()).and_then(|a| a.first());
        let text = choice
            .and_then(|c| c.get("message").and_then(|m| m.get("content")).or_else(|| c.get("text")))
            .and_then(|t| t.as_str())
            .unwrap_or("")
            .to_string();
        let finish_reason = choice
            .and_then(|c| c.get("finish_reason"))
            .and_then(|f| f.as_str())
            .unwrap_or("stop")
            .to_string();
        let mut event = serde_json::Map::new();
        if let Some(id) = data.get("id") {
            event.insert("id".into(), id.clone());
        }
        if let Some(created) = data.get("created") {
            event.insert("created".into(), created.clone());
        }
        if let Some(m) = data.get("model") {
            event.insert("model".into(), m.clone());
        }
        event.insert(
            "choices".into(),
            json!([{"index": 0, "delta": {"content": text}, "finish_reason": finish_reason}]),
        );
        if let Some(usage) = data.get("usage") {
            event.insert("usage".into(), usage.clone());
        }
        steps.push(Step::Event { event: Value::Object(event) });
        return Ok(SetupOut::Done(steps));
    }
    if !content_type.contains("text/event-stream") {
        return Err(UpstreamError::new(502, "A API da NVIDIA retornou uma resposta fora do formato SSE.".to_string()));
    }
    let stall_ms = integer(settings(LiveSetting::StallTimeout).as_deref(), 300_000);
    let mut initial: VecDeque<Result<Step, UpstreamError>> = VecDeque::new();
    for s in steps.drain(..) {
        initial.push_back(Ok(s));
    }
    initial.push_back(Ok(Step::Meta { status, headers: timing_headers }));
    Ok(SetupOut::Stream {
        body: Box::pin(response.bytes_stream().map(|r| r.map(|b| b.to_vec()))),
        initial,
        stall_ms,
        signal: signal.clone(),
    })
}

async fn invoke_endpoint(
    endpoint: &str,
    include_usage: bool,
    name: &str,
    key: &str,
    fingerprint: u64,
    payload: Value,
    signal: AbortSignal,
    settings: &(dyn Fn(LiveSetting) -> Option<String> + Send + Sync),
    env: &HashMap<String, String>,
) -> StepStream {
    match invoke_setup(endpoint, include_usage, name, key, fingerprint, payload, signal, settings, env).await {
        Err(e) => Box::pin(futures::stream::iter(vec![Err::<Step, UpstreamError>(e)])),
        Ok(SetupOut::Done(steps)) => Box::pin(futures::stream::iter(steps.into_iter().map(Ok))),
        Ok(SetupOut::Stream { body, initial, stall_ms, signal }) => {
            let state = StreamState {
                parser: SseParser::default(),
                decoder: IncrementalDecoder::default(),
                events: initial,
                body: Some(body),
                stall_ms,
                signal,
                finished: false,
            };
            Box::pin(futures::stream::unfold(state, |mut st| async move {
                loop {
                    if let Some(item) = st.events.pop_front() {
                        return Some((item, st));
                    }
                    if st.finished || st.parser.done() {
                        return None;
                    }
                    if st.signal.aborted() {
                        return Some((Err(abort_error(&st.signal)), st));
                    }
                    let next_chunk = {
                        let body_fut = async {
                            match st.body.as_mut() {
                                Some(b) => b.next().await,
                                None => None,
                            }
                        };
                        tokio::pin!(body_fut);
                        tokio::select! {
                            biased;
                            () = st.signal.wait_aborted() => {
                                return Some((Err(abort_error(&st.signal)), st));
                            }
                            _ = tokio::time::sleep(std::time::Duration::from_millis(st.stall_ms.max(0) as u64)) => {
                                return Some((Err(UpstreamError::new(504, "A API da NVIDIA parou de enviar dados.".to_string())), st));
                            }
                            chunk = &mut body_fut => chunk,
                        }
                    };
                    match next_chunk {
                        None => {
                            st.finished = true;
                            let tail = st.decoder.finish();
                            if !tail.is_empty() {
                                for event in st.parser.push(&tail) {
                                    st.events.push_back(event_to_step(event));
                                }
                            }
                            if let Some(item) = st.events.pop_front() {
                                return Some((item, st));
                            }
                            return None;
                        }
                        Some(Err(_)) => {
                            if st.signal.aborted() {
                                return Some((Err(abort_error(&st.signal)), st));
                            }
                            return Some((Err(UpstreamError::new(502, "Não foi possível conectar à API da NVIDIA.".to_string())), st));
                        }
                        Some(Ok(bytes)) => {
                            let text = st.decoder.push(&bytes);
                            for event in st.parser.push(&text) {
                                match event_to_step(event) {
                                    Ok(step) => st.events.push_back(Ok(step)),
                                    Err(e) => {
                                        st.finished = true;
                                        return Some((Err(e), st));
                                    }
                                }
                            }
                            if st.parser.done() {
                                st.finished = true;
                            }
                        }
                    }
                }
            }))
        }
    }
}

fn event_to_step(event: Value) -> Result<Step, UpstreamError> {
    if let Some(error) = event.get("error").filter(|e| !e.is_null()) {
        let msg = error
            .get("message")
            .and_then(|m| m.as_str())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "A API da NVIDIA interrompeu o stream com erro.".to_string());
        return Err(UpstreamError::new(
            if is_client_validation_message(&msg) { 400 } else { 502 },
            msg,
        ));
    }
    Ok(Step::Event { event })
}

pub async fn load_nvidia_api_sources(env: &HashMap<String, String>) -> Vec<NvidiaApiSource> {
    load_nvidia_api_sources_with_base(env, NVIDIA_API).await
}

pub async fn load_nvidia_api_sources_with_base(
    env: &HashMap<String, String>,
    base_url: &str,
) -> Vec<NvidiaApiSource> {
    let mut candidates: Vec<String> = env.keys().filter(|n| is_key_name(n)).cloned().collect();
    candidates.sort();
    let mut seen_keys: HashSet<String> = HashSet::new();
    let mut sources: Vec<NvidiaApiSource> = Vec::new();
    for name in candidates {
        let Some(key) = env.get(&name).map(|v| v.trim().to_string()).filter(|v| !v.is_empty()) else {
            continue;
        };
        if !seen_keys.insert(key.clone()) {
            continue;
        }
        let headers = api_headers_env(&name, env);
        let proxy = api_proxy_env(&name, env);
        let client = build_client(proxy.as_deref());
        let mut req = client
            .get(format!("{}/models", base_url.trim_end_matches('/')))
            .timeout(std::time::Duration::from_secs(12))
            .header("authorization", format!("Bearer {key}"));
        for (k, v) in &headers {
            req = req.header(k.as_str(), v.as_str());
        }
        let result = req.send().await;
        let response = match result {
            Ok(r) => r,
            Err(_) => {
                eprintln!("API NVIDIA: falha ao consultar catálogo para {name}.");
                continue;
            }
        };
        let status = response.status().as_u16() as i64;
        if is_redirect_status(status) {
            eprintln!("API NVIDIA: falha ao consultar catálogo para {name}.");
            continue;
        }
        if !response.status().is_success() {
            eprintln!("API NVIDIA: {name} não carregada (HTTP {status}).");
            continue;
        }
        let catalog: Value = match response.json().await {
            Ok(v) => v,
            Err(_) => {
                eprintln!("API NVIDIA: falha ao consultar catálogo para {name}.");
                continue;
            }
        };
        let catalog_ids: Vec<String> = catalog
            .get("data")
            .and_then(|d| d.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|m| m.get("id").and_then(|i| i.as_str()).map(|s| s.to_string()))
                    .collect()
            })
            .unwrap_or_default();
        let models: Vec<ModelId> = ModelId::all()
            .into_iter()
            .filter(|m| catalog_ids.iter().any(|id| id == m.as_str()))
            .collect();
        if models.is_empty() {
            eprintln!("API NVIDIA: {name} não oferece modelos do proxy no catálogo.");
            continue;
        }
        sources.push(NvidiaApiSource::with_base(name, key, models, base_url.to_string()));
    }
    sources
}

pub async fn load_nvidia_api_sources_default() -> Vec<NvidiaApiSource> {
    load_nvidia_api_sources(&process_env()).await
}
