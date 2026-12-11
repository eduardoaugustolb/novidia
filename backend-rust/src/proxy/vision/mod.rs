//! Gerenciador de visão — port de `createVisionManager` em
//! `backend/proxy/vision.ts`, dividido em config, imagens, stats,
//! descrição/benchmark e snapshot.

pub mod config;
pub mod describe;
pub mod images;
pub mod stats;
pub mod types;

pub use config::{default_vision_config, validate_vision_config, SAMPLE_BENCHMARK_IMAGE_DATA_URL};
pub use describe::{FetchBytes, ImageFetcher, ReqwestImageFetcher, VisionInvoker};
pub use images::{count_images_in_messages, extract_image_url, has_images_in_messages, move_tool_images_to_user};
pub use types::*;

use crate::dashboard_state::{DashboardState, VisionOutcomeRecord};
use crate::model_metadata::ModelMetadata;
use crate::models::{resolve_supports_vision, ModelId, VisionModelId};
use serde_json::Value;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

pub const MAX_CACHE_ENTRIES: usize = 256;

#[derive(Debug, Clone)]
pub struct CacheEntry {
    pub text: String,
    pub model: VisionModelId,
    pub duration_ms: i64,
    pub expires_at: i64,
}

pub struct Inner {
    pub config: VisionConfig,
    pub stats: HashMap<VisionModelId, stats::VisionModelStats>,
    pub metadata: HashMap<ModelId, ModelMetadata>,
    pub metadata_updated_at: Option<String>,
    pub recent: Vec<VisionRecentEntry>,
    pub sequence: i64,
    pub total_calls: i64,
    pub cache_hits: i64,
    pub failover_count: i64,
    pub calls_since_probe: i64,
    pub rr_cursor: i64,
    pub cold_cursor: i64,
    pub benchmark_running: bool,
    pub cache: Vec<(String, CacheEntry)>,
    pub subscribers: Vec<(u64, Box<dyn FnMut(VisionSnapshot) + Send>)>,
    pub next_subscriber: u64,
}

pub struct VisionManager {
    pub inner: Mutex<Inner>,
    pub state: Option<Arc<DashboardState>>,
    pub is_available: Arc<dyn Fn(VisionModelId) -> bool + Send + Sync>,
    pub now: Arc<dyn Fn() -> i64 + Send + Sync>,
    pub invoker: Mutex<Option<Arc<dyn VisionInvoker>>>,
    pub fetcher: Arc<dyn ImageFetcher>,
    pub inflight: Mutex<HashMap<String, Arc<describe::InflightEntry>>>,
}

pub fn now_ms_default() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

pub fn iso_from_ms(ms: i64) -> String {
    chrono::DateTime::from_timestamp_millis(ms)
        .map(|dt| dt.format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string())
        .unwrap_or_else(|| "1970-01-01T00:00:00.000Z".to_string())
}

impl VisionManager {
    pub fn new(
        state: Option<Arc<DashboardState>>,
        initial_config: Option<&Value>,
        is_available: Arc<dyn Fn(VisionModelId) -> bool + Send + Sync>,
        invoker: Option<Arc<dyn VisionInvoker>>,
        fetcher: Arc<dyn ImageFetcher>,
        now: Arc<dyn Fn() -> i64 + Send + Sync>,
    ) -> Result<Arc<Self>, String> {
        let mut config = default_vision_config();
        if let Some(patch) = initial_config {
            config = validate_vision_config(patch, &config)?;
        }
        if let Some(s) = &state {
            if let Some(saved) = s.vision_config() {
                if let Ok(validated) = validate_vision_config(&saved, &config) {
                    config = validated;
                }
            }
        }
        let manager = Arc::new(VisionManager {
            inner: Mutex::new(Inner {
                config,
                stats: VisionModelId::all().into_iter().map(|m| (m, stats::VisionModelStats::default())).collect(),
                metadata: HashMap::new(),
                metadata_updated_at: None,
                recent: Vec::new(),
                sequence: 0,
                total_calls: 0,
                cache_hits: 0,
                failover_count: 0,
                calls_since_probe: 0,
                rr_cursor: 0,
                cold_cursor: 0,
                benchmark_running: false,
                cache: Vec::new(),
                subscribers: Vec::new(),
                next_subscriber: 0,
            }),
            state,
            is_available,
            now,
            invoker: Mutex::new(invoker),
            fetcher,
            inflight: Mutex::new(HashMap::new()),
        });
        if let Some(s) = &manager.state {
            let rows = s.vision_outcomes(300);
            manager.hydrate(&rows);
        }
        Ok(manager)
    }

    pub fn with_defaults(state: Option<Arc<DashboardState>>) -> Result<Arc<Self>, String> {
        Self::new(
            state,
            None,
            Arc::new(|_| true),
            None,
            Arc::new(ReqwestImageFetcher::new()),
            Arc::new(now_ms_default),
        )
    }

    pub fn now(&self) -> i64 {
        (self.now)()
    }

    pub fn set_invoker(&self, invoker: Arc<dyn VisionInvoker>) {
        *self.invoker.lock().unwrap() = Some(invoker);
    }

    pub fn get_config(&self) -> VisionConfig {
        self.inner.lock().unwrap().config.clone()
    }

    pub fn configure(&self, patch: &Value) -> Result<VisionConfig, String> {
        let new_config = {
            let inner = self.inner.lock().unwrap();
            validate_vision_config(patch, &inner.config)?
        };
        {
            let mut inner = self.inner.lock().unwrap();
            inner.config = new_config.clone();
        }
        if let Some(s) = &self.state {
            let value = serde_json::to_value(&new_config).unwrap_or(Value::Null);
            s.save_vision_config(&value);
        }
        self.notify();
        Ok(new_config)
    }

    fn hydrate(&self, rows: &[crate::dashboard_state::VisionOutcomeRow]) {
        let mut inner = self.inner.lock().unwrap();
        for row in rows.iter().rev() {
            let Some(model) = VisionModelId::from_id(&row.vision_model) else { continue };
            let at_ms = parse_iso_ms(&row.at).unwrap_or_else(|| self.now());
            inner.total_calls += 1;
            if row.cache_hit == 1 {
                inner.cache_hits += 1;
            }
            if row.failover_from.is_some() {
                inner.failover_count += 1;
            }
            let was_half_open = {
                let st = inner.stats.entry(model).or_default();
                stats::circuit_state(st, at_ms) == stats::CircuitState::HalfOpen
            };
            let config = inner.config.clone();
            let st = inner.stats.entry(model).or_default();
            stats::apply_sample(
                st,
                &config,
                at_ms,
                &stats::SampleEntry {
                    ok: row.ok == 1,
                    timed_out: row.timed_out == 1,
                    cache_hit: row.cache_hit == 1,
                    ttft_ms: row.ttft_ms.map(|v| v as f64),
                    duration_ms: row.duration_ms as f64,
                    was_half_open,
                    error_message: None,
                },
            );
        }
        inner.recent = rows
            .iter()
            .take(100)
            .map(|row| VisionRecentEntry {
                id: row.id,
                at: row.at.clone(),
                vision_model: row.vision_model.clone(),
                target_model: row.target_model.clone(),
                account: row.account.clone(),
                transport: row.transport.clone(),
                source: if row.source == "benchmark" { "benchmark" } else { "bridge" },
                decision_reason: row.decision_reason.clone(),
                ok: row.ok == 1,
                timed_out: row.timed_out == 1,
                cache_hit: row.cache_hit == 1,
                failure_kind: row.failure_kind.clone(),
                ttft_ms: row.ttft_ms,
                duration_ms: row.duration_ms,
                image_bytes: row.image_bytes,
                output_chars: row.output_chars,
                failover_from: row.failover_from.clone(),
            })
            .collect();
        inner.sequence = rows.first().map(|r| r.id).unwrap_or(0);
    }

    pub fn record_outcome(&self, input: &VisionOutcomeRecord, error_message: Option<&str>) {
        let now = self.now();
        let at_iso = input.at.clone().unwrap_or_else(|| iso_from_ms(now));
        let timed_out = input.timed_out.unwrap_or(false);
        let cache_hit = input.cache_hit.unwrap_or(false);
        let outcome_for_state = input.clone();
        {
            let mut inner = self.inner.lock().unwrap();
            inner.total_calls += 1;
            if cache_hit {
                inner.cache_hits += 1;
            }
            if input.failover_from.is_some() {
                inner.failover_count += 1;
            }
            if let Some(model) = VisionModelId::from_id(&input.vision_model) {
                let config = inner.config.clone();
                let was_half_open = {
                    let st = inner.stats.entry(model).or_default();
                    stats::circuit_state(st, now) == stats::CircuitState::HalfOpen
                };
                let st = inner.stats.entry(model).or_default();
                stats::apply_sample(
                    st,
                    &config,
                    now,
                    &stats::SampleEntry {
                        ok: input.ok,
                        timed_out,
                        cache_hit,
                        ttft_ms: input.ttft_ms,
                        duration_ms: input.duration_ms,
                        was_half_open,
                        error_message: error_message.map(|s| s.to_string()),
                    },
                );
            }
            inner.sequence += 1;
            let entry = VisionRecentEntry {
                id: inner.sequence,
                at: at_iso,
                vision_model: input.vision_model.clone(),
                target_model: input.target_model.clone(),
                account: input.account.clone(),
                transport: input.transport.clone(),
                source: if input.source == "benchmark" { "benchmark" } else { "bridge" },
                decision_reason: input.decision_reason.clone(),
                ok: input.ok,
                timed_out,
                cache_hit,
                failure_kind: input.failure_kind.clone(),
                ttft_ms: input.ttft_ms.map(|v| js_round(v).max(0)),
                duration_ms: js_round(input.duration_ms).max(0),
                image_bytes: input.image_bytes.map(|v| js_round(v).max(0)),
                output_chars: js_round(input.output_chars.unwrap_or(0.0)).max(0),
                failover_from: input.failover_from.clone(),
            };
            inner.recent.insert(0, entry);
            inner.recent.truncate(100);
        }
        if let Some(s) = &self.state {
            s.record_vision_outcome(&outcome_for_state);
        }
        self.notify();
    }

    pub fn notify(&self) {
        let has_subs = !self.inner.lock().unwrap().subscribers.is_empty();
        if !has_subs {
            return;
        }
        let snap = self.snapshot();
        let mut inner = self.inner.lock().unwrap();
        let mut dead: Vec<u64> = Vec::new();
        for (id, listener) in inner.subscribers.iter_mut() {
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| listener(snap.clone())));
            if result.is_err() {
                dead.push(*id);
            }
        }
        if !dead.is_empty() {
            inner.subscribers.retain(|(id, _)| !dead.contains(id));
        }
    }

    pub fn subscribe(&self, listener: Box<dyn FnMut(VisionSnapshot) + Send>) -> u64 {
        let mut inner = self.inner.lock().unwrap();
        inner.next_subscriber += 1;
        let id = inner.next_subscriber;
        inner.subscribers.push((id, listener));
        id
    }

    pub fn unsubscribe(&self, id: u64) {
        self.inner.lock().unwrap().subscribers.retain(|(sid, _)| *sid != id);
    }

    pub fn get_model_policy(&self, model: ModelId) -> VisionModelPolicy {
        self.inner
            .lock()
            .unwrap()
            .config
            .model_overrides
            .get(model.as_str())
            .unwrap_or(VisionModelPolicy::Auto)
    }

    pub fn needs_bridge(&self, model: ModelId, supports_native_vision: Option<bool>) -> bool {
        let config = self.inner.lock().unwrap().config.clone();
        if !config.enabled || supports_native_vision == Some(true) {
            return false;
        }
        let policy = config.model_overrides.get(model.as_str()).unwrap_or(VisionModelPolicy::Auto);
        match policy {
            VisionModelPolicy::Native => false,
            VisionModelPolicy::Bridge => true,
            VisionModelPolicy::Auto => supports_native_vision == Some(false),
        }
    }

    pub fn update_target_metadata(&self, model: ModelId, meta: &ModelMetadata) {
        let changed = {
            let mut inner = self.inner.lock().unwrap();
            let prev = inner.metadata.get(&model);
            let same = prev.map(|p| p.to_json() == meta.to_json()).unwrap_or(false);
            if same {
                false
            } else {
                inner.metadata.insert(model, meta.clone());
                inner.metadata_updated_at = Some(iso_from_ms(self.now()));
                true
            }
        };
        if changed {
            self.notify();
        }
    }

    pub fn get_target_metadata(&self, model: ModelId) -> Option<ModelMetadata> {
        self.inner.lock().unwrap().metadata.get(&model).cloned()
    }

    pub fn reset_metrics(&self) {
        {
            let mut inner = self.inner.lock().unwrap();
            for m in VisionModelId::all() {
                inner.stats.insert(m, stats::VisionModelStats::default());
            }
            inner.recent.clear();
            inner.total_calls = 0;
            inner.cache_hits = 0;
            inner.failover_count = 0;
            inner.calls_since_probe = 0;
        }
        if let Some(s) = &self.state {
            s.reset_vision_outcomes();
        }
        self.notify();
    }

    pub fn reset_circuit(&self, model: Option<VisionModelId>) {
        {
            let mut inner = self.inner.lock().unwrap();
            let targets: Vec<VisionModelId> = model.map(|m| vec![m]).unwrap_or_else(|| VisionModelId::all().to_vec());
            for target in targets {
                let st = inner.stats.entry(target).or_default();
                st.consecutive_failures = 0;
                st.cooldown_until = 0;
                st.circuit_opened_once = false;
                st.last_error = None;
            }
        }
        self.notify();
    }

    pub fn clear_cache(&self) {
        self.inner.lock().unwrap().cache.clear();
        self.notify();
    }

    pub fn snapshot(&self) -> VisionSnapshot {
        self.snapshot_at(self.now())
    }

    pub fn snapshot_at(&self, now: i64) -> VisionSnapshot {
        let inner = self.inner.lock().unwrap();
        let config = inner.config.clone();
        let eligible: Vec<VisionModelId> = config
            .models
            .iter()
            .map(|m| m.id())
            .filter(|m| (self.is_available)(*m))
            .collect();
        let pool: Vec<VisionModelId> = if eligible.is_empty() {
            VisionModelId::all().to_vec()
        } else {
            eligible.clone()
        };
        let metrics = stats::compute_metrics(&config, &inner.stats, &pool, now);
        let active_eligible: Vec<VisionModelId> = eligible
            .iter()
            .filter(|m| metrics.get(m).map(|x| x.circuit) != Some(stats::CircuitState::Open))
            .copied()
            .collect();
        let leader_pool: Vec<VisionModelId> = if active_eligible.is_empty() { eligible.clone() } else { active_eligible };
        let leader: Option<VisionModelId> = if leader_pool.is_empty() {
            None
        } else {
            let mut sorted = leader_pool.clone();
            sorted.sort_by(|a, b| {
                if config.strategy == VisionRoutingStrategy::Fastest {
                    let la = metrics.get(a).map(|x| x.effective_latency_ms).unwrap_or(0.0);
                    let lb = metrics.get(b).map(|x| x.effective_latency_ms).unwrap_or(0.0);
                    la.partial_cmp(&lb).unwrap_or(std::cmp::Ordering::Equal)
                } else {
                    let sa = metrics.get(a).map(|x| x.score).unwrap_or(0.0);
                    let sb = metrics.get(b).map(|x| x.score).unwrap_or(0.0);
                    sb.partial_cmp(&sa).unwrap_or(std::cmp::Ordering::Equal)
                }
            });
            sorted.first().copied()
        };

        let mut total_in_flight = 0i64;
        let mut sum_samples = 0i64;
        let mut sum_successes = 0i64;
        let mut sum_failures = 0i64;
        let mut avg_durations: Vec<f64> = Vec::new();
        let mut avg_ttfts: Vec<f64> = Vec::new();

        let empty = stats::VisionModelStats::default();
        let vision_models: Vec<VisionModelSnapshot> = VisionModelId::all()
            .iter()
            .map(|model| {
                let spec = model.adapter();
                let st = inner.stats.get(model).unwrap_or(&empty);
                let calc = metrics.get(model).cloned().unwrap_or(stats::VisionMetrics {
                    reliability: 0.0,
                    speed: 0.0,
                    effective_latency_ms: 0.0,
                    score: 0.0,
                    circuit: stats::CircuitState::Closed,
                });
                total_in_flight += st.in_flight;
                sum_samples += st.samples;
                sum_successes += st.successes;
                sum_failures += st.failures;
                if let Some(v) = st.duration_ewma_ms {
                    avg_durations.push(v);
                }
                if let Some(v) = st.ttft_ewma_ms {
                    avg_ttfts.push(v);
                }
                let durations: Vec<f64> = st.window.iter().filter(|s| s.ok).map(|s| s.duration_ms).collect();
                VisionModelSnapshot {
                    model: model.as_str().to_string(),
                    label: spec.label,
                    endpoint: spec.endpoint,
                    transport_kind: spec.transport,
                    enabled: config.models.iter().any(|m| m.id() == *model),
                    available: (self.is_available)(*model),
                    in_flight: st.in_flight,
                    leader: leader == Some(*model),
                    circuit: calc.circuit.as_str(),
                    cooldown_remaining_ms: if calc.circuit == stats::CircuitState::Open {
                        (st.cooldown_until - now).max(0)
                    } else {
                        0
                    },
                    max_base64_chars: spec.max_base64_chars.map(|v| v as i64),
                    score: calc.score,
                    reliability_score: (calc.reliability * 100.0).round() as i64,
                    speed_score: (calc.speed * 100.0).round() as i64,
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
                    duration_ewma_ms: st.duration_ewma_ms.map(js_round),
                    duration_p50_ms: stats::percentile(&durations, 0.5),
                    duration_p95_ms: stats::percentile(&durations, 0.95),
                    last_measured_at: st.last_measured_at.map(iso_from_ms),
                    last_error: st.last_error.clone(),
                }
            })
            .collect();

        let target_models: Vec<TargetModelVisionSnapshot> = ModelId::all()
            .iter()
            .map(|model| {
                let meta = inner.metadata.get(model);
                let policy = config.model_overrides.get(model.as_str()).unwrap_or(VisionModelPolicy::Auto);
                let supports = resolve_supports_vision(model.as_str(), meta.and_then(|m| m.supports_vision));
                let bridge = {
                    if !config.enabled || supports == Some(true) {
                        false
                    } else {
                        match policy {
                            VisionModelPolicy::Native => false,
                            VisionModelPolicy::Bridge => true,
                            VisionModelPolicy::Auto => supports == Some(false),
                        }
                    }
                };
                TargetModelVisionSnapshot {
                    model: model.as_str().to_string(),
                    context_length: meta.and_then(|m| m.context_length),
                    parameters: meta.and_then(|m| m.parameters.clone()),
                    input_modalities: meta.and_then(|m| m.input_modalities.clone()).unwrap_or_default(),
                    output_modalities: meta.and_then(|m| m.output_modalities.clone()).unwrap_or_default(),
                    supports_vision: supports,
                    policy,
                    effective_mode: if bridge { "bridge" } else { "native" },
                }
            })
            .collect();



        VisionSnapshot {
            config: config.clone(),
            benchmark_running: inner.benchmark_running,
            metadata_updated_at: inner.metadata_updated_at.clone(),
            summary: VisionSummary {
                enabled: config.enabled,
                leader: leader.map(|m| m.as_str().to_string()),
                in_flight: total_in_flight,
                avg_duration_ms: if avg_durations.is_empty() {
                    None
                } else {
                    Some(js_round(avg_durations.iter().sum::<f64>() / avg_durations.len() as f64))
                },
                avg_ttft_ms: if avg_ttfts.is_empty() {
                    None
                } else {
                    Some(js_round(avg_ttfts.iter().sum::<f64>() / avg_ttfts.len() as f64))
                },
                success_rate_pct: if sum_samples > 0 {
                    Some(round1(sum_successes as f64 / sum_samples as f64 * 100.0))
                } else {
                    None
                },
                total_calls: inner.total_calls,
                cache_hits: inner.cache_hits,
                cache_entries: inner.cache.len(),
                failovers: inner.failover_count,
                failures: sum_failures,
            },
            vision_models,
            target_models,
            recent: inner.recent.clone(),
            history: {
                let mut asc: Vec<&VisionRecentEntry> = inner.recent.iter().collect();
                asc.reverse();
                asc.iter()
                    .skip(asc.len().saturating_sub(80))
                    .map(|e| VisionHistoryPoint {
                        at: e.at.clone(),
                        vision_model: e.vision_model.clone(),
                        ok: e.ok,
                        cache_hit: e.cache_hit,
                        ttft_ms: e.ttft_ms,
                        duration_ms: e.duration_ms,
                    })
                    .collect()
            },
        }
    }
}

pub fn js_round(v: f64) -> i64 {
    (v + 0.5).floor() as i64
}

pub fn round1(v: f64) -> f64 {
    ((v * 10.0) + 0.5).floor() / 10.0
}

pub fn parse_iso_ms(s: &str) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(s).ok().map(|dt| dt.timestamp_millis())
}
