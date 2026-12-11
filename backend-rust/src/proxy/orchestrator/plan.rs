//! Plano de roteamento — port de `plan()` em `backend/proxy/orchestrator.ts`.

use super::classify::classify_request_task;
use super::stats::{bench_info, compute_metrics, CircuitState};
use super::types::*;
use super::Orchestrator;
use crate::models::ModelId;

impl Orchestrator {
    pub fn plan(
        &self,
        available_models: &[ModelId],
        has_slot: &dyn Fn(ModelId) -> bool,
        now: i64,
        context: Option<&PlanContext>,
    ) -> Result<OrchestratorPlan, String> {
        let mut inner = self.inner.lock().unwrap();
        let config = inner.config.clone();
        let eligible: Vec<ModelId> = config
            .models
            .iter()
            .filter(|m| available_models.contains(m))
            .copied()
            .collect();
        if eligible.is_empty() {
            return Err(
                "Nenhum modelo habilitado para o orquestrador está disponível nas conexões ativas.".to_string(),
            );
        }
        let metrics = compute_metrics(&config, &inner.stats, &eligible, now);
        let mut active_pool: Vec<ModelId> = Vec::new();
        let mut open_pool: Vec<ModelId> = Vec::new();
        for model in &eligible {
            if metrics.get(model).map(|m| m.circuit) == Some(CircuitState::Open) {
                open_pool.push(*model);
            } else {
                active_pool.push(*model);
            }
        }
        let score_of = |m: &ModelId| metrics.get(m).map(|x| x.score).unwrap_or(0.0);
        let rank_score = |list: &[ModelId]| -> Vec<ModelId> {
            let mut v = list.to_vec();
            v.sort_by(|a, b| {
                let sa = score_of(a) + if has_slot(*a) { 8.0 } else { 0.0 };
                let sb = score_of(b) + if has_slot(*b) { 8.0 } else { 0.0 };
                sb.partial_cmp(&sa).unwrap_or(std::cmp::Ordering::Equal)
            });
            v
        };
        let cooldowns: std::collections::HashMap<ModelId, i64> =
            inner.stats.iter().map(|(m, s)| (*m, s.cooldown_until)).collect();
        let sort_open_by_cooldown = |list: &[ModelId]| -> Vec<ModelId> {
            let mut v = list.to_vec();
            v.sort_by(|a, b| {
                let ca = cooldowns.get(a).copied().unwrap_or(0);
                let cb = cooldowns.get(b).copied().unwrap_or(0);
                ca.cmp(&cb).then(score_of(b).partial_cmp(&score_of(a)).unwrap_or(std::cmp::Ordering::Equal))
            });
            v
        };

        let has_task_context = context.map(|c| c.task.is_some() || c.body.is_some()).unwrap_or(false);
        if config.waiter_enabled && has_task_context {
            let context = context.unwrap();
            let classification = match context.task {
                Some(task) => super::classify::RequestTaskClassification {
                    task,
                    reason: context.reason.clone().unwrap_or_else(|| "explicit".to_string()),
                    has_images: context.has_images.unwrap_or(false),
                },
                None => classify_request_task(
                    context.body.as_ref().unwrap_or(&serde_json::Value::Null),
                    &context.headers,
                    config.extreme_context_chars,
                    config.auto_escalate_on_error,
                ),
            };

            let mut tier_configured: Vec<ModelId> = config.waiter_routing.tier(classification.task).clone();
            let vision_preferred = ModelId::Minimax;
            let prefer_vision = classification.task == WaiterTaskKind::Planning
                && classification.has_images
                && eligible.contains(&vision_preferred);
            if prefer_vision {
                match tier_configured.iter().position(|m| *m == vision_preferred) {
                    Some(idx) if idx > 0 => {
                        tier_configured.remove(idx);
                        tier_configured.insert(0, vision_preferred);
                    }
                    Some(_) => {}
                    None => tier_configured.insert(0, vision_preferred),
                }
            }

            let mut tier_eligible: Vec<ModelId> = Vec::new();
            for model in &tier_configured {
                if eligible.contains(model) && !tier_eligible.contains(model) {
                    tier_eligible.push(*model);
                }
            }
            let mut fallback_basis: Vec<ModelId> = Vec::new();
            for model in [
                config.waiter_routing.planning.clone(),
                config.waiter_routing.coding.clone(),
                config.waiter_routing.extreme.clone(),
                eligible.clone(),
            ]
            .into_iter()
            .flatten()
            {
                if eligible.contains(&model) && !tier_eligible.contains(&model) && !fallback_basis.contains(&model) {
                    fallback_basis.push(model);
                }
            }

            let tier_active: Vec<ModelId> = tier_eligible
                .iter()
                .filter(|m| metrics.get(m).map(|x| x.circuit) != Some(CircuitState::Open))
                .copied()
                .collect();
            let tier_open: Vec<ModelId> = tier_eligible
                .iter()
                .filter(|m| metrics.get(m).map(|x| x.circuit) == Some(CircuitState::Open))
                .copied()
                .collect();
            let other_active: Vec<ModelId> = fallback_basis
                .iter()
                .filter(|m| metrics.get(m).map(|x| x.circuit) != Some(CircuitState::Open))
                .copied()
                .collect();
            let other_open: Vec<ModelId> = fallback_basis
                .iter()
                .filter(|m| metrics.get(m).map(|x| x.circuit) == Some(CircuitState::Open))
                .copied()
                .collect();

            let rank_tier_active = |list: &[ModelId]| -> Vec<ModelId> {
                if prefer_vision && list.contains(&vision_preferred) {
                    let rest: Vec<ModelId> = list.iter().filter(|m| **m != vision_preferred).copied().collect();
                    let mut out = vec![vision_preferred];
                    out.extend(rank_score(&rest));
                    out
                } else {
                    rank_score(list)
                }
            };
            let ranked_tier_active = rank_tier_active(&tier_active);
            let ranked_other_active = rank_score(&other_active);
            let ranked_tier_open = sort_open_by_cooldown(&tier_open);
            let ranked_other_open = sort_open_by_cooldown(&other_open);

            let (primary, primary_reason): (ModelId, DecisionReason) = if !ranked_tier_active.is_empty() {
                let mut probe_candidates: Vec<(ModelId, super::stats::BenchInfo)> = ranked_tier_active
                    .iter()
                    .map(|m| {
                        let st = inner.stats.get(m).cloned().unwrap_or_default();
                        (*m, bench_info(&st, &config, now))
                    })
                    .filter(|(_, info)| {
                        info.needs_bench
                            && (info.reason == Some("recovery") || ranked_tier_active.len() > 1)
                    })
                    .collect();
                if config.explore_every > 0
                    && inner.requests_since_last_probe >= config.explore_every
                    && !probe_candidates.is_empty()
                {
                    let rank_reason = |r: Option<&str>| match r {
                        Some("recovery") => 0,
                        Some("cold") => 1,
                        _ => 2,
                    };
                    probe_candidates.sort_by(|a, b| {
                        let la = inner.stats.get(&a.0).and_then(|s| s.last_measured_at).unwrap_or(0);
                        let lb = inner.stats.get(&b.0).and_then(|s| s.last_measured_at).unwrap_or(0);
                        rank_reason(a.1.reason)
                            .cmp(&rank_reason(b.1.reason))
                            .then((if has_slot(b.0) { 1 } else { 0 }).cmp(&(if has_slot(a.0) { 1 } else { 0 })))
                            .then(la.cmp(&lb))
                    });
                    let picked = probe_candidates[0].0;
                    let reason = if probe_candidates[0].1.reason == Some("recovery") {
                        DecisionReason::Recovery
                    } else {
                        DecisionReason::Benchmark
                    };
                    inner.requests_since_last_probe = 0;
                    (picked, reason)
                } else {
                    let picked = ranked_tier_active[0];
                    inner.requests_since_last_probe += 1;
                    (picked, DecisionReason::Waiter)
                }
            } else if !ranked_other_active.is_empty() {
                let picked = ranked_other_active[0];
                let reason = if !tier_eligible.is_empty() {
                    DecisionReason::Failover
                } else {
                    DecisionReason::Waiter
                };
                inner.requests_since_last_probe += 1;
                (picked, reason)
            } else {
                let all_open: Vec<ModelId> = [ranked_tier_open.clone(), ranked_other_open.clone()].concat();
                (all_open[0], DecisionReason::FallbackOpen)
            };

            let rest_tier_active: Vec<ModelId> =
                ranked_tier_active.iter().filter(|m| **m != primary).copied().collect();
            let rest_other_active: Vec<ModelId> =
                ranked_other_active.iter().filter(|m| **m != primary).copied().collect();
            let rest_tier_open: Vec<ModelId> =
                ranked_tier_open.iter().filter(|m| **m != primary).copied().collect();
            let rest_other_open: Vec<ModelId> =
                ranked_other_open.iter().filter(|m| **m != primary).copied().collect();

            let mut ordered: Vec<OrchestratorCandidate> = vec![OrchestratorCandidate {
                model: primary,
                reason: primary_reason,
                score: score_of(&primary),
                circuit: metrics.get(&primary).map(|m| m.circuit.as_str()).unwrap_or("closed"),
            }];
            for m in rest_tier_active.iter().chain(rest_other_active.iter()) {
                ordered.push(OrchestratorCandidate {
                    model: *m,
                    reason: DecisionReason::Failover,
                    score: score_of(m),
                    circuit: metrics.get(m).map(|x| x.circuit.as_str()).unwrap_or("closed"),
                });
            }
            for m in rest_tier_open.iter().chain(rest_other_open.iter()) {
                ordered.push(OrchestratorCandidate {
                    model: *m,
                    reason: DecisionReason::FallbackOpen,
                    score: score_of(m),
                    circuit: metrics.get(m).map(|x| x.circuit.as_str()).unwrap_or("closed"),
                });
            }
            ordered.truncate(config.max_failovers.max(0) as usize);
            return Ok(OrchestratorPlan {
                primary,
                reason: primary_reason,
                candidates: ordered,
                task: Some(classification.task),
                task_reason: Some(classification.reason),
                has_images: Some(classification.has_images),
            });
        }

        let (primary, primary_reason): (ModelId, DecisionReason) = if active_pool.is_empty() {
            let sorted_open = sort_open_by_cooldown(&open_pool);
            (sorted_open[0], DecisionReason::FallbackOpen)
        } else {
            let cold_unmeasured: Vec<ModelId> = active_pool
                .iter()
                .filter(|m| inner.stats.get(m).map(|s| s.samples).unwrap_or(0) == 0)
                .copied()
                .collect();
            if !cold_unmeasured.is_empty() {
                let slotted_cold: Vec<ModelId> =
                    cold_unmeasured.iter().filter(|m| has_slot(**m)).copied().collect();
                let pool = if slotted_cold.is_empty() { cold_unmeasured } else { slotted_cold };
                let picked = pool[(inner.cold_cursor % pool.len() as i64) as usize];
                inner.cold_cursor += 1;
                inner.requests_since_last_probe = 0;
                (picked, DecisionReason::Benchmark)
            } else {
                let mut probe_candidates: Vec<(ModelId, super::stats::BenchInfo)> = active_pool
                    .iter()
                    .map(|m| {
                        let st = inner.stats.get(m).cloned().unwrap_or_default();
                        (*m, bench_info(&st, &config, now))
                    })
                    .filter(|(_, info)| info.needs_bench)
                    .collect();
                if config.explore_every > 0
                    && inner.requests_since_last_probe >= config.explore_every
                    && !probe_candidates.is_empty()
                {
                    let rank_reason = |r: Option<&str>| match r {
                        Some("recovery") => 0,
                        Some("cold") => 1,
                        _ => 2,
                    };
                    probe_candidates.sort_by(|a, b| {
                        let la = inner.stats.get(&a.0).and_then(|s| s.last_measured_at).unwrap_or(0);
                        let lb = inner.stats.get(&b.0).and_then(|s| s.last_measured_at).unwrap_or(0);
                        rank_reason(a.1.reason)
                            .cmp(&rank_reason(b.1.reason))
                            .then((if has_slot(b.0) { 1 } else { 0 }).cmp(&(if has_slot(a.0) { 1 } else { 0 })))
                            .then(la.cmp(&lb))
                    });
                    let picked = probe_candidates[0].0;
                    let reason = if probe_candidates[0].1.reason == Some("recovery") {
                        DecisionReason::Recovery
                    } else {
                        DecisionReason::Benchmark
                    };
                    inner.requests_since_last_probe = 0;
                    (picked, reason)
                } else {
                    let picked = rank_score(&active_pool)[0];
                    inner.requests_since_last_probe += 1;
                    (picked, DecisionReason::Strategy(config.strategy))
                }
            }
        };

        let rest_active_pool: Vec<ModelId> = active_pool.iter().filter(|m| **m != primary).copied().collect();
        let rest_open_pool: Vec<ModelId> = open_pool.iter().filter(|m| **m != primary).copied().collect();
        let rest_active = rank_score(&rest_active_pool);
        let rest_open = sort_open_by_cooldown(&rest_open_pool);
        let mut ordered: Vec<OrchestratorCandidate> = vec![OrchestratorCandidate {
            model: primary,
            reason: primary_reason,
            score: score_of(&primary),
            circuit: metrics.get(&primary).map(|m| m.circuit.as_str()).unwrap_or("closed"),
        }];
        for m in &rest_active {
            ordered.push(OrchestratorCandidate {
                model: *m,
                reason: DecisionReason::Failover,
                score: score_of(m),
                circuit: metrics.get(m).map(|x| x.circuit.as_str()).unwrap_or("closed"),
            });
        }
        for m in &rest_open {
            ordered.push(OrchestratorCandidate {
                model: *m,
                reason: DecisionReason::FallbackOpen,
                score: score_of(m),
                circuit: metrics.get(m).map(|x| x.circuit.as_str()).unwrap_or("closed"),
            });
        }
        ordered.truncate(config.max_failovers.max(0) as usize);
        Ok(OrchestratorPlan {
            primary,
            reason: primary_reason,
            candidates: ordered,
            task: None,
            task_reason: None,
            has_images: None,
        })
    }
}
