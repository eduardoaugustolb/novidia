//! Estatísticas por modelo do orquestrador — port das partes internas de
//! `backend/proxy/orchestrator.ts`.

use super::types::OrchestratorConfig;
use crate::models::ModelId;
use std::collections::HashMap;

pub const WINDOW_SIZE: usize = 40;
pub const EWMA_ALPHA: f64 = 0.35;

#[derive(Debug, Clone, PartialEq)]
pub struct WindowSample {
    pub at_ms: i64,
    pub ok: bool,
    pub timed_out: bool,
    pub ttft_ms: Option<f64>,
    pub duration_ms: f64,
    pub tokens_per_sec: Option<f64>,
    pub failure_kind: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ModelStats {
    pub window: Vec<WindowSample>,
    pub samples: i64,
    pub successes: i64,
    pub failures: i64,
    pub timeouts: i64,
    pub consecutive_failures: i64,
    pub cooldown_until: i64,
    pub circuit_opened_once: bool,
    pub ttft_ewma_ms: Option<f64>,
    pub duration_ewma_ms: Option<f64>,
    pub tokens_per_sec_ewma: Option<f64>,
    pub last_measured_at: Option<i64>,
    pub failure_breakdown: Vec<(String, i64)>,
}

impl Default for ModelStats {
    fn default() -> Self {
        ModelStats {
            window: Vec::new(),
            samples: 0,
            successes: 0,
            failures: 0,
            timeouts: 0,
            consecutive_failures: 0,
            cooldown_until: 0,
            circuit_opened_once: false,
            ttft_ewma_ms: None,
            duration_ewma_ms: None,
            tokens_per_sec_ewma: None,
            last_measured_at: None,
            failure_breakdown: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct SampleEntry {
    pub ok: bool,
    pub timed_out: bool,
    pub failure_kind: Option<String>,
    pub ttft_ms: Option<f64>,
    pub duration_ms: f64,
    pub tokens_per_sec: Option<f64>,
    pub was_half_open: bool,
}

pub fn ewma(prev: Option<f64>, value: f64) -> f64 {
    match prev {
        None => value,
        Some(p) => p * (1.0 - EWMA_ALPHA) + value * EWMA_ALPHA,
    }
}

pub fn percentile(values: &[f64], ratio: f64) -> Option<i64> {
    if values.is_empty() {
        return None;
    }
    let mut sorted = values.to_vec();
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let idx = (((sorted.len() as f64 * ratio).ceil() as i64) - 1).clamp(0, sorted.len() as i64 - 1);
    Some(((sorted[idx as usize]) + 0.5).floor() as i64)
}

pub fn apply_sample(stats: &mut ModelStats, config: &OrchestratorConfig, at_ms: i64, entry: &SampleEntry) {
    stats.samples += 1;
    stats.last_measured_at = Some(stats.last_measured_at.unwrap_or(0).max(at_ms));
    stats.window.push(WindowSample {
        at_ms,
        ok: entry.ok,
        timed_out: entry.timed_out,
        ttft_ms: entry.ttft_ms,
        duration_ms: entry.duration_ms,
        tokens_per_sec: entry.tokens_per_sec,
        failure_kind: entry.failure_kind.clone(),
    });
    if stats.window.len() > WINDOW_SIZE {
        stats.window.remove(0);
    }
    if entry.ok {
        stats.successes += 1;
        stats.consecutive_failures = 0;
        stats.cooldown_until = 0;
        stats.circuit_opened_once = false;
        if let Some(ttft) = entry.ttft_ms.filter(|v| v.is_finite()) {
            stats.ttft_ewma_ms = Some(ewma(stats.ttft_ewma_ms, ttft.max(1.0)));
        }
        if entry.duration_ms.is_finite() {
            stats.duration_ewma_ms = Some(ewma(stats.duration_ewma_ms, entry.duration_ms.max(1.0)));
        }
        if let Some(tps) = entry.tokens_per_sec.filter(|v| v.is_finite() && *v > 0.0) {
            stats.tokens_per_sec_ewma = Some(ewma(stats.tokens_per_sec_ewma, tps));
        }
    } else {
        stats.failures += 1;
        if entry.timed_out {
            stats.timeouts += 1;
        }
        let kind = entry
            .failure_kind
            .clone()
            .unwrap_or_else(|| if entry.timed_out { "stall".to_string() } else { "server".to_string() });
        match stats.failure_breakdown.iter_mut().find(|(k, _)| *k == kind) {
            Some(slot) => slot.1 += 1,
            None => stats.failure_breakdown.push((kind, 1)),
        }
        stats.consecutive_failures += 1;
        if entry.was_half_open || stats.consecutive_failures >= config.circuit_breaker_failures {
            stats.cooldown_until = at_ms + config.circuit_breaker_cooldown_ms;
            stats.circuit_opened_once = true;
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CircuitState {
    Closed,
    Open,
    HalfOpen,
}

impl CircuitState {
    pub fn as_str(&self) -> &'static str {
        match self {
            CircuitState::Closed => "closed",
            CircuitState::Open => "open",
            CircuitState::HalfOpen => "half-open",
        }
    }
}

pub fn circuit_state(stats: &ModelStats, now: i64) -> CircuitState {
    if !stats.circuit_opened_once {
        return CircuitState::Closed;
    }
    if now < stats.cooldown_until {
        CircuitState::Open
    } else {
        CircuitState::HalfOpen
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BenchInfo {
    pub needs_bench: bool,
    pub reason: Option<&'static str>,
}

pub fn bench_info(stats: &ModelStats, config: &OrchestratorConfig, now: i64) -> BenchInfo {
    if circuit_state(stats, now) == CircuitState::HalfOpen {
        return BenchInfo { needs_bench: true, reason: Some("recovery") };
    }
    if stats.samples < 2 {
        return BenchInfo { needs_bench: true, reason: Some("cold") };
    }
    if config.bench_stale_ms > 0 {
        if let Some(last) = stats.last_measured_at {
            if now - last >= config.bench_stale_ms {
                return BenchInfo { needs_bench: true, reason: Some("stale") };
            }
        }
    }
    BenchInfo { needs_bench: false, reason: None }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Metrics {
    pub reliability: f64,
    pub speed: f64,
    pub score: f64,
    pub circuit: CircuitState,
}

fn round1(v: f64) -> f64 {
    ((v * 10.0) + 0.5).floor() / 10.0
}

pub fn compute_metrics(
    config: &OrchestratorConfig,
    stats_by_model: &HashMap<ModelId, ModelStats>,
    pool: &[ModelId],
    now: i64,
) -> HashMap<ModelId, Metrics> {
    let empty = ModelStats::default();
    let get = |m: &ModelId| stats_by_model.get(m).unwrap_or(&empty);
    let ttfts: Vec<f64> = pool.iter().filter_map(|m| get(m).ttft_ewma_ms).filter(|v| *v > 0.0).collect();
    let durations: Vec<f64> = pool.iter().filter_map(|m| get(m).duration_ewma_ms).filter(|v| *v > 0.0).collect();
    let tps_list: Vec<f64> = pool.iter().filter_map(|m| get(m).tokens_per_sec_ewma).filter(|v| *v > 0.0).collect();

    let best_ttft = ttfts.iter().cloned().fold(None::<f64>, |a, v| Some(a.map_or(v, |b| b.min(v))));
    let best_duration = durations.iter().cloned().fold(None::<f64>, |a, v| Some(a.map_or(v, |b| b.min(v))));
    let best_tps = if tps_list.is_empty() { 40.0 } else { tps_list.iter().cloned().fold(40.0f64, f64::max) };

    let mut map = HashMap::new();
    for model in ModelId::all() {
        let stats = get(&model);
        let circuit = circuit_state(stats, now);

        // Confiabilidade: janela deslizante com decaimento temporal + prior Bayesiano Beta(2, 0.5).
        let mut ok_weight = 2.0f64;
        let mut fail_weight = 0.5f64;
        let len = stats.window.len();
        for (i, sample) in stats.window.iter().enumerate() {
            let age_factor = 0.92f64.powi((len - 1 - i) as i32);
            if sample.ok {
                ok_weight += age_factor;
            } else {
                fail_weight += age_factor * if sample.timed_out { 1.25 } else { 1.0 };
            }
        }
        let raw_reliability = ok_weight / (ok_weight + fail_weight);
        let reliability =
            (raw_reliability * 0.65f64.powi(stats.consecutive_failures as i32)).clamp(0.0, 1.0);

        // Velocidade: combina TTFT, vazão (tokens/s) e duração total.
        let mut speed = 0.55f64;
        if let Some(ttft) = stats.ttft_ewma_ms.filter(|v| *v > 0.0) {
            let rel_ttft = match best_ttft {
                Some(best) => (best / ttft).min(1.0),
                None => 0.6,
            };
            let abs_ttft = (1.0 - ttft / (config.response_timeout_ms.max(1) as f64)).clamp(0.0, 1.0);
            let ttft_score = 0.5 * rel_ttft + 0.5 * abs_ttft;
            let tps_score = match stats.tokens_per_sec_ewma.filter(|v| *v > 0.0) {
                Some(tps) => (tps / best_tps).min(1.0),
                None => 0.5,
            };
            let dur_score = match (stats.duration_ewma_ms, best_duration) {
                (Some(d), Some(best)) if d > 0.0 => (best / d).min(1.0),
                _ => 0.5,
            };
            speed = 0.55 * ttft_score + 0.25 * tps_score + 0.20 * dur_score;
        }

        let (w_rel, w_spd) = match config.strategy {
            super::types::OrchestratorStrategy::Reliable => (0.75, 0.25),
            super::types::OrchestratorStrategy::Fastest => (0.35, 0.65),
            super::types::OrchestratorStrategy::Balanced => (0.55, 0.45),
        };
        let gate = if reliability < 0.5 { reliability } else { 1.0 };
        let score = round1(100.0 * (w_rel * reliability + w_spd * speed) * gate);
        map.insert(model, Metrics { reliability, speed, score, circuit });
    }
    map
}
