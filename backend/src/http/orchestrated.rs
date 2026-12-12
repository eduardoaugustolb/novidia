//! Tentativas orquestradas e benchmark — port de `runOrchestratedAttempt`/
//! `runBenchmark` de `backend/http.ts`.

use super::proxy::{is_client_rejection, ProxyCore, TimingEntry};
use crate::models::ModelId;
use crate::proxy::errors::{classify, OrchestratorTimeoutError, TimeoutPhase, UpstreamError};
use crate::proxy::generation::{FailureInfo, GenReset, GenSink, RunMetrics, RunOptions};
use crate::proxy::orchestrator::{DecisionReason, WaiterTaskKind};
use crate::proxy::protocol::Completion;
use crate::proxy::signal::AbortSignal;
use crate::proxy::types::TimingBreakdown;
use serde::Serialize;
use serde_json::json;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

pub struct AttemptMeta {
    pub policy: Option<HashMap<crate::proxy::errors::FailureKind, crate::proxy::generation::PolicyOverride>>,
    pub max_account_switches: Option<i64>,
    pub source: &'static str,
    pub decision_reason: DecisionReason,
    pub task_kind: Option<WaiterTaskKind>,
    pub failover_from: Option<ModelId>,
}

#[derive(Debug, Clone, Serialize)]
pub struct BenchmarkResultRow {
    pub model: ModelId,
    pub round: i64,
    pub ok: bool,
    pub timed_out: bool,
    pub ttft_ms: Option<i64>,
    pub duration_ms: i64,
    pub tokens_per_sec: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timing: Option<TimingBreakdown>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

pub async fn run_orchestrated_attempt(
    proxy: &Arc<ProxyCore>,
    model: ModelId,
    payload: serde_json::Value,
    outer_signal: &AbortSignal,
    meta: &AttemptMeta,
    sink: Option<GenSink>,
    reset: Option<GenReset>,
) -> Result<(Completion, RunMetrics), UpstreamError> {
    let orch_config = proxy.orchestrator.get_config();
    let attempt_controller = AbortSignal::new();
    let attempt_signal = AbortSignal::any(&[outer_signal.clone(), attempt_controller.clone()]);
    let attempt_started = now_ms();
    let timed_out_error: Arc<Mutex<Option<UpstreamError>>> = Arc::new(Mutex::new(None));

    let timer_handle: Arc<Mutex<Option<tokio::task::JoinHandle<()>>>> = Arc::new(Mutex::new(None));
    let arm_timer = {
        let timer_handle = timer_handle.clone();
        let timed_out_error = timed_out_error.clone();
        let attempt_controller = attempt_controller.clone();
        move |ms: i64, phase: TimeoutPhase| {
            if let Some(handle) = timer_handle.lock().unwrap().take() {
                handle.abort();
            }
            let timed_out_error = timed_out_error.clone();
            let attempt_controller = attempt_controller.clone();
            let handle = tokio::spawn(async move {
                tokio::time::sleep(std::time::Duration::from_millis(ms.max(0) as u64)).await;
                let err = OrchestratorTimeoutError::new(ms, phase).into_upstream();
                *timed_out_error.lock().unwrap() = Some(err.clone());
                attempt_controller.abort_with(Some(err));
            });
            *timer_handle.lock().unwrap() = Some(handle);
        }
    };
    arm_timer(orch_config.response_timeout_ms, TimeoutPhase::FirstByte);

    let lease_result = proxy.gate.enter(crate::models::AnyModel::Playground(model), &attempt_signal).await;
    let lease = match lease_result {
        Ok(lease) => lease,
        Err(e) => {
            if let Some(handle) = timer_handle.lock().unwrap().take() {
                handle.abort();
            }
            let actual = timed_out_error.lock().unwrap().clone();
            let error = actual.unwrap_or_else(|| gate_error_to_upstream(e));
            if outer_signal.aborted() {
                return Err(UpstreamError::new(499, "O cliente cancelou a requisição.".to_string()));
            }
            record_orchestrator_failure(proxy, model, meta, &error, None, None, now_ms() - attempt_started, None, None);
            return Err(error);
        }
    };
    let lease_index = lease.index();
    let queue_ms = now_ms() - attempt_started;
    let captured_metrics: Arc<Mutex<Option<RunMetrics>>> = Arc::new(Mutex::new(None));
    let captured_failure_timing: Arc<Mutex<Option<TimingBreakdown>>> = Arc::new(Mutex::new(None));
    let arm_first = arm_timer.clone();
    let stall_ms_value = orch_config.stall_timeout_ms;
    let on_first = {
        let arm = arm_first.clone();
        Arc::new(move |_ttft: i64| {
            arm(stall_ms_value, TimeoutPhase::Stall);
        })
    };
    let on_event = {
        let arm = arm_timer.clone();
        Arc::new(move || {
            arm(stall_ms_value, TimeoutPhase::Stall);
        })
    };
    let captured2 = captured_metrics.clone();
    let captured_failure2 = captured_failure_timing.clone();
    let run_options = RunOptions {
        policy: meta.policy.clone(),
        max_account_switches: meta.max_account_switches.or(Some(2)),
        queue_ms: Some(queue_ms),
        skip_telemetry: false,
        skip_live_chat: false,
        on_first_event: Some(on_first),
        on_event: Some(on_event),
        on_complete: Some(Arc::new(move |m: RunMetrics| {
            *captured2.lock().unwrap() = Some(m);
        })),
        on_failure: Some(Arc::new(move |info: FailureInfo| {
            *captured_failure2.lock().unwrap() = Some(info.timing.clone());
        })),
    };
    let run_signal = AbortSignal::any(&[attempt_signal.clone(), proxy.account_stop_signal(lease_index)]);
    let run_result = crate::proxy::generation::run_generation(
        &proxy.runner_deps,
        std::sync::Arc::new(lease),
        crate::models::AnyModel::Playground(model),
        payload,
        run_signal,
        sink,
        reset,
        &run_options,
    )
    .await;
    if let Some(handle) = timer_handle.lock().unwrap().take() {
        handle.abort();
    }
    let timed_out = timed_out_error.lock().unwrap().clone();
    match run_result {
        Ok(completion) => {
            if outer_signal.aborted() {
                return Err(UpstreamError::new(499, "O cliente cancelou a requisição.".to_string()));
            }
            if let Some(timeout_error) = timed_out {
                record_orchestrator_failure(
                    proxy,
                    model,
                    meta,
                    &timeout_error,
                    Some(lease_index),
                    None,
                    now_ms() - attempt_started,
                    captured_failure_timing.lock().unwrap().clone(),
                    None,
                );
                return Err(timeout_error);
            }
            let account = proxy.account_id(lease_index);
            let transport_kind = if proxy.sources.lock().unwrap()[lease_index].is_nvidia_api() {
                crate::proxy::generation::TransportKind::NvidiaApi
            } else {
                crate::proxy::generation::TransportKind::Playground
            };
            let duration_ms = captured_metrics
                .lock()
                .unwrap()
                .as_ref()
                .map(|m| m.duration_ms)
                .unwrap_or_else(|| now_ms() - attempt_started);
            let metrics = captured_metrics.lock().unwrap().clone().unwrap_or(RunMetrics {
                model: crate::models::AnyModel::Playground(model),
                account: account.clone(),
                transport: transport_kind,
                ttft_ms: None,
                duration_ms,
                output_tokens: 0,
                tokens_per_sec: None,
                timing: TimingBreakdown::default(),
            });
            proxy.orchestrator.record_outcome(&crate::dashboard_state::OrchestratorOutcomeRecord {
                at: None,
                model: model.as_str().to_string(),
                account: Some(account.clone()),
                transport: Some(transport_kind.as_str().to_string()),
                source: meta.source.to_string(),
                decision_reason: Some(meta.decision_reason.as_str().to_string()),
                task_kind: meta.task_kind.map(|t| t.as_str().to_string()),
                ok: true,
                timed_out: Some(false),
                failure_kind: None,
                ttft_ms: metrics.ttft_ms.map(|v| v as f64),
                duration_ms: metrics.duration_ms as f64,
                output_tokens: Some(metrics.output_tokens as f64),
                tokens_per_sec: metrics.tokens_per_sec,
                failover_from: meta.failover_from.map(|m| m.as_str().to_string()),
            });
            proxy.record_timing(&TimingEntry {
                source: meta.source,
                model: crate::models::AnyModel::Playground(model),
                account: Some(account.clone()),
                transport_str: transport_kind.as_str(),
                ok: true,
                failure_kind: None,
                duration_ms: metrics.duration_ms,
                output_tokens: metrics.output_tokens,
                tokens_per_sec: metrics.tokens_per_sec,
                timing: Some(metrics.timing.clone()),
            });
            if let Some(hub) = proxy.backend_hub() {
                hub.schedule_snapshot_push();
            }
            Ok((completion, metrics))
        }
        Err(error) => {
            if outer_signal.aborted() {
                return Err(UpstreamError::new(499, "O cliente cancelou a requisição.".to_string()));
            }
            let actual = timed_out.unwrap_or(error);
            record_orchestrator_failure(
                proxy,
                model,
                meta,
                &actual,
                Some(lease_index),
                None,
                now_ms() - attempt_started,
                captured_failure_timing.lock().unwrap().clone(),
                None,
            );
            Err(actual)
        }
    }
}

fn gate_error_to_upstream(error: crate::proxy::gate::GateEnterError) -> UpstreamError {
    match error {
        crate::proxy::gate::GateEnterError::Upstream(u) => u,
        crate::proxy::gate::GateEnterError::Busy(b) => UpstreamError::new(502, b.message().to_string())
            .with_header("retry-after", b.retry_after_secs.to_string()),
    }
}

#[allow(clippy::too_many_arguments)]
fn record_orchestrator_failure(
    proxy: &Arc<ProxyCore>,
    model: ModelId,
    meta: &AttemptMeta,
    actual: &UpstreamError,
    lease_index: Option<usize>,
    _unused_account: Option<String>,
    duration_ms: i64,
    failure_timing: Option<TimingBreakdown>,
    _unused2: Option<()>,
) {
    if is_client_rejection(actual) {
        return;
    }
    if actual.is_model_circuit_error() && failure_timing.is_none() {
        return;
    }
    let failure = classify(actual);
    let account = lease_index.map(|i| proxy.account_id(i));
    let transport_kind = lease_index.map(|i| {
        if proxy.sources.lock().unwrap()[i].is_nvidia_api() {
            crate::proxy::generation::TransportKind::NvidiaApi
        } else {
            crate::proxy::generation::TransportKind::Playground
        }
    });
    proxy.orchestrator.record_outcome(&crate::dashboard_state::OrchestratorOutcomeRecord {
        at: None,
        model: model.as_str().to_string(),
        account: account.clone(),
        transport: transport_kind.map(|t| t.as_str().to_string()),
        source: meta.source.to_string(),
        decision_reason: Some(meta.decision_reason.as_str().to_string()),
        task_kind: meta.task_kind.map(|t| t.as_str().to_string()),
        ok: false,
        timed_out: Some(actual.failure_hint_is_stall() || failure == crate::proxy::errors::FailureKind::Stall),
        failure_kind: Some(failure.as_str().to_string()),
        ttft_ms: None,
        duration_ms: duration_ms as f64,
        output_tokens: None,
        tokens_per_sec: None,
        failover_from: meta.failover_from.map(|m| m.as_str().to_string()),
    });
    if let Some(transport) = transport_kind {
        proxy.record_timing(&TimingEntry {
            source: meta.source,
            model: crate::models::AnyModel::Playground(model),
            account,
            transport_str: transport.as_str(),
            ok: false,
            failure_kind: Some(failure.as_str().to_string()),
            duration_ms,
            output_tokens: 0,
            tokens_per_sec: None,
            timing: failure_timing,
        });
    }
    if let Some(hub) = proxy.backend_hub() {
        hub.schedule_snapshot_push();
    }
}

pub async fn run_benchmark(
    proxy: &Arc<ProxyCore>,
    requested: Vec<ModelId>,
    rounds: i64,
) -> Result<Vec<BenchmarkResultRow>, UpstreamError> {
    if *proxy.benchmark_running.lock().unwrap() {
        return Err(UpstreamError::new(409, "Já existe um benchmark em andamento.".to_string()));
    }
    let available = proxy.available_models_list();
    let config = proxy.orchestrator.get_config();
    let targets: Vec<ModelId> = (if requested.is_empty() { config.models.clone() } else { requested })
        .into_iter()
        .filter(|m| available.contains(m))
        .collect();
    if targets.is_empty() {
        return Err(UpstreamError::new(503, "Nenhum modelo disponível para executar o benchmark.".to_string()));
    }
    *proxy.benchmark_running.lock().unwrap() = true;
    let mut results: Vec<BenchmarkResultRow> = Vec::new();
    let outcome = async {
        for round in 1..=rounds {
            for model in &targets {
                let base = json!({
                    "model": model.as_str(),
                    "messages": [{"role": "user", "content": format!("Responda apenas OK. [bench-{round}-{}]", now_ms())}],
                    "max_tokens": 16,
                    "temperature": 0,
                    "stream": true
                });
                let payload = proxy.prepare_model_payload(&base, *model)?;
                let meta = AttemptMeta {
                    policy: Some(super::proxy::fast_failover_policy()),
                    max_account_switches: None,
                    source: "benchmark",
                    decision_reason: DecisionReason::Benchmark,
                    task_kind: None,
                    failover_from: None,
                };
                match run_orchestrated_attempt(proxy, *model, payload, &proxy.admin_signal, &meta, None, None).await {
                    Ok((_completion, metrics)) => {
                        results.push(BenchmarkResultRow {
                            model: *model,
                            round,
                            ok: true,
                            timed_out: false,
                            ttft_ms: metrics.ttft_ms,
                            duration_ms: metrics.duration_ms,
                            tokens_per_sec: metrics.tokens_per_sec,
                            timing: Some(metrics.timing.clone()),
                            error: None,
                        });
                    }
                    Err(error) => {
                        let message = error.message().split('\n').next().unwrap_or("").to_string();
                        results.push(BenchmarkResultRow {
                            model: *model,
                            round,
                            ok: false,
                            timed_out: error.failure_hint_is_stall(),
                            ttft_ms: None,
                            duration_ms: 0,
                            tokens_per_sec: None,
                            timing: None,
                            error: Some(message),
                        });
                        if proxy.admin_signal.aborted() {
                            break;
                        }
                    }
                }
            }
            if proxy.admin_signal.aborted() {
                break;
            }
        }
        Ok::<(), UpstreamError>(())
    }
    .await;
    *proxy.benchmark_running.lock().unwrap() = false;
    outcome?;
    Ok(results)
}

pub fn _unused(_: &dyn std::any::Any) {
    let _ = json!(null);
}
