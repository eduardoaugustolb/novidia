//! Estatísticas, métricas e plano de modelos de visão — port das partes
//! internas de `createVisionManager` em `backend/proxy/vision.ts`.

use super::types::{VisionConfig, VisionDecisionReason};
use crate::models::VisionModelId;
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
}

#[derive(Debug, Clone, PartialEq)]
pub struct VisionModelStats {
    pub window: Vec<WindowSample>,
    pub samples: i64,
    pub successes: i64,
    pub failures: i64,
    pub timeouts: i64,
    pub consecutive_failures: i64,
    pub cooldown_until: i64,
    pub circuit_opened_once: bool,
    pub in_flight: i64,
    pub ttft_ewma_ms: Option<f64>,
    pub duration_ewma_ms: Option<f64>,
    pub last_measured_at: Option<i64>,
    pub last_error: Option<String>,
}

impl Default for VisionModelStats {
    fn default() -> Self {
        VisionModelStats {
            window: Vec::new(),
            samples: 0,
            successes: 0,
            failures: 0,
            timeouts: 0,
            consecutive_failures: 0,
            cooldown_until: 0,
            circuit_opened_once: false,
            in_flight: 0,
            ttft_ewma_ms: None,
            duration_ewma_ms: None,
            last_measured_at: None,
            last_error: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct SampleEntry {
    pub ok: bool,
    pub timed_out: bool,
    pub cache_hit: bool,
    pub ttft_ms: Option<f64>,
    pub duration_ms: f64,
    pub was_half_open: bool,
    pub error_message: Option<String>,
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
    let v = sorted[idx as usize];
    Some((v + 0.5).floor() as i64)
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

pub fn circuit_state(stats: &VisionModelStats, now: i64) -> CircuitState {
    if !stats.circuit_opened_once {
        return CircuitState::Closed;
    }
    if now < stats.cooldown_until {
        CircuitState::Open
    } else {
        CircuitState::HalfOpen
    }
}

pub fn apply_sample(stats: &mut VisionModelStats, config: &VisionConfig, at_ms: i64, entry: &SampleEntry) {
    if entry.cache_hit {
        return;
    }
    stats.samples += 1;
    stats.last_measured_at = Some(stats.last_measured_at.unwrap_or(0).max(at_ms));
    stats.window.push(WindowSample {
        at_ms,
        ok: entry.ok,
        timed_out: entry.timed_out,
        ttft_ms: entry.ttft_ms,
        duration_ms: entry.duration_ms,
    });
    if stats.window.len() > WINDOW_SIZE {
        stats.window.remove(0);
    }
    if entry.ok {
        stats.successes += 1;
        stats.consecutive_failures = 0;
        stats.cooldown_until = 0;
        stats.circuit_opened_once = false;
        stats.last_error = None;
        if let Some(ttft) = entry.ttft_ms.filter(|v| v.is_finite()) {
            stats.ttft_ewma_ms = Some(ewma(stats.ttft_ewma_ms, ttft.max(1.0)));
        }
        if entry.duration_ms.is_finite() {
            stats.duration_ewma_ms = Some(ewma(stats.duration_ewma_ms, entry.duration_ms.max(1.0)));
        }
    } else {
        stats.failures += 1;
        if entry.timed_out {
            stats.timeouts += 1;
        }
        stats.consecutive_failures += 1;
        if let Some(msg) = &entry.error_message {
            stats.last_error = Some(msg.clone());
        }
        if entry.was_half_open || stats.consecutive_failures >= config.circuit_breaker_failures {
            stats.cooldown_until = at_ms + config.circuit_breaker_cooldown_ms;
            stats.circuit_opened_once = true;
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct VisionMetrics {
    pub reliability: f64,
    pub speed: f64,
    pub effective_latency_ms: f64,
    pub score: f64,
    pub circuit: CircuitState,
}

fn round1(v: f64) -> f64 {
    ((v * 10.0) + 0.5).floor() / 10.0
}

pub fn compute_metrics(
    config: &VisionConfig,
    stats_by_model: &HashMap<VisionModelId, VisionModelStats>,
    pool: &[VisionModelId],
    now: i64,
) -> HashMap<VisionModelId, VisionMetrics> {
    let durations: Vec<f64> = pool
        .iter()
        .filter_map(|m| {
            let s = stats_by_model.get(m)?;
            match s.duration_ewma_ms {
                Some(v) => Some(v),
                None => s.ttft_ewma_ms,
            }
        })
        .filter(|v| *v > 0.0)
        .collect();
    let best_duration = durations.iter().cloned().fold(None::<f64>, |acc, v| {
        Some(match acc {
            Some(b) => b.min(v),
            None => v,
        })
    });

    let mut map = HashMap::new();
    for model in VisionModelId::all() {
        let stats = match stats_by_model.get(&model) {
            Some(s) => s.clone(),
            None => VisionModelStats::default(),
        };
        let circuit = circuit_state(&stats, now);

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
        let reliability = (raw_reliability * 0.65f64.powi(stats.consecutive_failures as i32)).clamp(0.0, 1.0);

        let base_duration = stats.duration_ewma_ms.or(stats.ttft_ewma_ms);
        let base_ttft = stats.ttft_ewma_ms.or(base_duration);
        let raw_latency = match base_duration {
            Some(d) => 0.7 * d + 0.3 * base_ttft.unwrap_or(d),
            None => 1500.0,
        };
        let effective_latency_ms =
            raw_latency * (1.0 + 0.35 * stats.in_flight as f64) * 1.4f64.powi(stats.consecutive_failures as i32);

        let mut speed = 0.55f64;
        if let Some(d) = base_duration.filter(|v| *v > 0.0) {
            let rel = match best_duration {
                Some(best) => (best / d).min(1.0),
                None => 0.6,
            };
            let abs = (1.0 - d / (config.timeout_ms.max(1) as f64)).clamp(0.0, 1.0);
            speed = 0.65 * rel + 0.35 * abs;
        }

        let (w_rel, w_spd) = match config.strategy {
            super::types::VisionRoutingStrategy::Fastest => (0.25, 0.75),
            super::types::VisionRoutingStrategy::Balanced => (0.45, 0.55),
            super::types::VisionRoutingStrategy::RoundRobin => (0.5, 0.5),
        };
        let gate = if reliability < 0.5 { reliability } else { 1.0 };
        let load_penalty = 1.0 / (1.0 + 0.25 * stats.in_flight as f64);
        let score = round1(100.0 * (w_rel * reliability + w_spd * speed) * gate * load_penalty);
        map.insert(model, VisionMetrics { reliability, speed, effective_latency_ms, score, circuit });
    }
    map
}

#[derive(Debug, Clone, PartialEq)]
pub struct PlannedVisionModel {
    pub model: VisionModelId,
    pub reason: VisionDecisionReason,
}

pub fn plan_models(
    config: &VisionConfig,
    stats_by_model: &HashMap<VisionModelId, VisionModelStats>,
    eligible: &[VisionModelId],
    now: i64,
    calls_since_probe: &mut i64,
    rr_cursor: &mut i64,
    cold_cursor: &mut i64,
) -> Vec<PlannedVisionModel> {
    if eligible.is_empty() {
        return Vec::new();
    }
    let metrics = compute_metrics(config, stats_by_model, eligible, now);
    let mut active_pool: Vec<VisionModelId> = Vec::new();
    let mut open_pool: Vec<VisionModelId> = Vec::new();
    for m in eligible {
        if metrics.get(m).map(|x| x.circuit) == Some(CircuitState::Open) {
            open_pool.push(*m);
        } else {
            active_pool.push(*m);
        }
    }
    let stat_of = |m: &VisionModelId| -> VisionModelStats {
        stats_by_model.get(m).cloned().unwrap_or_default()
    };
    let rank_fastest = |list: &[VisionModelId]| -> Vec<VisionModelId> {
        let mut v = list.to_vec();
        v.sort_by(|a, b| {
            let la = metrics.get(a).map(|x| x.effective_latency_ms).unwrap_or(0.0);
            let lb = metrics.get(b).map(|x| x.effective_latency_ms).unwrap_or(0.0);
            la.partial_cmp(&lb)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then(metrics.get(b).map(|x| x.score).unwrap_or(0.0).partial_cmp(&metrics.get(a).map(|x| x.score).unwrap_or(0.0)).unwrap_or(std::cmp::Ordering::Equal))
        });
        v
    };
    let rank_score = |list: &[VisionModelId]| -> Vec<VisionModelId> {
        let mut v = list.to_vec();
        v.sort_by(|a, b| {
            metrics
                .get(b)
                .map(|x| x.score)
                .unwrap_or(0.0)
                .partial_cmp(&metrics.get(a).map(|x| x.score).unwrap_or(0.0))
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        v
    };
    let rank_open = |list: &[VisionModelId]| -> Vec<VisionModelId> {
        let mut v = list.to_vec();
        v.sort_by(|a, b| {
            let ca = stat_of(a).cooldown_until;
            let cb = stat_of(b).cooldown_until;
            ca.cmp(&cb).then(
                metrics
                    .get(a)
                    .map(|x| x.effective_latency_ms)
                    .unwrap_or(0.0)
                    .partial_cmp(&metrics.get(b).map(|x| x.effective_latency_ms).unwrap_or(0.0))
                    .unwrap_or(std::cmp::Ordering::Equal),
            )
        });
        v
    };

    let (primary, reason): (VisionModelId, VisionDecisionReason) = if active_pool.is_empty() {
        (rank_open(&open_pool)[0], VisionDecisionReason::FallbackOpen)
    } else {
        let cold: Vec<VisionModelId> = active_pool.iter().filter(|m| stat_of(m).samples == 0).copied().collect();
        if !cold.is_empty() {
            let picked = cold[(*cold_cursor % cold.len() as i64) as usize];
            *cold_cursor += 1;
            *calls_since_probe = 0;
            (picked, VisionDecisionReason::ColdProbe)
        } else if config.explore_every > 0 && *calls_since_probe >= config.explore_every && active_pool.len() > 1 {
            let mut sorted = active_pool.clone();
            sorted.sort_by_key(|m| stat_of(m).last_measured_at.unwrap_or(0));
            *calls_since_probe = 0;
            (sorted[0], VisionDecisionReason::LatencyProbe)
        } else if config.strategy == super::types::VisionRoutingStrategy::RoundRobin {
            let picked = active_pool[(*rr_cursor % active_pool.len() as i64) as usize];
            *rr_cursor += 1;
            *calls_since_probe += 1;
            (picked, VisionDecisionReason::Strategy(super::types::VisionRoutingStrategy::RoundRobin))
        } else if config.strategy == super::types::VisionRoutingStrategy::Fastest {
            *calls_since_probe += 1;
            (rank_fastest(&active_pool)[0], VisionDecisionReason::Strategy(super::types::VisionRoutingStrategy::Fastest))
        } else {
            *calls_since_probe += 1;
            (rank_score(&active_pool)[0], VisionDecisionReason::Strategy(super::types::VisionRoutingStrategy::Balanced))
        }
    };

    let rest_active_pool: Vec<VisionModelId> = active_pool.iter().filter(|m| **m != primary).copied().collect();
    let rest_open_pool: Vec<VisionModelId> = open_pool.iter().filter(|m| **m != primary).copied().collect();
    let rest_active = if config.strategy == super::types::VisionRoutingStrategy::Fastest {
        rank_fastest(&rest_active_pool)
    } else {
        rank_score(&rest_active_pool)
    };
    let rest_open = rank_open(&rest_open_pool);
    let mut out = vec![PlannedVisionModel { model: primary, reason }];
    for m in rest_active {
        out.push(PlannedVisionModel { model: m, reason: VisionDecisionReason::Failover });
    }
    for m in rest_open {
        out.push(PlannedVisionModel { model: m, reason: VisionDecisionReason::FallbackOpen });
    }
    out
}
