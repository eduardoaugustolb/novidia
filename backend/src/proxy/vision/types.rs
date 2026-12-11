//! Tipos de visão — port dos tipos de `backend/proxy/vision.ts`.

use crate::models::{ModelId, VisionModelId};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum VisionModelPolicy {
    Auto,
    Bridge,
    Native,
}

impl VisionModelPolicy {
    pub fn as_str(&self) -> &'static str {
        match self {
            VisionModelPolicy::Auto => "auto",
            VisionModelPolicy::Bridge => "bridge",
            VisionModelPolicy::Native => "native",
        }
    }
    pub fn from_str(s: &str) -> Option<VisionModelPolicy> {
        match s {
            "auto" => Some(VisionModelPolicy::Auto),
            "bridge" => Some(VisionModelPolicy::Bridge),
            "native" => Some(VisionModelPolicy::Native),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VisionRoutingStrategy {
    Fastest,
    Balanced,
    RoundRobin,
}

impl VisionRoutingStrategy {
    pub fn as_str(&self) -> &'static str {
        match self {
            VisionRoutingStrategy::Fastest => "fastest",
            VisionRoutingStrategy::Balanced => "balanced",
            VisionRoutingStrategy::RoundRobin => "round_robin",
        }
    }
    pub fn from_str(s: &str) -> Option<VisionRoutingStrategy> {
        match s {
            "fastest" => Some(VisionRoutingStrategy::Fastest),
            "balanced" => Some(VisionRoutingStrategy::Balanced),
            "round_robin" => Some(VisionRoutingStrategy::RoundRobin),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VisionDecisionReason {
    Strategy(VisionRoutingStrategy),
    ColdProbe,
    LatencyProbe,
    Failover,
    FallbackOpen,
    Cache,
    Benchmark,
    OversizeFallback,
}

impl VisionDecisionReason {
    pub fn as_str(&self) -> &'static str {
        match self {
            VisionDecisionReason::Strategy(s) => s.as_str(),
            VisionDecisionReason::ColdProbe => "cold_probe",
            VisionDecisionReason::LatencyProbe => "latency_probe",
            VisionDecisionReason::Failover => "failover",
            VisionDecisionReason::FallbackOpen => "fallback_open",
            VisionDecisionReason::Cache => "cache",
            VisionDecisionReason::Benchmark => "benchmark",
            VisionDecisionReason::OversizeFallback => "oversize_fallback",
        }
    }
}

/// Overrides por modelo de destino, preservando a ordem de inserção.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ModelOverrides(pub Vec<(String, VisionModelPolicy)>);

impl ModelOverrides {
    pub fn get(&self, model: &str) -> Option<VisionModelPolicy> {
        self.0.iter().find(|(k, _)| k == model).map(|(_, v)| *v)
    }
    pub fn insert(&mut self, model: &str, policy: VisionModelPolicy) {
        if let Some(slot) = self.0.iter_mut().find(|(k, _)| k == model) {
            slot.1 = policy;
        } else {
            self.0.push((model.to_string(), policy));
        }
    }
    pub fn remove(&mut self, model: &str) {
        self.0.retain(|(k, _)| k != model);
    }
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl Serialize for ModelOverrides {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serde_json::Map::new();
        for (k, v) in &self.0 {
            map.insert(k.clone(), serde_json::Value::String(v.as_str().to_string()));
        }
        map.serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for ModelOverrides {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let map = serde_json::Map::<String, serde_json::Value>::deserialize(deserializer)?;
        let mut out = Vec::new();
        for (k, v) in map {
            if let Some(p) = v.as_str().and_then(VisionModelPolicy::from_str) {
                out.push((k, p));
            }
        }
        Ok(ModelOverrides(out))
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VisionConfig {
    pub enabled: bool,
    pub strategy: VisionRoutingStrategy,
    pub models: Vec<VisionModelIdSerde>,
    #[serde(rename = "modelOverrides")]
    pub model_overrides: ModelOverrides,
    #[serde(rename = "timeoutMs")]
    pub timeout_ms: i64,
    #[serde(rename = "cacheEnabled")]
    pub cache_enabled: bool,
    #[serde(rename = "cacheTtlMs")]
    pub cache_ttl_ms: i64,
    #[serde(rename = "maxConcurrentImages")]
    pub max_concurrent_images: i64,
    #[serde(rename = "exploreEvery")]
    pub explore_every: i64,
    #[serde(rename = "circuitBreakerFailures")]
    pub circuit_breaker_failures: i64,
    #[serde(rename = "circuitBreakerCooldownMs")]
    pub circuit_breaker_cooldown_ms: i64,
    #[serde(rename = "paligemmaMaxTokens")]
    pub paligemma_max_tokens: i64,
    #[serde(rename = "paligemmaTemperature")]
    pub paligemma_temperature: f64,
    #[serde(rename = "nemotronMaxTokens")]
    pub nemotron_max_tokens: i64,
    #[serde(rename = "nemotronReasoningBudget")]
    pub nemotron_reasoning_budget: i64,
    #[serde(rename = "nemotronTemperature")]
    pub nemotron_temperature: f64,
    #[serde(rename = "visionPrompt")]
    pub vision_prompt: String,
    #[serde(rename = "keepOriginalImageWithDescription")]
    pub keep_original_image_with_description: bool,
}

/// Wrapper para serializar VisionModelId como string nos configs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct VisionModelIdSerde(pub VisionModelId);

impl VisionModelIdSerde {
    pub fn id(&self) -> VisionModelId {
        self.0
    }
}

impl Serialize for VisionModelIdSerde {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.0.as_str())
    }
}

impl<'de> Deserialize<'de> for VisionModelIdSerde {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let s = String::deserialize(deserializer)?;
        VisionModelId::from_id(&s)
            .map(VisionModelIdSerde)
            .ok_or_else(|| serde::de::Error::custom(format!("modelo de visão desconhecido: {s}")))
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct VisionModelSnapshot {
    pub model: String,
    pub label: &'static str,
    pub endpoint: &'static str,
    pub transport_kind: &'static str,
    pub enabled: bool,
    pub available: bool,
    pub in_flight: i64,
    pub leader: bool,
    pub circuit: &'static str,
    pub cooldown_remaining_ms: i64,
    pub max_base64_chars: Option<i64>,
    pub score: f64,
    pub reliability_score: i64,
    pub speed_score: i64,
    pub success_rate: Option<f64>,
    pub samples: i64,
    pub successes: i64,
    pub failures: i64,
    pub timeouts: i64,
    pub consecutive_failures: i64,
    pub ttft_ewma_ms: Option<i64>,
    pub duration_ewma_ms: Option<i64>,
    pub duration_p50_ms: Option<i64>,
    pub duration_p95_ms: Option<i64>,
    pub last_measured_at: Option<String>,
    pub last_error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct TargetModelVisionSnapshot {
    pub model: String,
    pub context_length: Option<i64>,
    pub parameters: Option<String>,
    pub input_modalities: Vec<String>,
    pub output_modalities: Vec<String>,
    pub supports_vision: Option<bool>,
    pub policy: VisionModelPolicy,
    pub effective_mode: &'static str,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct VisionRecentEntry {
    pub id: i64,
    pub at: String,
    pub vision_model: String,
    pub target_model: Option<String>,
    pub account: Option<String>,
    pub transport: Option<String>,
    pub source: &'static str,
    pub decision_reason: Option<String>,
    pub ok: bool,
    pub timed_out: bool,
    pub cache_hit: bool,
    pub failure_kind: Option<String>,
    pub ttft_ms: Option<i64>,
    pub duration_ms: i64,
    pub image_bytes: Option<i64>,
    pub output_chars: i64,
    pub failover_from: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct VisionHistoryPoint {
    pub at: String,
    pub vision_model: String,
    pub ok: bool,
    pub cache_hit: bool,
    pub ttft_ms: Option<i64>,
    pub duration_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct VisionSummary {
    pub enabled: bool,
    pub leader: Option<String>,
    pub in_flight: i64,
    pub avg_duration_ms: Option<i64>,
    pub avg_ttft_ms: Option<i64>,
    pub success_rate_pct: Option<f64>,
    pub total_calls: i64,
    pub cache_hits: i64,
    pub cache_entries: usize,
    pub failovers: i64,
    pub failures: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct VisionSnapshot {
    pub config: VisionConfig,
    pub benchmark_running: bool,
    pub metadata_updated_at: Option<String>,
    pub summary: VisionSummary,
    pub vision_models: Vec<VisionModelSnapshot>,
    pub target_models: Vec<TargetModelVisionSnapshot>,
    pub recent: Vec<VisionRecentEntry>,
    pub history: Vec<VisionHistoryPoint>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct VisionInvokeResult {
    pub text: String,
    pub ttft_ms: Option<i64>,
    pub duration_ms: i64,
    pub account: Option<String>,
    pub transport: Option<String>,
}

#[allow(dead_code)]
fn _model_id(_: ModelId) {}
