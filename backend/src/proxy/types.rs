//! Tipos compartilhados do proxy — port de `backend/proxy/types.ts`.

use crate::models::{AnyModel, ModelId, VisionModelId};
use serde_json::{Map, Value};

/// Objeto JSON (`Record<string, any>` no TS), com ordem de chaves preservada.
pub type Json = Map<String, Value>;

pub fn json_object(pairs: Vec<(&str, Value)>) -> Value {
    let mut map = Json::new();
    for (k, v) in pairs {
        map.insert(k.to_string(), v);
    }
    Value::Object(map)
}

pub fn get_str<'a>(obj: &'a Value, key: &str) -> Option<&'a str> {
    obj.get(key).and_then(|v| v.as_str())
}

pub fn is_truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().map_or(false, |x| x != 0.0 && !x.is_nan()),
        Value::String(s) => !s.is_empty(),
        _ => true,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SkipReason {
    Todo,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TimingPageMode {
    Warm,
    Recycled,
    Cold,
    Api,
}

impl serde::Serialize for TimingPageMode {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl TimingPageMode {
    pub fn as_str(&self) -> &'static str {
        match self {
            TimingPageMode::Warm => "warm",
            TimingPageMode::Recycled => "recycled",
            TimingPageMode::Cold => "cold",
            TimingPageMode::Api => "api",
        }
    }
    pub fn from_str(s: &str) -> Option<TimingPageMode> {
        match s {
            "warm" => Some(TimingPageMode::Warm),
            "recycled" => Some(TimingPageMode::Recycled),
            "cold" => Some(TimingPageMode::Cold),
            "api" => Some(TimingPageMode::Api),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, serde::Serialize)]
pub struct TimingBreakdown {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub page_mode: Option<TimingPageMode>,
    pub queue_ms: Option<i64>,
    pub page_prep_ms: Option<i64>,
    pub submit_ms: Option<i64>,
    pub dispatch_ms: Option<i64>,
    pub upstream_wait_ms: Option<i64>,
    pub stream_ms: Option<i64>,
    pub first_byte_ms: Option<i64>,
    pub total_ms: Option<i64>,
    pub http_status: Option<i64>,
}

impl TimingBreakdown {
    pub fn merge(&mut self, other: &TimingBreakdown) {
        if other.page_mode.is_some() { self.page_mode = other.page_mode; }
        if other.queue_ms.is_some() { self.queue_ms = other.queue_ms; }
        if other.page_prep_ms.is_some() { self.page_prep_ms = other.page_prep_ms; }
        if other.submit_ms.is_some() { self.submit_ms = other.submit_ms; }
        if other.dispatch_ms.is_some() { self.dispatch_ms = other.dispatch_ms; }
        if other.upstream_wait_ms.is_some() { self.upstream_wait_ms = other.upstream_wait_ms; }
        if other.stream_ms.is_some() { self.stream_ms = other.stream_ms; }
        if other.first_byte_ms.is_some() { self.first_byte_ms = other.first_byte_ms; }
        if other.total_ms.is_some() { self.total_ms = other.total_ms; }
        if other.http_status.is_some() { self.http_status = other.http_status; }
    }
}

/// Um passo da geração em streaming (`Step` no TS).
#[derive(Debug, Clone, PartialEq)]
pub enum Step {
    Meta { status: i64, headers: Vec<(String, String)> },
    Event { event: Value },
    Timing { timing: TimingBreakdown },
}

/// Fonte de API NVIDIA (adapter de transporte). Os campos de geração são
/// preenchidos pelo módulo de transportes; aqui ficam só os dados.
#[derive(Debug, Clone, PartialEq)]
pub struct NvidiaApiSourceInfo {
    pub account: String,
    pub models: Vec<ModelId>,
    /// Impressão da chave, para detectar rotação sem expor o segredo.
    pub fingerprint: Option<String>,
}

impl NvidiaApiSourceInfo {
    pub fn supports(&self, model: AnyModel) -> bool {
        match model {
            AnyModel::Playground(m) => self.models.contains(&m),
            AnyModel::Vision(_) => true,
        }
    }
    pub fn vision_model_ids(&self) -> Vec<VisionModelId> {
        vec![VisionModelId::PaliGemma, VisionModelId::NemotronOmni]
    }
}

/// Origem de contexto no rodízio do proxy.
#[derive(Debug, Clone, PartialEq)]
pub enum ContextSource {
    /// Perfil Chromium local (account = nome do perfil).
    Browser { account: Option<String> },
    NvidiaApi(NvidiaApiSourceInfo),
}

impl ContextSource {
    pub fn is_nvidia_api(&self) -> bool {
        matches!(self, ContextSource::NvidiaApi(_))
    }
    pub fn nvidia_api(&self) -> Option<&NvidiaApiSourceInfo> {
        match self {
            ContextSource::NvidiaApi(s) => Some(s),
            _ => None,
        }
    }
    pub fn account_name(&self) -> Option<&str> {
        match self {
            ContextSource::Browser { account } => account.as_deref(),
            ContextSource::NvidiaApi(s) => Some(&s.account),
        }
    }
}

pub fn is_nvidia_api(source: &ContextSource) -> bool {
    source.is_nvidia_api()
}
