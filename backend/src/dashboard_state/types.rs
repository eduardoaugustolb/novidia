//! Registros de persistência — port dos tipos de `backend/dashboard-state.ts`.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

pub type DashboardSettings = Map<String, Value>;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProjectRecord {
    pub id: String,
    pub name: String,
    pub path: String,
    pub last_opened_at: String,
    pub created_at: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct OrchestratorOutcomeRecord {
    pub at: Option<String>,
    pub model: String,
    pub account: Option<String>,
    pub transport: Option<String>,
    pub source: String,
    pub decision_reason: Option<String>,
    pub task_kind: Option<String>,
    pub ok: bool,
    pub timed_out: Option<bool>,
    pub failure_kind: Option<String>,
    pub ttft_ms: Option<f64>,
    pub duration_ms: f64,
    pub output_tokens: Option<f64>,
    pub tokens_per_sec: Option<f64>,
    pub failover_from: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct OrchestratorOutcomeRow {
    pub id: i64,
    pub at: String,
    pub day: String,
    pub model: String,
    pub account: Option<String>,
    pub transport: Option<String>,
    pub source: String,
    pub decision_reason: Option<String>,
    pub task_kind: Option<String>,
    pub ok: i64,
    pub timed_out: i64,
    pub failure_kind: Option<String>,
    pub ttft_ms: Option<i64>,
    pub duration_ms: i64,
    pub output_tokens: i64,
    pub tokens_per_sec: Option<f64>,
    pub failover_from: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct VisionOutcomeRecord {
    pub at: Option<String>,
    pub vision_model: String,
    pub target_model: Option<String>,
    pub account: Option<String>,
    pub transport: Option<String>,
    pub source: String,
    pub decision_reason: Option<String>,
    pub ok: bool,
    pub timed_out: Option<bool>,
    pub cache_hit: Option<bool>,
    pub failure_kind: Option<String>,
    pub ttft_ms: Option<f64>,
    pub duration_ms: f64,
    pub image_bytes: Option<f64>,
    pub output_chars: Option<f64>,
    pub failover_from: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct VisionOutcomeRow {
    pub id: i64,
    pub at: String,
    pub day: String,
    pub vision_model: String,
    pub target_model: Option<String>,
    pub account: Option<String>,
    pub transport: Option<String>,
    pub source: String,
    pub decision_reason: Option<String>,
    pub ok: i64,
    pub timed_out: i64,
    pub cache_hit: i64,
    pub failure_kind: Option<String>,
    pub ttft_ms: Option<i64>,
    pub duration_ms: i64,
    pub image_bytes: Option<i64>,
    pub output_chars: i64,
    pub failover_from: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RequestTimingRecord {
    pub at: Option<String>,
    pub source: String,
    pub model: String,
    pub account: Option<String>,
    pub transport: String,
    pub page_mode: Option<String>,
    pub ok: bool,
    pub failure_kind: Option<String>,
    pub http_status: Option<f64>,
    pub queue_ms: Option<f64>,
    pub page_prep_ms: Option<f64>,
    pub submit_ms: Option<f64>,
    pub dispatch_ms: Option<f64>,
    pub upstream_wait_ms: Option<f64>,
    pub stream_ms: Option<f64>,
    pub first_byte_ms: Option<f64>,
    pub total_ms: f64,
    pub output_tokens: Option<f64>,
    pub tokens_per_sec: Option<f64>,
}

/// `Math.round` do JS (metade para +infinito) como inteiro.
pub fn js_round_i64(v: f64) -> i64 {
    (v + 0.5).floor() as i64
}

pub fn ms_int(value: Option<f64>) -> Option<i64> {
    value.filter(|v| v.is_finite()).map(|v| js_round_i64(v).max(0))
}

pub fn now_iso() -> String {
    chrono::Utc::now().format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string()
}

pub fn day_of(at: &str) -> String {
    at.chars().take(10).collect()
}
