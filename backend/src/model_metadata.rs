//! Metadados de modelo lidos da página da NVIDIA — port de
//! `backend/model-metadata.ts`.

use serde_json::Value;
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ModelMetadata {
    pub context_length: Option<i64>,
    pub parameters: Option<String>,
    pub input_modalities: Option<Vec<String>>,
    pub output_modalities: Option<Vec<String>>,
    pub supports_vision: Option<bool>,
}

impl ModelMetadata {
    pub fn to_json(&self) -> Value {
        let mut map = serde_json::Map::new();
        if let Some(v) = self.context_length {
            map.insert("contextLength".into(), Value::from(v));
        }
        if let Some(v) = &self.parameters {
            map.insert("parameters".into(), Value::String(v.clone()));
        }
        if let Some(v) = &self.input_modalities {
            map.insert("inputModalities".into(), Value::Array(v.iter().map(|s| Value::String(s.clone())).collect()));
        }
        if let Some(v) = &self.output_modalities {
            map.insert("outputModalities".into(), Value::Array(v.iter().map(|s| Value::String(s.clone())).collect()));
        }
        if let Some(v) = self.supports_vision {
            map.insert("supportsVision".into(), Value::Bool(v));
        }
        Value::Object(map)
    }
}

fn extract_specifications_object(html: &str) -> Option<Value> {
    // /\?"specifications\?"\s*:\s*\{/
    let mut search_from = 0usize;
    let start_brace;
    let rsc_escaped;
    loop {
        let idx = html[search_from..].find("specifications")? + search_from;
        let before_ok = idx == 0 || html.as_bytes()[idx - 1] == b'"' || html[idx - 1..].starts_with("\\\"");
        let quote_len = if html[..idx].ends_with("\\\"") {
            2
        } else if idx > 0 && html.as_bytes()[idx - 1] == b'"' {
            1
        } else {
            0
        };
        if quote_len == 0 {
            search_from = idx + 1;
            continue;
        }
        let _ = before_ok;
        let mut pos = idx + "specifications".len();
        // fecha aspas (mesmo estilo)
        if quote_len == 2 {
            if !html[pos..].starts_with("\\\"") {
                search_from = idx + 1;
                continue;
            }
            pos += 2;
        } else {
            if !html[pos..].starts_with('"') {
                search_from = idx + 1;
                continue;
            }
            pos += 1;
        }
        // \s*:\s*\{
        let bytes = html.as_bytes();
        let mut p = pos;
        while p < bytes.len() && (bytes[p] as char).is_whitespace() {
            p += 1;
        }
        if p >= bytes.len() || bytes[p] != b':' {
            search_from = idx + 1;
            continue;
        }
        p += 1;
        while p < bytes.len() && (bytes[p] as char).is_whitespace() {
            p += 1;
        }
        if p >= bytes.len() || bytes[p] != b'{' {
            search_from = idx + 1;
            continue;
        }
        start_brace = p;
        rsc_escaped = quote_len == 2;
        break;
    }

    // Varredura com profundidade, espelhando o loop do TS.
    let chars: Vec<char> = html.chars().collect();
    // Converte posição de byte para índice de char.
    let byte_to_char = |byte_idx: usize| html[..byte_idx].chars().count();
    let start = byte_to_char(start_brace);
    let mut depth = 0i64;
    let mut in_string = false;
    let mut escaped = false;
    let mut end: Option<usize> = None;
    let mut i = start;
    while i < chars.len() {
        let ch = chars[i];
        if escaped {
            escaped = false;
            i += 1;
            continue;
        }
        if rsc_escaped {
            if ch == '\\' && i + 1 < chars.len() && chars[i + 1] == '"' {
                in_string = !in_string;
                i += 2;
                continue;
            }
            if ch == '\\' && i + 1 < chars.len() && chars[i + 1] == '\\' {
                if i + 2 < chars.len() && (chars[i + 2] == '"' || chars[i + 2] == '\\') {
                    i += 3;
                    continue;
                }
                escaped = true;
                i += 1;
                continue;
            }
        } else {
            if ch == '\\' {
                escaped = true;
                i += 1;
                continue;
            }
            if ch == '"' {
                in_string = !in_string;
                i += 1;
                continue;
            }
        }
        if !in_string {
            if ch == '{' {
                depth += 1;
            } else if ch == '}' {
                depth -= 1;
                if depth == 0 {
                    end = Some(i + 1);
                    break;
                }
            }
        }
        i += 1;
    }
    let end = end?;
    let mut slice: String = chars[start..end].iter().collect();
    if rsc_escaped {
        slice = slice.replace("\\\"", "\"").replace("\\\\", "\\");
    }
    let parsed: Value = serde_json::from_str(&slice).ok()?;
    if parsed.is_object() {
        Some(parsed)
    } else {
        None
    }
}

fn normalize_modalities(value: Option<&Value>) -> Option<Vec<String>> {
    let arr = value?.as_array()?;
    let list: Vec<String> = arr
        .iter()
        .filter_map(|v| v.as_str())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    if list.is_empty() {
        None
    } else {
        Some(list)
    }
}

fn fallback_context_length(html: &str) -> Option<i64> {
    // /\\?"specifications\\?"\s*:\s*\{[^{}]*?\\?"contextLength\\?"\s*:\s*(\d+)(?=\s*[,}])/
    let spec_idx = html.find("specifications")?;
    let brace = html[spec_idx..].find('{')? + spec_idx;
    let mut i = brace + 1;
    let bytes = html.as_bytes();
    // [^{}]*? até "contextLength" (com aspas opcionais escapadas)
    while i < bytes.len() {
        if bytes[i] == b'{' || bytes[i] == b'}' {
            return None;
        }
        let window = &html[i..];
        let key_at = if window.starts_with("\\\"contextLength\\\"") {
            Some(i + "\\\"contextLength\\\"".len())
        } else if window.starts_with("\"contextLength\"") {
            Some(i + "\"contextLength\"".len())
        } else {
            None
        };
        if let Some(mut p) = key_at {
            while p < bytes.len() && (bytes[p] as char).is_whitespace() {
                p += 1;
            }
            if p < bytes.len() && bytes[p] == b':' {
                p += 1;
                while p < bytes.len() && (bytes[p] as char).is_whitespace() {
                    p += 1;
                }
                let digit_start = p;
                while p < bytes.len() && bytes[p].is_ascii_digit() {
                    p += 1;
                }
                if p > digit_start {
                    let mut q = p;
                    while q < bytes.len() && (bytes[q] as char).is_whitespace() {
                        q += 1;
                    }
                    if q < bytes.len() && (bytes[q] == b',' || bytes[q] == b'}') {
                        return html[digit_start..p].parse::<i64>().ok();
                    }
                }
            }
            return None;
        }
        i += 1;
    }
    None
}

pub fn parse_model_metadata(html: &str) -> ModelMetadata {
    // shortcut: lê as especificações serializadas no HTML da NVIDIA,
    // revise se a página mudar o formato.
    let spec = extract_specifications_object(html);
    let mut context_length: Option<i64> = None;
    if let Some(s) = &spec {
        if let Some(v) = s.get("contextLength") {
            let n = value_to_number(v);
            if let Some(n) = n {
                if n.fract() == 0.0 && n > 0.0 && n <= 9_007_199_254_740_991.0 {
                    context_length = Some(n as i64);
                }
            }
        }
    }
    if context_length.is_none() {
        if let Some(n) = fallback_context_length(html) {
            context_length = Some(n);
        }
    }

    let input_modalities = spec.as_ref().and_then(|s| normalize_modalities(s.get("inputModalities")));
    let output_modalities = spec.as_ref().and_then(|s| normalize_modalities(s.get("outputModalities")));
    let parameters = spec.as_ref().and_then(|s| s.get("parameters")).and_then(|v| match v {
        Value::String(s) if !s.trim().is_empty() => Some(s.trim().to_string()),
        Value::Number(n) => n.as_f64().filter(|f| f.is_finite()).map(|f| js_number_string(f)),
        _ => None,
    });
    let supports_vision = input_modalities.as_ref().map(|mods| {
        mods.iter().any(|m| m.eq_ignore_ascii_case("image"))
    });

    ModelMetadata { context_length, parameters, input_modalities, output_modalities, supports_vision }
}

fn value_to_number(v: &Value) -> Option<f64> {
    match v {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => {
            let t = s.trim();
            if t.is_empty() {
                Some(0.0)
            } else {
                t.parse::<f64>().ok()
            }
        }
        Value::Bool(b) => Some(if *b { 1.0 } else { 0.0 }),
        _ => None,
    }
}

fn js_number_string(f: f64) -> String {
    if f == f.trunc() && f.abs() < 1e21 {
        format!("{}", f as i64)
    } else {
        format!("{f}")
    }
}

/// Fonte de HTML da página do modelo (porta de saída; reqwest em produção).
#[async_trait::async_trait]
pub trait MetadataFetcher: Send + Sync {
    async fn fetch_text(&self, url: &str) -> Result<(bool, String), String>;
}

pub struct ReqwestMetadataFetcher {
    pub client: reqwest::Client,
}

#[async_trait::async_trait]
impl MetadataFetcher for ReqwestMetadataFetcher {
    async fn fetch_text(&self, url: &str) -> Result<(bool, String), String> {
        let resp = self
            .client
            .get(url)
            .timeout(Duration::from_secs(15))
            .send()
            .await
            .map_err(|e| e.to_string())?;
        let ok = resp.status().is_success();
        let status = resp.status().as_u16();
        let text = resp.text().await.unwrap_or_default();
        if !ok {
            return Err(format!("HTTP {status}"));
        }
        Ok((ok, text))
    }
}

struct CacheEntry {
    value: Option<ModelMetadata>,
    until: Instant,
}

/// Lookup com cache (1h sucesso / 60s falha) — port de
/// `createModelMetadataLookup`.
pub struct ModelMetadataLookup<F: MetadataFetcher> {
    fetcher: F,
    cache: Mutex<HashMap<String, CacheEntry>>,
    now: Box<dyn Fn() -> Instant + Send + Sync>,
}

impl<F: MetadataFetcher> ModelMetadataLookup<F> {
    pub fn new(fetcher: F) -> Self {
        ModelMetadataLookup { fetcher, cache: Mutex::new(HashMap::new()), now: Box::new(Instant::now) }
    }

    pub fn with_clock(fetcher: F, now: Box<dyn Fn() -> Instant + Send + Sync>) -> Self {
        ModelMetadataLookup { fetcher, cache: Mutex::new(HashMap::new()), now }
    }

    pub fn cached(&self, playground: &str) -> Option<ModelMetadata> {
        let url = playground.strip_suffix("/playground").unwrap_or(playground);
        self.cache.lock().unwrap().get(url).and_then(|e| e.value.clone())
    }

    pub async fn metadata(&self, playground: &str, force: bool) -> ModelMetadata {
        let url = playground.strip_suffix("/playground").unwrap_or(playground).to_string();
        let now = (self.now)();
        let previous = {
            let cache = self.cache.lock().unwrap();
            cache.get(&url).map(|e| (e.value.clone(), e.until))
        };
        if !force {
            if let Some((value, until)) = &previous {
                if now < *until {
                    if let Some(v) = value {
                        return v.clone();
                    }
                }
            }
        }
        let previous_value = previous.as_ref().and_then(|(v, _)| v.clone());
        match self.fetcher.fetch_text(&url).await {
            Ok((_, text)) => {
                let parsed = parse_model_metadata(&text);
                if parsed.context_length.is_none() {
                    eprintln!(
                        "Playground: não foi possível atualizar os detalhes em {url} (Error: Campo specifications.contextLength ausente ou inválido)."
                    );
                    self.store(url.clone(), previous_value.clone(), now + Duration::from_secs(60));
                    return previous_value.unwrap_or_default();
                }
                self.store(url.clone(), Some(parsed.clone()), now + Duration::from_millis(3_600_000));
                parsed
            }
            Err(e) => {
                eprintln!("Playground: não foi possível atualizar os detalhes em {url} (Error: {e}).");
                self.store(url, previous_value.clone(), now + Duration::from_secs(60));
                previous_value.unwrap_or_default()
            }
        }
    }

    fn store(&self, url: String, value: Option<ModelMetadata>, until: Instant) {
        self.cache.lock().unwrap().insert(url, CacheEntry { value, until });
    }
}
