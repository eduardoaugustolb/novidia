//! Runner de gerações com retries, troca de conta e telemetria — port de
//! `backend/proxy/generation.ts` (`createRunner`).

use crate::dashboard_state::{DashboardState, TelemetryItemInput};
use crate::models::AnyModel;
use crate::proxy::config::GLM_DEFAULT_MIN_OUTPUT_TOKENS;
use crate::proxy::context::estimate_messages_tokens;
use crate::proxy::errors::{
    classify, failure_defaults, is_client_validation_message, retry_delay_ms, FailureKind, FailurePolicy,
    OrchestratorTimeoutError, OutputBudgetError, UpstreamError,
};
use crate::proxy::gate::{CircuitPhase, Gate, GateLease};
use crate::proxy::live_chats::{FinishDetails, LiveChatStatus, LiveChatStore, StartInput};
use crate::proxy::protocol::Completion;
use crate::proxy::signal::{abort_error, sleep_ms, AbortSignal};
use crate::proxy::types::{Step, TimingBreakdown, TimingPageMode};
use crate::resources::parsers::round1;
use crate::telemetry::{
    analyze_request, classify_name, estimate_tokens_str, scale_to_measured, ItemKind, NamedItem, NamedKind,
};
use async_trait::async_trait;
use futures::Stream;
use serde_json::{Map, Value};
use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};

pub type StepStream = Pin<Box<dyn Stream<Item = Result<Step, UpstreamError>> + Send>>;
pub type GenSink = Arc<dyn Fn(Value) -> bool + Send + Sync>;
pub type GenReset = Arc<dyn Fn() + Send + Sync>;
pub type UpstreamFut = Pin<Box<dyn Future<Output = Result<StepStream, UpstreamError>> + Send>>;
pub type LogFn = Arc<dyn Fn(&str, &str, &str, AnyModel) + Send + Sync>;

#[derive(Debug, Clone, PartialEq)]
pub struct PendingToolCall {
    pub name: String,
    pub kind: ItemKind,
    pub model: AnyModel,
    pub account: String,
    pub at: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransportKind {
    NvidiaApi,
    Playground,
}

impl TransportKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            TransportKind::NvidiaApi => "nvidia-api",
            TransportKind::Playground => "playground",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct RunMetrics {
    pub model: AnyModel,
    pub account: String,
    pub transport: TransportKind,
    pub ttft_ms: Option<i64>,
    pub duration_ms: i64,
    pub output_tokens: i64,
    pub tokens_per_sec: Option<f64>,
    pub timing: TimingBreakdown,
}

#[derive(Debug, Clone)]
pub struct FailureInfo {
    pub model: AnyModel,
    pub account: String,
    pub transport: TransportKind,
    pub failure: FailureKind,
    pub status: Option<i64>,
    pub duration_ms: i64,
    pub error: UpstreamError,
    pub timing: TimingBreakdown,
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct PolicyOverride {
    pub tries: Option<i64>,
    pub base_ms: Option<i64>,
    pub cooldown429_ms: Option<i64>,
}

#[derive(Default)]
pub struct RunOptions {
    pub policy: Option<HashMap<FailureKind, PolicyOverride>>,
    pub max_account_switches: Option<i64>,
    pub queue_ms: Option<i64>,
    pub skip_telemetry: bool,
    pub skip_live_chat: bool,
    pub on_first_event: Option<Arc<dyn Fn(i64) + Send + Sync>>,
    pub on_event: Option<Arc<dyn Fn() + Send + Sync>>,
    pub on_complete: Option<Arc<dyn Fn(RunMetrics) + Send + Sync>>,
    pub on_failure: Option<Arc<dyn Fn(FailureInfo) + Send + Sync>>,
}

#[async_trait]
pub trait RotateDevice: Send + Sync {
    async fn rotate(&self, index: usize);
}

pub struct GenerationDeps {
    pub account_id: Arc<dyn Fn(usize) -> String + Send + Sync>,
    pub gate: Arc<Gate>,
    pub live_chats: Option<Arc<LiveChatStore>>,
    pub log: LogFn,
    pub pending_calls: Arc<Mutex<HashMap<String, PendingToolCall>>>,
    pub policy: HashMap<FailureKind, FailurePolicy>,
    pub state: Option<Arc<DashboardState>>,
    pub show_glm_reasoning: Arc<dyn Fn() -> bool + Send + Sync>,
    pub rotate_device: Option<Arc<dyn RotateDevice>>,
    pub transport: Arc<dyn Fn(usize) -> TransportKind + Send + Sync>,
    pub upstream: Arc<
        dyn Fn(usize, AnyModel, Value, AbortSignal) -> Pin<Box<dyn Future<Output = Result<StepStream, UpstreamError>> + Send>>
            + Send
            + Sync,
    >,
}

impl GenerationDeps {
    pub fn default_policy() -> HashMap<FailureKind, FailurePolicy> {
        FailureKind::all().into_iter().map(|k| (k, failure_defaults(k))).collect()
    }
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

fn js_string(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Null => "null".to_string(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                i.to_string()
            } else if let Some(u) = n.as_u64() {
                u.to_string()
            } else {
                format!("{}", n.as_f64().unwrap_or(0.0))
            }
        }
        Value::Array(items) => items
            .iter()
            .map(|v| if v.is_null() { String::new() } else { js_string(v) })
            .collect::<Vec<_>>()
            .join(","),
        Value::Object(_) => "[object Object]".to_string(),
    }
}

fn describe(event: &Value) -> String {
    if !event.is_object() {
        return String::new();
    }
    for key in ["detail"] {
        if let Some(v) = event.get(key).filter(|v| !v.is_null()) {
            return js_string(v);
        }
    }
    if let Some(msg) = event.get("error").and_then(|e| e.get("message")).filter(|v| !v.is_null()) {
        return js_string(msg);
    }
    for key in ["title", "message"] {
        if let Some(v) = event.get(key).filter(|v| !v.is_null()) {
            return js_string(v);
        }
    }
    String::new()
}

fn safe_int(value: Option<&Value>) -> Option<i64> {
    let v = value?;
    match v {
        Value::Number(n) => n.as_i64().filter(|i| i.abs() <= 9_007_199_254_740_991),
        _ => None,
    }
}

enum GenError {
    Upstream(UpstreamError),
    Circuit(UpstreamError),
    OutputBudget(UpstreamError),
}

impl GenError {
    fn into_upstream(self) -> UpstreamError {
        match self {
            GenError::Upstream(e) | GenError::Circuit(e) | GenError::OutputBudget(e) => e,
        }
    }
    fn as_upstream(&self) -> &UpstreamError {
        match self {
            GenError::Upstream(e) | GenError::Circuit(e) | GenError::OutputBudget(e) => e,
        }
    }
}

struct AttemptOutcome {
    completion: Completion,
}

/// Executa uma tentativa completa, empurrando cada chunk para `sink`.
#[allow(clippy::too_many_arguments)]
pub async fn run_generation(
    deps: &GenerationDeps,
    lease: std::sync::Arc<GateLease>,
    model: AnyModel,
    payload_in: Value,
    signal: AbortSignal,
    sink: Option<GenSink>,
    reset: Option<GenReset>,
    options: &RunOptions,
) -> Result<Completion, UpstreamError> {
    let result = run_generation_inner(deps, lease.clone(), model, payload_in, signal, sink, reset, options)
        .await
        .map_err(GenError::into_upstream);
    // Libera o slot do gate já: o lease também circula em Arcs retidos
    // (voo guardado para reuso), e o Drop só rodaria quando o último
    // clone morresse, prendendo o in_flight por até 30 segundos.
    lease.release();
    result
}

#[allow(clippy::too_many_arguments)]
async fn run_generation_inner(
    deps: &GenerationDeps,
    lease: std::sync::Arc<GateLease>,
    model: AnyModel,
    mut payload: Value,
    signal: AbortSignal,
    sink: Option<GenSink>,
    reset: Option<GenReset>,
    options: &RunOptions,
) -> Result<Completion, GenError> {
    let started = now_ms();
    let active_policy: HashMap<FailureKind, FailurePolicy> = {
        let mut merged = deps.policy.clone();
        if let Some(overrides) = &options.policy {
            for (kind, o) in overrides {
                let base = merged.get(kind).copied().unwrap_or_else(|| failure_defaults(*kind));
                merged.insert(
                    *kind,
                    FailurePolicy {
                        tries: o.tries.unwrap_or(base.tries),
                        base_ms: o.base_ms.unwrap_or(base.base_ms),
                        cooldown429_ms: o.cooldown429_ms.or(base.cooldown429_ms),
                    },
                );
            }
        }
        merged
    };
    let max_switches = options.max_account_switches.unwrap_or(6);
    let mut tried: std::collections::HashSet<usize> = std::collections::HashSet::new();
    tried.insert(lease.index());
    let chat_id: Option<String> = if options.skip_live_chat {
        None
    } else {
        deps.live_chats.as_ref().map(|store| {
            store.start(StartInput {
                account: (deps.account_id)(lease.index()),
                transport: match (deps.transport)(lease.index()) {
                    TransportKind::Playground => crate::proxy::live_chats::LiveChatTransport::Playground,
                    TransportKind::NvidiaApi => crate::proxy::live_chats::LiveChatTransport::NvidiaApi,
                },
                model: model.as_str().to_string(),
                messages: payload.get("messages").cloned().unwrap_or(Value::Null),
            })
        })
    };
    (deps.log)(
        "info",
        if options.skip_telemetry { "Visão iniciada" } else { "Geração iniciada" },
        &(deps.account_id)(lease.index()),
        model,
    );
    let mut same_account_attempt: i64 = 0;
    let mut switches: i64 = 0;
    let mut retried_output = false;
    let mut overload_seen = false;
    let mut kimi503_retries: i64 = 0;
    let mut kimi503_cooldown_left: i64 = 5_000;
    let mut retry_wait: i64 = 0;
    let guard_reasoning = model.as_str() == "z-ai/glm-5.3-flash";
    let reasoning_visible = guard_reasoning && (deps.show_glm_reasoning)();

    loop {
        let index = lease.index();
        let account = (deps.account_id)(index);
        let active_transport = (deps.transport)(index);
        same_account_attempt += 1;
        let attempt_started = now_ms();
        let total_queue_ms = options.queue_ms;
        let mut completion = Completion::default();
        let mut status: i64 = 0;
        let mut headers: Vec<(String, String)> = Vec::new();
        let mut detail = String::new();
        let mut sent: i64 = 0;
        let mut measured = false;
        let mut first_event_ttft_ms: Option<i64> = None;
        let mut first_event_at: Option<i64> = None;
        let mut attempt_ttft_ms: Option<i64> = None;
        let mut revision: Option<i64> = None;
        let mut attempt_timing = TimingBreakdown {
            page_mode: if active_transport == TransportKind::NvidiaApi { Some(TimingPageMode::Api) } else { None },
            queue_ms: total_queue_ms,
            ..Default::default()
        };
        let mut pending: Option<Vec<Value>> =
            if guard_reasoning && sink.is_some() { Some(Vec::new()) } else { None };
        let mut pending_size: i64 = 0;
        let mut dispatched_at_ms: i64 = 0;
        let mut first_output_ms: Option<i64> = None;

        let attempt_result: Result<(), GenError> = async {
            if retry_wait > 0 {
                sleep_ms(retry_wait, &signal).await.map_err(GenError::Upstream)?;
            }
            retry_wait = 0;
            deps.gate
                .wait_for_cooldown(&signal, Some(index))
                .await
                .map_err(GenError::Upstream)?;
            if signal.aborted() {
                return Err(GenError::Upstream(abort_error(&signal)));
            }
            if let Some(err) = deps.gate.circuit_error_for(
                model,
                if lease.recovery_probe() { CircuitPhase::Probe } else { CircuitPhase::Active },
            ) {
                return Err(GenError::Circuit(err.into_upstream()));
            }
            let dispatched_at = now_ms();
            dispatched_at_ms = dispatched_at;
            revision = Some(deps.gate.revision(index));
            let mut steps = tokio::select! {
                biased;
                () = signal.wait_aborted() => return Err(GenError::Upstream(abort_error(&signal))),
                result = (deps.upstream)(index, model, payload.clone(), signal.clone()) => result.map_err(GenError::Upstream)?,
            };
            use futures::StreamExt;
            loop {
                let step = tokio::select! {
                    biased;
                    () = signal.wait_aborted() => return Err(GenError::Upstream(abort_error(&signal))),
                    step = steps.next() => match step {
                        Some(step) => step,
                        None => break,
                    },
                };
                let step = step.map_err(GenError::Upstream)?;
                if let Step::Timing { timing } = &step {
                    attempt_timing.merge(timing);
                    continue;
                }
                if let Step::Meta { status: st, headers: hd } = &step {
                    status = *st;
                    headers = hd.clone();
                    continue;
                }
                let Step::Event { event } = &step else { continue };
                if status >= 400 {
                    if detail.is_empty() {
                        detail = describe(event);
                    }
                    continue;
                }
                if event.get("error").filter(|e| !e.is_null()).is_some() {
                    if detail.is_empty() {
                        let msg = event
                            .get("error")
                            .and_then(|e| e.get("message"))
                            .filter(|v| !v.is_null())
                            .cloned()
                            .unwrap_or_else(|| event.get("error").cloned().unwrap_or(Value::Null));
                        detail = js_string(&msg);
                    }
                    continue;
                }
                if !measured {
                    measured = true;
                    first_event_at = Some(now_ms());
                    first_event_ttft_ms = first_event_at.map(|at| at - started);
                    attempt_ttft_ms = first_event_at.map(|at| (at - dispatched_at).max(1));
                    if let (Some(cb), Some(ttft)) = (&options.on_first_event, first_event_ttft_ms) {
                        cb(ttft);
                    }
                }
                if first_output_ms.is_none() {
                    let has_output = event
                        .get("choices")
                        .and_then(|c| c.as_array())
                        .map(|choices| {
                            choices.iter().any(|choice| {
                                let output = choice.get("delta").filter(|d| !d.is_null()).or_else(|| choice.get("message"));
                                match output {
                                    Some(o) => {
                                        o.get("content").and_then(|c| c.as_str()).map(|s| !s.is_empty()).unwrap_or(false)
                                            || o.get("tool_calls").and_then(|t| t.as_array()).map(|a| !a.is_empty()).unwrap_or(false)
                                            || o.get("refusal").and_then(|r| r.as_str()).map(|s| !s.is_empty()).unwrap_or(false)
                                            || (reasoning_visible
                                                && o.get("reasoning_content").and_then(|r| r.as_str()).map(|s| !s.is_empty()).unwrap_or(false))
                                    }
                                    None => false,
                                }
                            })
                        })
                        .unwrap_or(false);
                    if has_output {
                        first_output_ms = Some(now_ms() - dispatched_at);
                    }
                }
                completion.apply(event);
                if let (Some(store), Some(id)) = (&deps.live_chats, &chat_id) {
                    store.push_event(id, event);
                }
                if let Some(cb) = &options.on_event {
                    cb();
                }
                // O stream do transporte pode continuar aberto depois do
                // finish_reason (o canal fica vivo em closures registradas
                // na página); concluída a resposta, não esperar o fim dele.
                // O rompimento acontece depois do flush para o sink abaixo.
                let done_now = completion.complete();
                if status == 0 || sink.is_none() {
                    if done_now {
                        break;
                    }
                    continue;
                }
                if let Some(pending_list) = &mut pending {
                    pending_list.push(event.clone());
                    pending_size += serde_json::to_string(event).unwrap_or_default().encode_utf16().count() as i64;
                    let has_visible = event
                        .get("choices")
                        .and_then(|c| c.as_array())
                        .map(|choices| {
                            choices.iter().any(|choice| {
                                choice.get("delta").map(|delta| {
                                    delta.get("content").and_then(|c| c.as_str()).map(|s| !s.trim().is_empty()).unwrap_or(false)
                                        || delta.get("tool_calls").and_then(|t| t.as_array()).map(|a| !a.is_empty()).unwrap_or(false)
                                        || delta.get("refusal").and_then(|r| r.as_str()).map(|s| !s.is_empty()).unwrap_or(false)
                                        || (reasoning_visible
                                            && delta
                                                .get("reasoning_content")
                                                .and_then(|r| r.as_str())
                                                .map(|s| !s.is_empty())
                                                .unwrap_or(false))
                                }).unwrap_or(false)
                            })
                        })
                        .unwrap_or(false);
                    if pending_size >= 2_000_000 || has_visible {
                        let to_flush = pending.take().unwrap_or_default();
                        for ev in to_flush {
                            if sink.as_ref().map(|s| s(ev)).unwrap_or(false) {
                                sent += 1;
                            }
                        }
                        pending_size = 0;
                    }
                } else if let Some(s) = &sink {
                    if s(event.clone()) {
                        sent += 1;
                    }
                }
                if done_now {
                    break;
                }
            }
            if signal.aborted() {
                return Err(GenError::Upstream(abort_error(&signal)));
            }
            if status >= 400 {
                let message = if detail.is_empty() {
                    "O Playground recusou a requisição.".to_string()
                } else {
                    detail.clone()
                };
                let mut err = UpstreamError::new(status, message);
                for (k, v) in &headers {
                    err.set_header(k, v.clone());
                }
                return Err(GenError::Upstream(err));
            }
            if !detail.is_empty() {
                let code = if is_client_validation_message(&detail) { 400 } else { 502 };
                let mut err = UpstreamError::new(code, detail.clone());
                for (k, v) in &headers {
                    err.set_header(k, v.clone());
                }
                return Err(GenError::Upstream(err));
            }
            if !completion.complete() {
                let mut err = UpstreamError::new(502, "Resposta de geração incompleta.".to_string());
                for (k, v) in &headers {
                    err.set_header(k, v.clone());
                }
                return Err(GenError::Upstream(err));
            }
            if guard_reasoning && sent == 0 && completion.truncated_without_answer() {
                let requested = [
                    payload.get("max_tokens").and_then(|v| v.as_i64()).unwrap_or(0),
                    payload.get("max_completion_tokens").and_then(|v| v.as_i64()).unwrap_or(0),
                ]
                .into_iter()
                .max()
                .unwrap_or(0)
                .max(0);
                let budget = (GLM_DEFAULT_MIN_OUTPUT_TOKENS.max(requested * 2)).min(32_768);
                if !retried_output && budget > requested {
                    eprintln!("Playground: {} terminou sem saída; repetindo uma vez com max_tokens={}.", model.as_str(), budget);
                    (deps.log)("warn", &format!("Resposta vazia. Nova tentativa com {budget} tokens."), &account, model);
                    retried_output = true;
                    if let Some(obj) = payload.as_object_mut() {
                        obj.shift_remove("max_completion_tokens");
                        obj.insert("max_tokens".to_string(), Value::from(budget));
                    }
                    if let (Some(store), Some(id)) = (&deps.live_chats, &chat_id) {
                        store.reset_assistant(id);
                    }
                    if let Some(r) = &reset {
                        r();
                    }
                    return Err(GenError::Upstream(UpstreamError::new(0, "\u{1}retry-output".to_string())));
                }
                return Err(GenError::OutputBudget(OutputBudgetError::new().into_upstream()));
            }
            Ok(())
        }
        .await;

        // A tentativa pode pedir repetição imediata (GLM sem saída) via sentinela.
        if let Err(GenError::Upstream(e)) = &attempt_result {
            if e.status() == 0 && e.message() == "\u{1}retry-output" {
                continue;
            }
        }

        match attempt_result {
            Ok(()) => {
                deps.gate.record_model_outcome(model, true, lease.recovery_probe());
                // flush() no TS acontece logo após recordModelOutcome.
                if let Some(pending_list) = pending.take() {
                    for ev in pending_list {
                        if sink.as_ref().map(|s| s(ev)).unwrap_or(false) {
                            sent += 1;
                        }
                    }
                    pending_size = 0;
                }
                let completion_ref = &completion;
                let usage = completion_ref.usage().cloned();
                let total = usage
                    .as_ref()
                    .and_then(|u| safe_int(u.get("total_tokens")))
                    .or_else(|| {
                        let p = usage.as_ref().and_then(|u| safe_int(u.get("prompt_tokens")))?;
                        let c = usage.as_ref().and_then(|u| safe_int(u.get("completion_tokens")))?;
                        Some(p + c)
                    })
                    .filter(|t| *t >= 0);
                let tokens = total;
                let elapsed = now_ms() - started;
                let measured_input = usage.as_ref().and_then(|u| safe_int(u.get("prompt_tokens")));
                let measured_output = usage.as_ref().and_then(|u| safe_int(u.get("completion_tokens")));
                let analysis = analyze_request(&payload);
                let output_text: String = completion_ref
                    .choices()
                    .iter()
                    .filter_map(|choice| choice.get("message").and_then(|m| m.get("content")).and_then(|c| c.as_str()))
                    .collect();
                let output_tokens = measured_output.unwrap_or_else(|| estimate_tokens_str(&output_text));

                if attempt_ttft_ms.is_some() && revision == Some(deps.gate.revision(index)) {
                    let attempt_ttft = attempt_ttft_ms.unwrap();
                    let attempt_ms = now_ms() - dispatched_at_ms;
                    let stream_ms_local = attempt_ms - attempt_ttft;
                    let generation_ms = if stream_ms_local >= 50 { stream_ms_local } else { attempt_ms }.max(1);
                    let per_token = if output_tokens > 0 {
                        Some(generation_ms as f64 / output_tokens as f64)
                    } else {
                        None
                    };
                    deps.gate.record(index, model, Some(attempt_ttft as f64), per_token);
                }

                let stream_ms = match first_event_ttft_ms {
                    Some(ttft) => elapsed - ttft,
                    None => elapsed,
                };
                let gen_ms = if stream_ms >= 50 || elapsed < 50 { stream_ms } else { elapsed }.max(1);
                let tokens_per_sec = if output_tokens > 0 {
                    Some(round1(output_tokens as f64 / (gen_ms as f64 / 1000.0)))
                } else {
                    None
                };

                /* Categorias de entrada: prompts, skills, tools e MCPs. */
                let declared_by_kind = |kind: NamedKind| -> Vec<NamedItem> {
                    analysis.declared.iter().filter(|i| i.kind == kind).cloned().collect()
                };
                let results_by_kind = |kind: NamedKind| -> Vec<NamedItem> {
                    analysis.results.iter().filter(|i| i.kind == kind).cloned().collect()
                };
                let sum_tokens = |items: &[NamedItem]| items.iter().map(|i| i.tokens).sum::<i64>();
                let buckets: Vec<NamedItem> = vec![
                    NamedItem { kind: NamedKind::Prompt, name: "prompt".into(), tokens: analysis.prompts.iter().map(|p| p.tokens).sum() },
                    NamedItem { kind: NamedKind::Skill, name: "skill".into(), tokens: sum_tokens(&analysis.skills) },
                    NamedItem {
                        kind: NamedKind::Tool,
                        name: "tool".into(),
                        tokens: sum_tokens(&declared_by_kind(NamedKind::Tool)) + sum_tokens(&results_by_kind(NamedKind::Tool)),
                    },
                    NamedItem {
                        kind: NamedKind::Mcp,
                        name: "mcp".into(),
                        tokens: sum_tokens(&declared_by_kind(NamedKind::Mcp)) + sum_tokens(&results_by_kind(NamedKind::Mcp)),
                    },
                ];
                let estimated_input: i64 = buckets.iter().map(|b| b.tokens).sum();
                let scaled = if measured_input.is_some() && estimated_input > 0 {
                    scale_to_measured(&buckets, measured_input.unwrap(), estimated_input)
                } else {
                    buckets.clone()
                };
                let input_tokens = measured_input.unwrap_or(estimated_input);

                /* Chamadas feitas pelo modelo nesta resposta. */
                let mut call_counts: Vec<(ItemKind, String, i64)> = Vec::new();
                for choice in completion_ref.choices() {
                    if let Some(calls) = choice.get("message").and_then(|m| m.get("tool_calls")).and_then(|t| t.as_array()) {
                        for call in calls {
                            let raw = call.get("function").and_then(|f| f.get("name")).and_then(|n| n.as_str()).unwrap_or("");
                            if raw.is_empty() {
                                continue;
                            }
                            let classified = classify_name(raw);
                            match call_counts.iter_mut().find(|(k, n, _)| *k == classified.kind && *n == classified.name) {
                                Some(entry) => entry.2 += 1,
                                None => call_counts.push((classified.kind, classified.name.clone(), 1)),
                            }
                            if let Some(id) = call.get("id").and_then(|v| v.as_str()) {
                                deps.pending_calls.lock().unwrap().insert(
                                    id.to_string(),
                                    PendingToolCall {
                                        name: classified.name.clone(),
                                        kind: classified.kind,
                                        model,
                                        account: account.clone(),
                                        at: now_ms(),
                                    },
                                );
                            }
                        }
                    }
                }

                if let Some(state) = &deps.state {
                    if !options.skip_telemetry {
                        if let Err(e) = run_record_usage(state, model.as_str(), &account, tokens, elapsed) {
                            (deps.log)("error", "Falha ao registrar uso", &account, model);
                            eprintln!("Falha ao registrar uso: {e}");
                        }
                        let mut items: Vec<TelemetryItemInput> = Vec::new();
                        for p in &analysis.prompts {
                            items.push(TelemetryItemInput {
                                item: NamedItem { kind: NamedKind::Prompt, name: p.name.clone(), tokens: p.tokens },
                                calls: Some(0),
                            });
                        }
                        for s in &analysis.skills {
                            items.push(TelemetryItemInput {
                                item: NamedItem { kind: NamedKind::Skill, name: s.name.clone(), tokens: s.tokens },
                                calls: Some(0),
                            });
                        }
                        for d in &analysis.declared {
                            items.push(TelemetryItemInput { item: d.clone(), calls: Some(0) });
                        }
                        for r in &analysis.results {
                            items.push(TelemetryItemInput { item: r.clone(), calls: Some(0) });
                        }
                        for (kind, name, calls) in &call_counts {
                            items.push(TelemetryItemInput {
                                item: NamedItem { kind: (*kind).into(), name: name.clone(), tokens: 0 },
                                calls: Some(*calls),
                            });
                        }
                        let scaled_by_kind: HashMap<String, i64> =
                            scaled.iter().map(|s| (s.kind.as_str().to_string(), s.tokens)).collect();
                        let get_kind = |k: &str| scaled_by_kind.get(k).copied().unwrap_or(0);
                        let count_calls = |kind: ItemKind| -> i64 {
                            call_counts.iter().filter(|(k, _, _)| *k == kind).map(|(_, _, c)| *c).sum()
                        };
                        let event = crate::telemetry::TelemetryEvent {
                            at: None,
                            model: model.as_str().to_string(),
                            account: account.clone(),
                            transport: active_transport.as_str().to_string(),
                            duration_ms: elapsed,
                            measured: measured_input.is_some() || measured_output.is_some(),
                            input_tokens,
                            output_tokens,
                            total_tokens: input_tokens + output_tokens,
                            prompt_tokens: get_kind("prompt"),
                            tool_tokens: get_kind("tool"),
                            skill_tokens: get_kind("skill"),
                            mcp_tokens: get_kind("mcp"),
                            declared_tools: declared_by_kind(NamedKind::Tool).len() as i64,
                            declared_mcps: declared_by_kind(NamedKind::Mcp).len() as i64,
                            declared_skills: declared_by_kind(NamedKind::Skill).len() as i64 + analysis.skills.len() as i64,
                            tool_calls: count_calls(ItemKind::Tool),
                            mcp_calls: count_calls(ItemKind::Mcp),
                            skill_calls: count_calls(ItemKind::Skill),
                        };
                        state.record_telemetry(&event, &items);
                        let prompt_tokens_log = measured_input.unwrap_or_else(|| {
                            estimate_messages_tokens(
                                payload.get("messages").and_then(|m| m.as_array()).map(|a| a.clone()).unwrap_or_default().as_slice(),
                                payload.get("tools"),
                            )
                        });
                        let elapsed_s = format!("{:.1}", elapsed as f64 / 1000.0);
                        (deps.log)(
                            "info",
                            &format!(
                                "Geração concluída em {elapsed_s} s ({}, entrada {prompt_tokens_log} tokens {}, fila {} ms, primeiro evento {} ms, primeira saída {} ms após despacho)",
                                active_transport.as_str(),
                                if measured_input.is_none() { "estimados" } else { "medidos" },
                                total_queue_ms.map(|v| v.to_string()).unwrap_or_else(|| "?".to_string()),
                                attempt_ttft_ms.map(|v| v.to_string()).unwrap_or_else(|| "?".to_string()),
                                first_output_ms.map(|v| v.to_string()).unwrap_or_else(|| "?".to_string())
                            ),
                            &account,
                            model,
                        );
                    }
                }
                if let (Some(store), Some(id)) = (&deps.live_chats, &chat_id) {
                    store.finish(
                        id,
                        LiveChatStatus::Completed,
                        &FinishDetails {
                            error: None,
                            finish_reason: Some(
                                completion_ref
                                    .choices()
                                    .first()
                                    .and_then(|c| c.get("finish_reason"))
                                    .and_then(|f| f.as_str())
                                    .map(|s| s.to_string()),
                            ),
                            usage: completion_ref.usage().cloned(),
                        },
                    );
                }
                if let Some(cb) = &options.on_complete {
                    let timing = TimingBreakdown {
                        first_byte_ms: first_event_at.map(|at| at - attempt_started),
                        stream_ms: first_event_at.map(|at| (now_ms() - at).max(0)),
                        total_ms: Some((now_ms() - started).max(0) + total_queue_ms.unwrap_or(0)),
                        http_status: attempt_timing.http_status.or(Some(if status != 0 { status } else { 200 })),
                        ..attempt_timing.clone()
                    };
                    cb(RunMetrics {
                        model,
                        account: account.clone(),
                        transport: active_transport,
                        ttft_ms: first_event_ttft_ms,
                        duration_ms: elapsed,
                        output_tokens,
                        tokens_per_sec,
                        timing,
                    });
                }
                let mut done_completion = completion;
                done_completion.set_model(model.as_str());
                return Ok(done_completion);
            }
            Err(gen_err) => {
                let error = gen_err.as_upstream().clone();
                let failure_timing = TimingBreakdown {
                    first_byte_ms: first_event_at.map(|at| at - attempt_started),
                    stream_ms: first_event_at.map(|at| (now_ms() - at).max(0)),
                    total_ms: Some((now_ms() - started).max(0) + total_queue_ms.unwrap_or(0)),
                    http_status: attempt_timing
                        .http_status
                        .or(Some(error.status())),
                    ..attempt_timing.clone()
                };
                if matches!(gen_err, GenError::OutputBudget(_)) {
                    (deps.log)("error", "Limite de saída atingido sem resposta", &account, model);
                    if let (Some(store), Some(id)) = (&deps.live_chats, &chat_id) {
                        store.finish(id, LiveChatStatus::Failed, &FinishDetails { error: Some(error.message().to_string()), ..Default::default() });
                    }
                    if let Some(cb) = &options.on_failure {
                        cb(FailureInfo {
                            model,
                            account: account.clone(),
                            transport: active_transport,
                            failure: FailureKind::Server,
                            status: Some(error.status()),
                            duration_ms: now_ms() - started,
                            error: error.clone(),
                            timing: failure_timing,
                        });
                    }
                    return Err(GenError::OutputBudget(error));
                }
                if matches!(gen_err, GenError::Circuit(_)) {
                    if let (Some(store), Some(id)) = (&deps.live_chats, &chat_id) {
                        store.finish(id, LiveChatStatus::Failed, &FinishDetails { error: Some(error.message().to_string()), ..Default::default() });
                    }
                    return Err(gen_err);
                }
                let failure = classify(&error);
                // TS: clientAborted = signal.aborted && !(reason is OrchestratorTimeout) && !(error is OrchestratorTimeout)
                let reason_is_timeout = signal.reason().map(|r| r.failure_hint_is_stall()).unwrap_or(false);
                let client_aborted = signal.aborted() && !reason_is_timeout && !error.failure_hint_is_stall();
                let code = format!(" · HTTP {}", error.status());
                let reason = error.message().split('\n').next().unwrap_or("").to_string();
                let retry_policy = active_policy.get(&failure).copied().unwrap_or_else(|| failure_defaults(failure));
                let is429 = error.status() == 429;
                let wait = retry_delay_ms(
                    same_account_attempt,
                    retry_policy.base_ms,
                    &error,
                    if is429 { retry_policy.cooldown429_ms.unwrap_or(0) } else { 0 },
                );
                let upstream_status = if status != 0 { Some(status) } else { attempt_timing.http_status };
                let kimi503 = model.as_str() == "moonshotai/kimi-k3.1-pro"
                    && (upstream_status == Some(503) || error.status() == 503);
                if kimi503 && sent == 0 && !signal.aborted() && kimi503_retries < 5 {
                    kimi503_retries += 1;
                    let server_base = active_policy.get(&FailureKind::Server).map(|p| p.base_ms).unwrap_or(1500);
                    retry_wait = retry_delay_ms(kimi503_retries, server_base, &error, 0).min(kimi503_cooldown_left);
                    kimi503_cooldown_left -= retry_wait;
                    (deps.log)("warn", &format!("Nova tentativa em {} ms{code}", retry_wait), &account, model);
                    if let (Some(store), Some(id)) = (&deps.live_chats, &chat_id) {
                        store.reset_assistant(id);
                    }
                    if let Some(r) = &reset {
                        r();
                    }
                    continue;
                }
                let upstream_overload = kimi503 || upstream_status == Some(503) || upstream_status == Some(504);
                let probe_failed = lease.recovery_probe() && matches!(failure, FailureKind::Server | FailureKind::Stall);
                let allow_overload_switch = upstream_overload && !overload_seen && !kimi503;
                overload_seen = overload_seen || upstream_overload;
                if !client_aborted && (upstream_overload || probe_failed) {
                    deps.gate.record_model_outcome(model, false, lease.recovery_probe());
                }
                let model_unavailable: Option<UpstreamError> =
                    if lease.recovery_probe() && !probe_failed && !upstream_overload {
                        None
                    } else {
                        deps.gate.circuit_error_for(model, CircuitPhase::Active).map(|e| e.into_upstream())
                    };
                let current_source = revision.is_some() && revision == Some(deps.gate.revision(index));
                if current_source && !client_aborted && failure != FailureKind::Client {
                    deps.gate.record(index, model, None, None);
                }
                let mut error_out = error.clone();
                if failure == FailureKind::RateLimit && !client_aborted {
                    if wait > 0 {
                        if current_source {
                            deps.gate.cooldown(wait, Some(index));
                        }
                        if is429 {
                            error_out.set_header("retry-after", (((wait as f64) / 1000.0).ceil() as i64).to_string());
                        }
                    }
                } else if current_source
                    && failure != FailureKind::Client
                    && !client_aborted
                    && !upstream_overload
                {
                    deps.gate.penalize(index, failure);
                }

                if failure == FailureKind::Stall
                    && !upstream_overload
                    && !overload_seen
                    && !client_aborted
                    && active_transport == TransportKind::Playground
                {
                    if let Some(rot) = &deps.rotate_device {
                        rot.rotate(index).await;
                    }
                }

                // Antes de enviar bytes ao cliente, tenta trocar para outro perfil/API livre.
                if sent == 0
                    && !signal.aborted()
                    && model_unavailable.is_none()
                    && failure != FailureKind::Client
                    && (!overload_seen || allow_overload_switch)
                    && switches < max_switches
                {
                    let prefer_tier: i32 = if active_transport == TransportKind::Playground {
                        1
                    } else if !allow_overload_switch && matches!(failure, FailureKind::RateLimit | FailureKind::Auth) {
                        1
                    } else {
                        0
                    };
                    if let Some(next_index) = lease.switch_account(&tried, Some(prefer_tier), allow_overload_switch) {
                        tried.insert(next_index);
                        switches += 1;
                        same_account_attempt = 0;
                        let next_account = (deps.account_id)(next_index);
                        if let (Some(store), Some(id)) = (&deps.live_chats, &chat_id) {
                            store.switch_account(
                                id,
                                &next_account,
                                match (deps.transport)(next_index) {
                                    TransportKind::Playground => crate::proxy::live_chats::LiveChatTransport::Playground,
                                    TransportKind::NvidiaApi => crate::proxy::live_chats::LiveChatTransport::NvidiaApi,
                                },
                            );
                        }
                        (deps.log)("warn", &format!("Falha em {account}; alternando para {next_account}{code}"), &next_account, model);
                        eprintln!(
                            "Playground: {} falhou em {} [{}]: {}; alternando para {}",
                            model.as_str(),
                            account,
                            format!("{}{}", failure.as_str(), upstream_status.map(|s| format!(" {s}")).unwrap_or_default()),
                            reason,
                            next_account
                        );
                        if let Some(r) = &reset {
                            r();
                        }
                        continue;
                    }
                }

                // Depois de enviar bytes ao cliente ou sem contas alternativas, respeita o limite na mesma conta.
                let give_up = overload_seen
                    || model_unavailable.is_some()
                    || lease.recovery_probe()
                    || failure == FailureKind::Auth
                    || sent > 0
                    || same_account_attempt >= retry_policy.tries
                    || signal.aborted()
                    || (is429 && wait >= 60_000);
                if give_up {
                    (deps.log)(
                        if client_aborted { "info" } else { "error" },
                        &if client_aborted { "Geração cancelada".to_string() } else { format!("Geração falhou{code}") },
                        &account,
                        model,
                    );
                    eprintln!(
                        "Playground: {} desistiu após {} tentativa(s) [{}]: {}",
                        model.as_str(),
                        same_account_attempt,
                        format!("{}{}", failure.as_str(), upstream_status.map(|s| format!(" {s}")).unwrap_or_default()),
                        reason
                    );
                    if let (Some(store), Some(id)) = (&deps.live_chats, &chat_id) {
                        store.finish(
                            id,
                            if client_aborted { LiveChatStatus::Cancelled } else { LiveChatStatus::Failed },
                            &FinishDetails { error: Some(reason.clone()), ..Default::default() },
                        );
                    }
                    if !client_aborted {
                        if let Some(cb) = &options.on_failure {
                            cb(FailureInfo {
                                model,
                                account: account.clone(),
                                transport: active_transport,
                                failure,
                                status: Some(if error.status() != 0 { error.status() } else { status }),
                                duration_ms: now_ms() - started,
                                error: error_out.clone(),
                                timing: failure_timing,
                            });
                        }
                    }
                    return Err(GenError::Upstream(model_unavailable.unwrap_or(error_out)));
                }
                (deps.log)(
                    "warn",
                    &format!("Nova tentativa em {} ms{code}", wait),
                    &account,
                    model,
                );
                eprintln!(
                    "Playground: {} tentativa {} falhou [{}]: {}; repetindo em {} ms",
                    model.as_str(),
                    same_account_attempt,
                    format!("{}{}", failure.as_str(), if status != 0 { format!(" {status}") } else { String::new() }),
                    reason,
                    wait
                );
                if let (Some(store), Some(id)) = (&deps.live_chats, &chat_id) {
                    store.reset_assistant(id);
                }
                if let Some(r) = &reset {
                    r();
                }
                // Keep cancellation during backoff inside the attempt cleanup path.
                retry_wait = wait;
            }
        }
    }
}

fn run_record_usage(
    state: &DashboardState,
    model: &str,
    account: &str,
    tokens: Option<i64>,
    elapsed: i64,
) -> Result<(), String> {
    state.record(model, account, tokens, elapsed);
    Ok(())
}
