//! Orquestrador de modelos — port de `createOrchestrator` em
//! `backend/proxy/orchestrator.ts`, dividido em config, classify, stats,
//! plan e snapshot.

pub mod classify;
pub mod config;
pub mod plan;
pub mod snapshot;
pub mod stats;
pub mod types;

pub use classify::{classify_request_task, RequestTaskClassification};
pub use config::{default_orchestrator_config, default_waiter_routing, validate_orchestrator_config};
pub use types::*;

use crate::dashboard_state::{DashboardState, OrchestratorOutcomeRecord};
use crate::models::ModelId;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

pub struct Inner {
    pub config: OrchestratorConfig,
    pub stats: HashMap<ModelId, stats::ModelStats>,
    pub recent: Vec<OrchestratorRecentEntry>,
    pub sequence: i64,
    pub total_requests: i64,
    pub resolved_requests: i64,
    pub failover_saves: i64,
    pub requests_since_last_probe: i64,
    pub cold_cursor: i64,
}

pub struct Orchestrator {
    pub inner: Mutex<Inner>,
    pub state: Option<Arc<DashboardState>>,
    pub now: Arc<dyn Fn() -> i64 + Send + Sync>,
}

fn js_round(v: f64) -> i64 {
    (v + 0.5).floor() as i64
}

pub fn iso_from_ms(ms: i64) -> String {
    chrono::DateTime::from_timestamp_millis(ms)
        .map(|dt| dt.format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string())
        .unwrap_or_else(|| "1970-01-01T00:00:00.000Z".to_string())
}

pub fn parse_iso_ms(s: &str) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(s).ok().map(|dt| dt.timestamp_millis())
}

impl Orchestrator {
    pub fn new(
        state: Option<Arc<DashboardState>>,
        initial_config: Option<&Value>,
        now: Arc<dyn Fn() -> i64 + Send + Sync>,
    ) -> Result<Arc<Self>, String> {
        let mut config = default_orchestrator_config();
        if let Some(patch) = initial_config {
            config = validate_orchestrator_config(patch, &config)?;
        }
        if let Some(s) = &state {
            if let Some(saved) = s.orchestrator_config() {
                if let Ok(validated) = validate_orchestrator_config(&saved, &config) {
                    config = validated;
                }
            }
        }
        let orchestrator = Arc::new(Orchestrator {
            inner: Mutex::new(Inner {
                config,
                stats: ModelId::all().into_iter().map(|m| (m, stats::ModelStats::default())).collect(),
                recent: Vec::new(),
                sequence: 0,
                total_requests: 0,
                resolved_requests: 0,
                failover_saves: 0,
                requests_since_last_probe: 0,
                cold_cursor: 0,
            }),
            state,
            now,
        });
        if let Some(s) = &orchestrator.state {
            let rows = s.orchestrator_outcomes(300);
            orchestrator.hydrate(&rows);
        }
        Ok(orchestrator)
    }

    pub fn with_defaults(state: Option<Arc<DashboardState>>) -> Result<Arc<Self>, String> {
        Self::new(state, None, Arc::new(|| chrono::Utc::now().timestamp_millis()))
    }

    pub fn now(&self) -> i64 {
        (self.now)()
    }

    fn hydrate(&self, rows: &[crate::dashboard_state::OrchestratorOutcomeRow]) {
        let mut inner = self.inner.lock().unwrap();
        for row in rows.iter().rev() {
            let Some(model) = ModelId::from_id(&row.model) else { continue };
            let at_ms = parse_iso_ms(&row.at).unwrap_or_else(|| self.now());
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
                    failure_kind: row.failure_kind.clone(),
                    ttft_ms: row.ttft_ms.map(|v| v as f64),
                    duration_ms: row.duration_ms as f64,
                    tokens_per_sec: row.tokens_per_sec,
                    was_half_open,
                },
            );
        }
        inner.recent = rows
            .iter()
            .take(100)
            .map(|row| OrchestratorRecentEntry {
                id: row.id,
                at: row.at.clone(),
                model: row.model.clone(),
                account: row.account.clone(),
                transport: row.transport.clone(),
                source: row.source.clone(),
                decision_reason: row.decision_reason.clone(),
                task_kind: row.task_kind.clone(),
                ok: row.ok == 1,
                timed_out: row.timed_out == 1,
                failure_kind: row.failure_kind.clone(),
                ttft_ms: row.ttft_ms,
                duration_ms: row.duration_ms,
                output_tokens: row.output_tokens,
                tokens_per_sec: row.tokens_per_sec,
                failover_from: row.failover_from.clone(),
            })
            .collect();
        inner.sequence = rows.first().map(|r| r.id).unwrap_or(0);
    }

    pub fn get_config(&self) -> OrchestratorConfig {
        self.inner.lock().unwrap().config.clone()
    }

    pub fn configure(&self, patch: &Value) -> Result<OrchestratorConfig, String> {
        let new_config = {
            let inner = self.inner.lock().unwrap();
            validate_orchestrator_config(patch, &inner.config)?
        };
        {
            let mut inner = self.inner.lock().unwrap();
            inner.config = new_config.clone();
        }
        if let Some(s) = &self.state {
            let value = serde_json::to_value(&new_config).unwrap_or(Value::Null);
            s.save_orchestrator_config(&value);
        }
        Ok(new_config)
    }

    pub fn record_outcome(&self, input: &OrchestratorOutcomeRecord) {
        self.record_outcome_at(input, self.now());
    }

    pub fn record_outcome_at(&self, input: &OrchestratorOutcomeRecord, now: i64) {
        let at_iso = input.at.clone().unwrap_or_else(|| iso_from_ms(now));
        let timed_out = input.timed_out.unwrap_or(false);
        {
            let mut inner = self.inner.lock().unwrap();
            if let Some(model) = ModelId::from_id(&input.model) {
                let was_half_open = {
                    let st = inner.stats.entry(model).or_default();
                    stats::circuit_state(st, now) == stats::CircuitState::HalfOpen
                };
                let config = inner.config.clone();
                let st = inner.stats.entry(model).or_default();
                stats::apply_sample(
                    st,
                    &config,
                    now,
                    &stats::SampleEntry {
                        ok: input.ok,
                        timed_out,
                        failure_kind: input.failure_kind.clone(),
                        ttft_ms: input.ttft_ms,
                        duration_ms: input.duration_ms,
                        tokens_per_sec: input.tokens_per_sec,
                        was_half_open,
                    },
                );
            }
            inner.sequence += 1;
            let entry = OrchestratorRecentEntry {
                id: inner.sequence,
                at: at_iso,
                model: input.model.clone(),
                account: input.account.clone(),
                transport: input.transport.clone(),
                source: input.source.clone(),
                decision_reason: input.decision_reason.clone(),
                task_kind: input.task_kind.clone(),
                ok: input.ok,
                timed_out,
                failure_kind: input.failure_kind.clone(),
                ttft_ms: input.ttft_ms.map(|v| js_round(v).max(0)),
                duration_ms: js_round(input.duration_ms).max(0),
                output_tokens: js_round(input.output_tokens.unwrap_or(0.0)).max(0),
                tokens_per_sec: input.tokens_per_sec,
                failover_from: input.failover_from.clone(),
            };
            inner.recent.insert(0, entry);
            inner.recent.truncate(100);
        }
        if let Some(s) = &self.state {
            s.record_orchestrator_outcome(input);
        }
    }

    pub fn record_request_resolution(&self, ok: bool, failover_used: bool) {
        let mut inner = self.inner.lock().unwrap();
        inner.total_requests += 1;
        if ok {
            inner.resolved_requests += 1;
            if failover_used {
                inner.failover_saves += 1;
            }
        }
    }

    pub fn reset_metrics(&self) {
        {
            let mut inner = self.inner.lock().unwrap();
            for m in ModelId::all() {
                inner.stats.insert(m, stats::ModelStats::default());
            }
            inner.recent.clear();
            inner.total_requests = 0;
            inner.resolved_requests = 0;
            inner.failover_saves = 0;
            inner.requests_since_last_probe = 0;
            inner.cold_cursor = 0;
        }
        if let Some(s) = &self.state {
            s.reset_orchestrator_outcomes();
        }
    }

    pub fn reset_circuit(&self, model: Option<ModelId>) {
        let mut inner = self.inner.lock().unwrap();
        let targets: Vec<ModelId> = model.map(|m| vec![m]).unwrap_or_else(|| ModelId::all().to_vec());
        for target in targets {
            let st = inner.stats.entry(target).or_default();
            st.consecutive_failures = 0;
            st.cooldown_until = 0;
            st.circuit_opened_once = false;
        }
    }

    #[allow(dead_code)]
    fn _json_unused(_: Value) {
        let _ = json!(null);
    }
}
