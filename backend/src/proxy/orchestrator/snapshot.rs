//! Snapshot do dashboard do orquestrador — port de `snapshot()` em
//! `backend/proxy/orchestrator.ts`.

use super::stats::{bench_info, compute_metrics, percentile};
use super::types::*;
use super::Orchestrator;
use crate::models::ModelId;

fn js_round(v: f64) -> i64 {
    (v + 0.5).floor() as i64
}

fn round1(v: f64) -> f64 {
    ((v * 10.0) + 0.5).floor() / 10.0
}

impl Orchestrator {
    pub fn snapshot(
        &self,
        available_models: &[ModelId],
        has_slot: &dyn Fn(ModelId) -> bool,
        benchmark_running: bool,
        now: i64,
    ) -> OrchestratorSnapshot {
        let inner = self.inner.lock().unwrap();
        let config = inner.config.clone();
        let eligible: Vec<ModelId> = config
            .models
            .iter()
            .filter(|m| available_models.contains(m))
            .copied()
            .collect();
        let pool: Vec<ModelId> = if eligible.is_empty() { ModelId::all().to_vec() } else { eligible.clone() };
        let metrics = compute_metrics(&config, &inner.stats, &pool, now);

        let active_eligible: Vec<ModelId> = eligible
            .iter()
            .filter(|m| metrics.get(m).map(|x| x.circuit.as_str()) != Some("open"))
            .copied()
            .collect();
        let leader_pool: Vec<ModelId> = if active_eligible.is_empty() { eligible.clone() } else { active_eligible };
        let leader: Option<ModelId> = if leader_pool.is_empty() {
            None
        } else {
            let mut sorted = leader_pool.clone();
            sorted.sort_by(|a, b| {
                let sa = metrics.get(a).map(|x| x.score).unwrap_or(0.0);
                let sb = metrics.get(b).map(|x| x.score).unwrap_or(0.0);
                sb.partial_cmp(&sa).unwrap_or(std::cmp::Ordering::Equal)
            });
            sorted.first().copied()
        };

        let empty = super::stats::ModelStats::default();
        let mut total_outcomes = 0i64;
        let mut total_successes = 0i64;
        let mut total_failures = 0i64;
        let mut total_timeouts = 0i64;
        let mut ttft_values: Vec<i64> = Vec::new();

        let models: Vec<ModelSnapshot> = ModelId::all()
            .iter()
            .map(|model| {
                let st = inner.stats.get(model).unwrap_or(&empty);
                let calc = metrics.get(model).cloned().unwrap_or(super::stats::Metrics {
                    reliability: 0.0,
                    speed: 0.0,
                    score: 0.0,
                    circuit: super::stats::CircuitState::Closed,
                });
                let enabled = config.models.contains(model);
                let available = available_models.contains(model);
                let ttfts: Vec<f64> = st
                    .window
                    .iter()
                    .filter_map(|s| s.ttft_ms)
                    .filter(|v| *v > 0.0)
                    .collect();
                let bench = bench_info(st, &config, now);
                total_outcomes += st.samples;
                total_successes += st.successes;
                total_failures += st.failures;
                total_timeouts += st.timeouts;
                if let Some(v) = st.ttft_ewma_ms {
                    ttft_values.push(js_round(v));
                }
                ModelSnapshot {
                    model: *model,
                    enabled,
                    available,
                    has_slot: available && has_slot(*model),
                    leader: leader == Some(*model),
                    circuit: calc.circuit.as_str(),
                    cooldown_remaining_ms: if calc.circuit == super::stats::CircuitState::Open {
                        (st.cooldown_until - now).max(0)
                    } else {
                        0
                    },
                    score: calc.score,
                    reliability_score: js_round(calc.reliability * 100.0),
                    speed_score: js_round(calc.speed * 100.0),
                    success_rate: if st.samples > 0 {
                        Some(round1(st.successes as f64 / st.samples as f64 * 100.0))
                    } else {
                        None
                    },
                    samples: st.samples,
                    successes: st.successes,
                    failures: st.failures,
                    timeouts: st.timeouts,
                    consecutive_failures: st.consecutive_failures,
                    ttft_ewma_ms: st.ttft_ewma_ms.map(js_round),
                    ttft_p50_ms: percentile(&ttfts, 0.5),
                    ttft_p95_ms: percentile(&ttfts, 0.95),
                    duration_ewma_ms: st.duration_ewma_ms.map(js_round),
                    tokens_per_sec_ewma: st.tokens_per_sec_ewma.map(round1),
                    last_measured_at: st.last_measured_at.map(|ms| {
                        chrono::DateTime::from_timestamp_millis(ms)
                            .map(|dt| dt.format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string())
                            .unwrap_or_default()
                    }),
                    needs_bench: enabled && available && bench.needs_bench,
                    bench_reason: if enabled && available { bench.reason } else { None },
                    failure_breakdown: {
                        let mut map = serde_json::Map::new();
                        for (k, v) in &st.failure_breakdown {
                            map.insert(k.clone(), serde_json::json!(v));
                        }
                        map
                    },
                }
            })
            .collect();

        let effective_accuracy_pct = if inner.total_requests > 0 {
            Some(round1(inner.resolved_requests as f64 / inner.total_requests as f64 * 100.0))
        } else if total_outcomes > 0 {
            Some(round1(total_successes as f64 / total_outcomes as f64 * 100.0))
        } else {
            None
        };
        let avg_ttft_ms = if ttft_values.is_empty() {
            None
        } else {
            Some(js_round(ttft_values.iter().sum::<i64>() as f64 / ttft_values.len() as f64))
        };

        let history: Vec<OrchestratorHistoryPoint> = {
            let mut asc: Vec<&OrchestratorRecentEntry> = inner.recent.iter().collect();
            asc.reverse();
            asc.iter()
                .skip(asc.len().saturating_sub(120))
                .map(|e| OrchestratorHistoryPoint {
                    at: e.at.clone(),
                    model: e.model.clone(),
                    ok: e.ok,
                    timed_out: e.timed_out,
                    ttft_ms: e.ttft_ms,
                    duration_ms: e.duration_ms,
                    tokens_per_sec: e.tokens_per_sec,
                    source: e.source.clone(),
                })
                .collect()
        };

        OrchestratorSnapshot {
            config: config.clone(),
            benchmark_running,
            summary: OrchestratorSummary {
                leader,
                enabled_count: config.models.len() as i64,
                available_count: eligible.len() as i64,
                total_requests: inner.total_requests,
                resolved_requests: inner.resolved_requests,
                failover_saves: inner.failover_saves,
                effective_accuracy_pct,
                avg_ttft_ms,
                total_outcomes,
                total_timeouts,
                total_failures,
            },
            models,
            recent: inner.recent.clone(),
            history,
        }
    }
}
