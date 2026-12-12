//! Núcleo do proxy — port de `buildProxy` em `backend/http.ts` (sem as
//! rotas HTTP, que ficam em `routes.rs`).

use super::settings::{env_integer, ProxySettings};
use super::types::{HttpResponse, ResponseBody};
use crate::backend_hub::{BackendHub, BackendHubOptions};
use crate::dashboard_state::{DashboardState, OrchestratorOutcomeRecord, RequestTimingRecord};
use crate::identity::{identity_for_env, identity_variant, process_env, rotate_identity};
use crate::model_metadata::{ModelMetadata, ModelMetadataLookup, ReqwestMetadataFetcher};
use crate::models::{adapter, is_vision_model_id, resolve_supports_vision, AnyModel, ModelId, VisionModelId, DEFAULT_MODEL};
use crate::playground::account::AccountIdentity;
use crate::playground::cdp::CdpContext;
use crate::proxy::config::{integer, LiveSetting, GLM_DEFAULT_MIN_OUTPUT_TOKENS};
use crate::proxy::context::{estimate_messages_tokens, optimize_context_messages, sanitize_tool_messages, OptimizeOptions};
use crate::proxy::errors::{classify, FailureKind, OrchestratorTimeoutError, TimeoutPhase, UpstreamError};
use crate::proxy::flights::{Flights, RunFn, SettingsFn as FlightsSettingsFn};
use crate::proxy::gate::{Gate, GateLimits};
use crate::proxy::generation::{
    FailureInfo, GenerationDeps, PolicyOverride, RunMetrics, RunOptions, TransportKind,
};
use crate::proxy::keys::{load_key_inventory, KeyInventory};
use crate::proxy::live_chats::LiveChatStore;
use crate::proxy::orchestrator::{Orchestrator, PlanContext};
use crate::proxy::signal::AbortSignal;
use crate::proxy::transports::nvidia_api::NvidiaApiSource;
use crate::proxy::transports::playground::{create_browser, generate, BrowserHandle, BrowserLifecycle, SettingsFn};
use crate::proxy::types::{Step, TimingBreakdown, TimingPageMode};
use crate::proxy::vision::{images as vision_images, VisionInvoker, VisionManager};
use crate::resources::{BrowserState, ComponentId, ResourceMonitor, RuntimeAccountSnapshot, RuntimePoolSnapshot, RuntimeTransport};
use crate::telemetry::{estimate_tokens, TelemetryRun};
use futures::Stream;
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::{Arc, Mutex};

pub type PredictFn = Arc<
    dyn Fn(Arc<CdpContext>, AnyModel, Value, AbortSignal, SettingsFn) -> Pin<Box<dyn Future<Output = Result<Pin<Box<dyn Stream<Item = Result<Step, UpstreamError>> + Send>>, UpstreamError>> + Send>>
        + Send
        + Sync,
>;

pub fn default_predict() -> PredictFn {
    Arc::new(|context, model, input, signal, settings| {
        Box::pin(async move { Ok(generate(&context, model, input, signal, settings).await) })
    })
}

#[derive(Clone, Default)]
pub struct BrowserSettings {
    pub device_mask: bool,
}

#[async_trait::async_trait]
pub trait DashboardPort: Send + Sync {
    fn directory(&self) -> PathBuf;
    fn configuration(&self) -> Vec<(String, String)>;
    fn browser_settings(&self) -> Option<BrowserSettings>;
    fn state(&self) -> Arc<DashboardState>;
    fn list_accounts(&self) -> Vec<String>;
    fn identity(&self, id: &str) -> Option<AccountIdentity>;
    fn source(&self, id: &str) -> ProxySource;
    async fn perform(
        &self,
        action: &str,
        id: &str,
        name: Option<&str>,
        signal: &AbortSignal,
        context: Option<Arc<CdpContext>>,
    ) -> Result<Value, String>;
}

pub enum ProxySource {
    Browser {
        lifecycle: Arc<BrowserLifecycle>,
        account: Option<String>,
    },
    NvidiaApi(Arc<NvidiaApiSource>),
}

impl ProxySource {
    pub fn is_nvidia_api(&self) -> bool {
        matches!(self, ProxySource::NvidiaApi(_))
    }
    pub fn account_name(&self, index: usize) -> String {
        match self {
            ProxySource::Browser { account, .. } => account
                .clone()
                .unwrap_or_else(|| if index == 0 { "default".to_string() } else { (index + 1).to_string() }),
            ProxySource::NvidiaApi(source) => source.account.clone(),
        }
    }
    pub fn from_handle(handle: BrowserHandle, account: Option<String>) -> Self {
        match handle {
            BrowserHandle::Context(ctx) => ProxySource::Browser {
                lifecycle: create_browser(BrowserHandle::Context(ctx), crate::proxy::transports::playground::default_settings()),
                account,
            },
            BrowserHandle::Source(source) => ProxySource::Browser {
                lifecycle: create_browser(BrowserHandle::Source(source), crate::proxy::transports::playground::default_settings()),
                account,
            },
        }
    }
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct LogEntry {
    pub id: i64,
    pub at: i64,
    pub level: String,
    pub message: String,
    pub account: Option<String>,
    pub model: Option<String>,
}

#[derive(Default)]
pub struct HandlerOptions {
    pub retry: Option<HashMap<FailureKind, PolicyOverride>>,
    pub concurrency: Option<i64>,
    pub per_model: Option<i64>,
    pub account_concurrency: Option<i64>,
    pub queue: Option<i64>,
    pub queue_timeout: Option<i64>,
    pub glm_min_output_tokens: Option<i64>,
    pub key_sources: Option<Arc<dyn Fn() -> Pin<Box<dyn Future<Output = KeyInventory> + Send>> + Send + Sync>>,
    pub on_close: Option<Arc<dyn Fn() -> Pin<Box<dyn Future<Output = ()> + Send>> + Send + Sync>>,
    pub port: Option<i64>,
    pub on_listening: Option<Arc<dyn Fn(i64, String) + Send + Sync>>,
    pub orchestrator: Option<Value>,
    pub vision: Option<Value>,
    pub backend_hub: Option<HubOpt>,
    pub predict_is_generate: bool,
}

pub enum HubOpt {
    Options(Box<BackendHubOptions>),
    Hub(Arc<BackendHub>),
}

pub struct ProxyCore {
    pub sources: Arc<Mutex<Vec<ProxySource>>>,
    pub browsers: Arc<Mutex<Vec<Option<Arc<BrowserLifecycle>>>>>,
    pub removed: Arc<Mutex<std::collections::HashSet<usize>>>,
    pub managing: Mutex<bool>,
    pub gate: Arc<Gate>,
    pub flights: Arc<Flights>,
    pub orchestrator: Arc<Orchestrator>,
    pub vision: Arc<VisionManager>,
    pub live_chats: Option<Arc<LiveChatStore>>,
    pub settings: Arc<ProxySettings>,
    pub dashboard: Option<Arc<dyn DashboardPort>>,
    pub metadata: Arc<ModelMetadataLookup<ReqwestMetadataFetcher>>,
    pub pending_calls: Arc<Mutex<HashMap<String, crate::proxy::generation::PendingToolCall>>>,
    pub logs: Arc<Mutex<Vec<LogEntry>>>,
    pub log_sequence: Arc<Mutex<i64>>,
    pub resources: Arc<Mutex<Option<Arc<ResourceMonitor>>>>,
    pub backend_hub: Arc<Mutex<Option<Arc<BackendHub>>>>,
    pub admin_signal: AbortSignal,
    /// Sinais de parada por conta (botão Parar do painel): abortar o sinal
    /// corrente interrompe as gerações em andamento no perfil; o próximo
    /// pedido recebe um sinal novo, não abortado.
    pub account_stop: Mutex<Vec<AbortSignal>>,
    pub benchmark_running: Mutex<bool>,
    pub supervisor_token: String,
    pub glm_min_output_tokens: Option<i64>,
    pub predict: PredictFn,
    pub predict_is_generate: bool,
    pub key_sources: Arc<dyn Fn() -> Pin<Box<dyn Future<Output = KeyInventory> + Send>> + Send + Sync>,
    pub on_close: Option<Arc<dyn Fn() -> Pin<Box<dyn Future<Output = ()> + Send>> + Send + Sync>>,
    pub identity_cache: Mutex<HashMap<String, (i64, Option<AccountIdentity>)>>,
    pub runner_deps: Arc<GenerationDeps>,
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

pub fn failure_policy_map(overrides: &Option<HashMap<FailureKind, PolicyOverride>>) -> HashMap<FailureKind, crate::proxy::errors::FailurePolicy> {
    let mut policy = GenerationDeps::default_policy();
    if let Some(overrides) = overrides {
        for (kind, o) in overrides {
            let base = policy.get(kind).copied().unwrap_or_else(|| crate::proxy::errors::failure_defaults(*kind));
            policy.insert(
                *kind,
                crate::proxy::errors::FailurePolicy {
                    tries: o.tries.unwrap_or(base.tries),
                    base_ms: o.base_ms.unwrap_or(base.base_ms),
                    cooldown429_ms: o.cooldown429_ms.or(base.cooldown429_ms),
                },
            );
        }
    }
    policy
}

pub fn fast_failover_policy() -> HashMap<FailureKind, PolicyOverride> {
    let mut map = HashMap::new();
    map.insert(FailureKind::Captcha, PolicyOverride { tries: Some(2), base_ms: Some(0), cooldown429_ms: None });
    map.insert(FailureKind::RateLimit, PolicyOverride { tries: Some(1), base_ms: None, cooldown429_ms: None });
    map.insert(FailureKind::Stall, PolicyOverride { tries: Some(1), base_ms: Some(0), cooldown429_ms: None });
    map.insert(FailureKind::Browser, PolicyOverride { tries: Some(2), base_ms: Some(500), cooldown429_ms: None });
    map.insert(FailureKind::Server, PolicyOverride { tries: Some(1), base_ms: Some(0), cooldown429_ms: None });
    map.insert(FailureKind::Consent, PolicyOverride { tries: Some(1), base_ms: Some(0), cooldown429_ms: None });
    map.insert(FailureKind::Auth, PolicyOverride { tries: Some(0), base_ms: Some(0), cooldown429_ms: None });
    map.insert(FailureKind::Client, PolicyOverride { tries: Some(1), base_ms: Some(0), cooldown429_ms: None });
    map
}

fn log_line(
    logs: &Arc<Mutex<Vec<LogEntry>>>,
    sequence: &Arc<Mutex<i64>>,
    hub_slot: &Arc<Mutex<Option<Arc<BackendHub>>>>,
    has_dashboard: bool,
    level: &str,
    message: &str,
    account: Option<&str>,
    model: Option<AnyModel>,
) {
    if !has_dashboard {
        return;
    }
    let seq = {
        let mut guard = sequence.lock().unwrap();
        *guard += 1;
        *guard
    };
    {
        let mut guard = logs.lock().unwrap();
        guard.push(LogEntry {
            id: seq,
            at: now_ms(),
            level: level.to_string(),
            message: message.to_string(),
            account: account.map(|s| s.to_string()),
            model: model.map(|m| m.as_str().to_string()),
        });
        if guard.len() > 150 {
            guard.remove(0);
        }
    }
    if let Some(hub) = hub_slot.lock().unwrap().clone() {
        hub.schedule_snapshot_push();
    }
}

pub struct TimingEntry {
    pub source: &'static str,
    pub model: AnyModel,
    pub account: Option<String>,
    pub transport_str: &'static str,
    pub ok: bool,
    pub failure_kind: Option<String>,
    pub duration_ms: i64,
    pub output_tokens: i64,
    pub tokens_per_sec: Option<f64>,
    pub timing: Option<TimingBreakdown>,
}

fn record_timing_with(state: Option<&DashboardState>, entry: &TimingEntry) {
    let Some(state) = state else { return };
    let timing = entry.timing.clone().unwrap_or_default();
    let page_mode_name = |m: TimingPageMode| match m {
        TimingPageMode::Warm => "warm",
        TimingPageMode::Recycled => "recycled",
        TimingPageMode::Cold => "cold",
        TimingPageMode::Api => "api",
    };
    state.record_timing(&RequestTimingRecord {
        at: None,
        source: entry.source.to_string(),
        model: entry.model.as_str().to_string(),
        account: entry.account.clone(),
        transport: entry.transport_str.to_string(),
        page_mode: timing
            .page_mode
            .map(page_mode_name)
            .map(|s| s.to_string())
            .or_else(|| if entry.transport_str == "nvidia-api" { Some("api".to_string()) } else { None }),
        ok: entry.ok,
        failure_kind: entry.failure_kind.clone(),
        http_status: timing.http_status.map(|v| v as f64),
        queue_ms: timing.queue_ms.map(|v| v as f64),
        page_prep_ms: timing.page_prep_ms.map(|v| v as f64),
        submit_ms: timing.submit_ms.map(|v| v as f64),
        dispatch_ms: timing.dispatch_ms.map(|v| v as f64),
        upstream_wait_ms: timing.upstream_wait_ms.map(|v| v as f64),
        stream_ms: timing.stream_ms.map(|v| v as f64),
        first_byte_ms: timing.first_byte_ms.map(|v| v as f64),
        total_ms: timing.total_ms.map(|v| v as f64).unwrap_or(entry.duration_ms as f64),
        output_tokens: Some(entry.output_tokens as f64),
        tokens_per_sec: entry.tokens_per_sec,
    });
}

struct LeaseStreamGuard {
    stream: std::pin::Pin<Box<dyn Stream<Item = Result<Step, UpstreamError>> + Send>>,
    lease: Option<crate::proxy::transports::playground::BrowserLease>,
}

impl Stream for LeaseStreamGuard {
    type Item = Result<Step, UpstreamError>;
    fn poll_next(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Option<Self::Item>> {
        let result = self.stream.as_mut().poll_next(cx);
        if let std::task::Poll::Ready(None) = &result {
            if let Some(lease) = self.lease.take() {
                lease.release();
            }
        }
        result
    }
}

impl Drop for LeaseStreamGuard {
    fn drop(&mut self) {
        if let Some(lease) = self.lease.take() {
            lease.release();
        }
    }
}

impl ProxyCore {
    pub fn build(
        sources: Vec<ProxySource>,
        predict: PredictFn,
        mut options: HandlerOptions,
        dashboard: Option<Arc<dyn DashboardPort>>,
    ) -> Arc<Self> {
        let env = process_env();
        let sources_arc = Arc::new(Mutex::new(sources));
        let browsers_arc: Arc<Mutex<Vec<Option<Arc<BrowserLifecycle>>>>> = Arc::new(Mutex::new(
            sources_arc
                .lock()
                .unwrap()
                .iter()
                .map(|s| match s {
                    ProxySource::Browser { lifecycle, .. } => Some(lifecycle.clone()),
                    ProxySource::NvidiaApi(_) => None,
                })
                .collect(),
        ));
        let removed_arc = Arc::new(Mutex::new(std::collections::HashSet::new()));
        let policy = failure_policy_map(&options.retry);
        let state_arc: Option<Arc<DashboardState>> = dashboard.as_ref().map(|d| d.state());
        let has_dashboard = dashboard.is_some();

        // Gate (supports captura fontes instantâneas; sync substitui por índice)
        let gate_sources: Vec<(bool, Vec<ModelId>)> = sources_arc
            .lock()
            .unwrap()
            .iter()
            .map(|s| match s {
                ProxySource::NvidiaApi(src) => (true, src.models.clone()),
                ProxySource::Browser { .. } => (false, Vec::new()),
            })
            .collect();
        let removed_gate = removed_arc.clone();
        let gate = Gate::new(
            options.concurrency.or_else(|| {
                env.get("PLAYGROUND_CONCURRENCY")
                    .map(|_| integer(env.get("PLAYGROUND_CONCURRENCY").map(|s| s.as_str()), (browsers_arc.lock().unwrap().len() as i64).max(2)))
            }),
            options.per_model.unwrap_or_else(|| env_integer(&env, "PLAYGROUND_MODEL_CONCURRENCY", 1)),
            options.queue.unwrap_or_else(|| env_integer(&env, "PLAYGROUND_QUEUE", 16)),
            options.queue_timeout.unwrap_or_else(|| env_integer(&env, "PLAYGROUND_QUEUE_TIMEOUT", 60_000)),
            gate_sources.iter().map(|(is_api, _)| *is_api).collect(),
            Box::new(move |index, model| {
                if removed_gate.lock().unwrap().contains(&index) {
                    return false;
                }
                let (is_api, models) = &gate_sources[index];
                if *is_api {
                    match model {
                        AnyModel::Vision(_) => true,
                        AnyModel::Playground(m) => models.contains(&m),
                    }
                } else {
                    model.as_str() != "google/paligemma"
                }
            }),
            options.account_concurrency.or_else(|| {
                env.get("PLAYGROUND_ACCOUNT_CONCURRENCY")
                    .map(|_| integer(env.get("PLAYGROUND_ACCOUNT_CONCURRENCY").map(|s| s.as_str()), 1))
            }),
            Some(Box::new({
                let removed = removed_arc.clone();
                move |index| {
                    removed.lock().unwrap().insert(index);
                }
            })),
        );

        let initial_limits = gate.limits();
        let settings = Arc::new(ProxySettings::new(
            initial_limits,
            options.glm_min_output_tokens,
            state_arc.as_deref(),
            dashboard.as_ref().and_then(|d| d.browser_settings()).map(|b| b.device_mask),
            &env,
        ));
        let settings_fn: SettingsFn = {
            let settings = settings.clone();
            Arc::new(move |id: LiveSetting| settings.read_setting(id, &process_env()))
        };

        let metadata = Arc::new(ModelMetadataLookup::new(ReqwestMetadataFetcher { client: reqwest::Client::new() }));
        let logs: Arc<Mutex<Vec<LogEntry>>> = Arc::new(Mutex::new(Vec::new()));
        let log_sequence: Arc<Mutex<i64>> = Arc::new(Mutex::new(0));
        let hub_slot: Arc<Mutex<Option<Arc<BackendHub>>>> = Arc::new(Mutex::new(None));
        let pending_calls: Arc<Mutex<HashMap<String, crate::proxy::generation::PendingToolCall>>> =
            Arc::new(Mutex::new(HashMap::new()));
        let live_chats: Option<Arc<LiveChatStore>> = dashboard.as_ref().map(|_| Arc::new(LiveChatStore::new()));

        // runner deps
        let log_fn: crate::proxy::generation::LogFn = {
            let logs = logs.clone();
            let sequence = log_sequence.clone();
            let hub_slot = hub_slot.clone();
            Arc::new(move |level: &str, message: &str, account: &str, model: AnyModel| {
                log_line(&logs, &sequence, &hub_slot, has_dashboard, level, message, Some(account), Some(model));
            })
        };
        let rotate_fn = {
            let settings = settings.clone();
            let sources = sources_arc.clone();
            let browsers = browsers_arc.clone();
            let logs = logs.clone();
            let sequence = log_sequence.clone();
            let hub_slot = hub_slot.clone();
            struct RotateImpl {
                settings: Arc<ProxySettings>,
                sources: Arc<Mutex<Vec<ProxySource>>>,
                browsers: Arc<Mutex<Vec<Option<Arc<BrowserLifecycle>>>>>,
                logs: Arc<Mutex<Vec<LogEntry>>>,
                sequence: Arc<Mutex<i64>>,
                hub_slot: Arc<Mutex<Option<Arc<BackendHub>>>>,
            }
            #[async_trait::async_trait]
            impl crate::proxy::generation::RotateDevice for RotateImpl {
                async fn rotate(&self, index: usize) {
                    if !self.settings.get_bool("rotateDeviceMask") {
                        return;
                    }
                    let is_api = self.sources.lock().unwrap()[index].is_nvidia_api();
                    let name = self.sources.lock().unwrap()[index].account_name(index);
                    rotate_identity(&name);
                    let env = process_env();
                    let identity = identity_for_env(&name, &env);
                    let variant = identity_variant(&name);
                    let proxy_suffix = env
                        .get("PLAYGROUND_PROXIES")
                        .map(|v| v.split(',').any(|e| !e.trim().is_empty()))
                        .unwrap_or(false)
                        .then_some(" · proxy da lista")
                        .unwrap_or("");
                    eprintln!("Playground: {name} trocou de máscara (#{variant} · {}){proxy_suffix}.", identity.name);
                    log_line(
                        &self.logs,
                        &self.sequence,
                        &self.hub_slot,
                        true,
                        "info",
                        &format!("Máscara trocada (#{variant} · {}){proxy_suffix}", identity.name),
                        Some(&name),
                        None,
                    );
                    if !is_api {
                        let lifecycle_opt = self.browsers.lock().unwrap()[index].clone();
                        if let Some(lifecycle) = lifecycle_opt {
                            lifecycle.rotate().await;
                        }
                    }
                }
            }
            Arc::new(RotateImpl {
                settings,
                sources,
                browsers,
                logs,
                sequence,
                hub_slot,
            }) as Arc<dyn crate::proxy::generation::RotateDevice>
        };
        let upstream_fn = {
            let sources = sources_arc.clone();
            let browsers = browsers_arc.clone();
            let gate = gate.clone();
            let settings_fn = settings_fn.clone();
            let predict = predict.clone();
            let predict_is_generate = options.predict_is_generate;
            Arc::new(move |index: usize, model: AnyModel, payload: Value, signal: AbortSignal| -> Pin<Box<dyn Future<Output = Result<crate::proxy::generation::StepStream, UpstreamError>> + Send>> {
                let sources = sources.clone();
                let browsers = browsers.clone();
                let gate = gate.clone();
                let settings_fn = settings_fn.clone();
                let predict = predict.clone();
                Box::pin(async move {
                    let is_api = sources.lock().unwrap()[index].is_nvidia_api();
                    if is_api {
                        let source = {
                            let guard = sources.lock().unwrap();
                            match &guard[index] {
                                ProxySource::NvidiaApi(src) => src.clone(),
                                _ => unreachable!(),
                            }
                        };
                        let env = process_env();
                        return Ok(match model {
                            AnyModel::Vision(v) => source.predict_vision(v, payload, signal, &*settings_fn, &env).await,
                            AnyModel::Playground(_) => source.predict(payload, signal, &*settings_fn, &env).await,
                        });
                    }
                    let lifecycle = browsers.lock().unwrap()[index].clone().expect("browser");
                    let lease = lifecycle
                        .acquire(&signal)
                        .await
                        .map_err(|e| UpstreamError::new(502, e))?;
                    if predict_is_generate {
                        let context = lease.context.clone();
                        let gate2 = gate.clone();
                        let sources2 = sources.clone();
                        let browsers2 = browsers.clone();
                        let settings2 = settings_fn.clone();
                        let active_index = index;
                        tokio::spawn(async move {
                            prewarm_next(&gate2, &sources2, &browsers2, &settings2, active_index, model);
                        });
                        let _ = &predict;
                    }
                    let context = lease.context.clone();
                    let inner_stream = predict(context, model, payload, signal.clone(), settings_fn.clone()).await?;
                    let guarded = LeaseStreamGuard { stream: inner_stream, lease: Some(lease) };
                    let boxed: crate::proxy::generation::StepStream = Box::pin(guarded);
                    Ok(boxed)
                })
            })
        };
        let runner_deps = Arc::new(GenerationDeps {
            account_id: Arc::new({
                let sources = sources_arc.clone();
                move |index: usize| sources.lock().unwrap()[index].account_name(index)
            }),
            gate: gate.clone(),
            live_chats: live_chats.clone(),
            log: log_fn,
            pending_calls: pending_calls.clone(),
            policy: policy.clone(),
            state: state_arc.clone(),
            show_glm_reasoning: Arc::new({
                let settings = settings.clone();
                move || settings.get_bool("PLAYGROUND_GLM_STREAM_REASONING")
            }),
            rotate_device: Some(rotate_fn),
            transport: Arc::new({
                let sources = sources_arc.clone();
                move |index: usize| {
                    if sources.lock().unwrap()[index].is_nvidia_api() {
                        TransportKind::NvidiaApi
                    } else {
                        TransportKind::Playground
                    }
                }
            }),
            upstream: upstream_fn,
        });

        let orchestrator = Orchestrator::new(state_arc.clone(), options.orchestrator.as_ref(), Arc::new(|| now_ms()))
            .expect("orquestrador");
        let vision = {
            let sources = sources_arc.clone();
            let removed = removed_arc.clone();
            let gate = gate.clone();
            VisionManager::new(
                state_arc.clone(),
                options.vision.as_ref(),
                Arc::new(move |model: VisionModelId| {
                    model_available_with(&sources, &removed, &gate, AnyModel::Vision(model))
                }),
                None,
                Arc::new(crate::proxy::vision::ReqwestImageFetcher::new()),
                Arc::new(|| now_ms()),
            )
            .expect("visão")
        };
        // invoker da visão: gate.enter + runner
        {
            let runner_deps = runner_deps.clone();
            let gate = gate.clone();
            let sources = sources_arc.clone();
            struct VisionBridge {
                deps: Arc<GenerationDeps>,
                gate: Arc<Gate>,
                sources: Arc<Mutex<Vec<ProxySource>>>,
            }
            #[async_trait::async_trait]
            impl VisionInvoker for VisionBridge {
                async fn invoke(
                    &self,
                    model: VisionModelId,
                    payload: Value,
                    signal: AbortSignal,
                ) -> Result<crate::proxy::vision::VisionInvokeResult, UpstreamError> {
                    let started = now_ms();
                    let lease = self
                        .gate
                        .enter(AnyModel::Vision(model), &signal)
                        .await
                        .map_err(|e| match e {
                            crate::proxy::gate::GateEnterError::Upstream(u) => u,
                            crate::proxy::gate::GateEnterError::Busy(b) => {
                                UpstreamError::new(429, b.message().to_string())
                                    .with_header("retry-after", b.retry_after_secs.to_string())
                            }
                        })?;
                    let captured: Arc<Mutex<Option<RunMetrics>>> = Arc::new(Mutex::new(None));
                    let captured2 = captured.clone();
                    let fast = fast_failover_policy();
                    let options = RunOptions {
                        policy: Some(fast),
                        max_account_switches: Some(2),
                        queue_ms: None,
                        skip_telemetry: true,
                        skip_live_chat: true,
                        on_first_event: None,
                        on_event: None,
                        on_complete: Some(Arc::new(move |m| {
                            *captured2.lock().unwrap() = Some(m);
                        })),
                        on_failure: None,
                    };
                    let result = crate::proxy::generation::run_generation(
                        &self.deps,
                        std::sync::Arc::new(lease),
                        AnyModel::Vision(model),
                        payload,
                        signal.clone(),
                        None,
                        None,
                        &options,
                    )
                    .await;
                    let index = 0usize;
                    let _ = index;
                    match result {
                        Ok(completion) => {
                            let text = completion
                                .choices()
                                .first()
                                .and_then(|c| c.get("message"))
                                .and_then(|m| m.get("content").and_then(|v| v.as_str()).or_else(|| m.get("reasoning_content").and_then(|v| v.as_str())))
                                .unwrap_or("")
                                .trim()
                                .to_string();
                            let captured = captured.lock().unwrap().clone();
                            let account = captured
                                .as_ref()
                                .map(|m| m.account.clone())
                                .unwrap_or_else(|| self.sources.lock().unwrap()[0].account_name(0));
                            let transport = captured
                                .as_ref()
                                .map(|m| m.transport.as_str().to_string())
                                .unwrap_or_else(|| {
                                    if self.sources.lock().unwrap()[0].is_nvidia_api() {
                                        "nvidia-api".to_string()
                                    } else {
                                        "playground".to_string()
                                    }
                                });
                            Ok(crate::proxy::vision::VisionInvokeResult {
                                text,
                                ttft_ms: captured.as_ref().and_then(|m| m.ttft_ms),
                                duration_ms: captured.as_ref().map(|m| m.duration_ms).unwrap_or_else(|| now_ms() - started),
                                account: Some(account),
                                transport: Some(transport),
                            })
                        }
                        Err(e) => Err(e),
                    }
                }
            }
            vision.set_invoker(Arc::new(VisionBridge { deps: runner_deps.clone(), gate, sources }));
        }

        // flights
        let flights: Arc<Flights> = {
            let runner_deps = runner_deps.clone();
            let orchestrator = orchestrator.clone();
            let state = state_arc.clone();
            let run_fn: RunFn = Arc::new(move |lease, model, payload, signal, sink, reset, queue_ms| {
                let deps = runner_deps.clone();
                let orchestrator = orchestrator.clone();
                let state = state.clone();
                Box::pin(async move {
                    let result = crate::proxy::generation::run_generation(
                        &deps,
                        lease,
                        AnyModel::Playground(model),
                        payload,
                        signal,
                        Some(sink),
                        Some(reset),
                        &RunOptions {
                            queue_ms,
                            on_complete: Some(Arc::new({
                                let orchestrator = orchestrator.clone();
                                let state = state.clone();
                                move |metrics: RunMetrics| {
                                    orchestrator.record_outcome(&OrchestratorOutcomeRecord {
                                        at: None,
                                        model: metrics.model.as_str().to_string(),
                                        account: Some(metrics.account.clone()),
                                        transport: Some(metrics.transport.as_str().to_string()),
                                        source: "direct".to_string(),
                                        decision_reason: None,
                                        task_kind: None,
                                        ok: true,
                                        timed_out: Some(false),
                                        failure_kind: None,
                                        ttft_ms: metrics.ttft_ms.map(|v| v as f64),
                                        duration_ms: metrics.duration_ms as f64,
                                        output_tokens: Some(metrics.output_tokens as f64),
                                        tokens_per_sec: metrics.tokens_per_sec,
                                        failover_from: None,
                                    });
                                    record_timing_with(state.as_deref(), &TimingEntry {
                                        source: "direct",
                                        model: metrics.model,
                                        account: Some(metrics.account.clone()),
                                        transport_str: metrics.transport.as_str(),
                                        ok: true,
                                        failure_kind: None,
                                        duration_ms: metrics.duration_ms,
                                        output_tokens: metrics.output_tokens,
                                        tokens_per_sec: metrics.tokens_per_sec,
                                        timing: Some(metrics.timing.clone()),
                                    });
                                }
                            })),
                            on_failure: Some(Arc::new({
                                let orchestrator = orchestrator.clone();
                                let state = state.clone();
                                move |info: FailureInfo| {
                                    let status = info.error.status();
                                    if info.failure == FailureKind::Client && status != 413 {
                                        return;
                                    }
                                    orchestrator.record_outcome(&OrchestratorOutcomeRecord {
                                        at: None,
                                        model: info.model.as_str().to_string(),
                                        account: Some(info.account.clone()),
                                        transport: Some(info.transport.as_str().to_string()),
                                        source: "direct".to_string(),
                                        decision_reason: None,
                                        task_kind: None,
                                        ok: false,
                                        timed_out: Some(info.failure == FailureKind::Stall),
                                        failure_kind: Some(info.failure.as_str().to_string()),
                                        ttft_ms: None,
                                        duration_ms: info.duration_ms as f64,
                                        output_tokens: None,
                                        tokens_per_sec: None,
                                        failover_from: None,
                                    });
                                    record_timing_with(state.as_deref(), &TimingEntry {
                                        source: "direct",
                                        model: info.model,
                                        account: Some(info.account.clone()),
                                        transport_str: info.transport.as_str(),
                                        ok: false,
                                        failure_kind: Some(info.failure.as_str().to_string()),
                                        duration_ms: info.duration_ms,
                                        output_tokens: 0,
                                        tokens_per_sec: None,
                                        timing: Some(info.timing.clone()),
                                    });
                                }
                            })),
                            ..Default::default()
                        },
                    )
                    .await;
                    result
                })
            });
            let flights_settings: FlightsSettingsFn = {
                let settings = settings.clone();
                Arc::new(move |id: LiveSetting| settings.read_setting(id, &process_env()))
            };
            Arc::new(Flights::new(run_fn, flights_settings))
        };

        let proxy = Arc::new(ProxyCore {
            sources: sources_arc.clone(),
            browsers: browsers_arc.clone(),
            removed: removed_arc.clone(),
            managing: Mutex::new(false),
            gate: gate.clone(),
            flights,
            orchestrator,
            vision,
            live_chats,
            settings: settings.clone(),
            dashboard: dashboard.clone(),
            metadata,
            pending_calls,
            logs,
            log_sequence,
            resources: Arc::new(Mutex::new(None)),
            backend_hub: hub_slot.clone(),
            admin_signal: AbortSignal::new(),
            account_stop: Mutex::new(
                (0..sources_arc.lock().unwrap().len()).map(|_| AbortSignal::new()).collect(),
            ),
            benchmark_running: Mutex::new(false),
            supervisor_token: env.get("PLAYGROUND_SUPERVISOR_TOKEN").map(|s| s.trim().to_string()).unwrap_or_default(),
            glm_min_output_tokens: options.glm_min_output_tokens,
            predict: predict.clone(),
            predict_is_generate: options.predict_is_generate,
            key_sources: options.key_sources.clone().unwrap_or_else(|| {
                Arc::new(|| Box::pin(async { load_key_inventory(&process_env()).await }))
            }),
            on_close: options.on_close.clone(),
            identity_cache: Mutex::new(HashMap::new()),
            runner_deps: runner_deps.clone(),
        });

        // settings salvos -> gate/vision (applySettings(saved) no TS)
        {
            let saved = settings.saved.lock().unwrap().clone();
            if !saved.is_empty() {
                let mut changes = Map::new();
                for (k, v) in &saved {
                    changes.insert(k.clone(), v.clone());
                }
                proxy.apply_settings_map(&changes);
            }
        }
        proxy.log_line_pub("info", &format!("Proxy iniciado com {} conexões.", sources_arc.lock().unwrap().len()), None, None);

        // resources + hub (segunda fase)
        if dashboard.is_some() {
            let weak = Arc::downgrade(&proxy);
            let runtime: Arc<dyn Fn() -> RuntimePoolSnapshot + Send + Sync> = Arc::new(move || {
                weak.upgrade().map(|p| p.runtime_snapshot()).unwrap_or(RuntimePoolSnapshot {
                    contexts_open: 0,
                    contexts_total: 0,
                    warm_pages: 0,
                    warm_pool_limit: 0,
                    in_flight: 0,
                    queued: 0,
                    flights: 0,
                    accounts: Vec::new(),
                })
            });
            let monitor = ResourceMonitor::new(runtime, 2_000, 90);
            *proxy.resources.lock().unwrap() = Some(monitor);
        }
        {
            let hub = proxy.build_backend_hub(&options);
            *hub_slot.lock().unwrap() = Some(hub);
        }
        proxy
    }

    fn build_backend_hub(self: &Arc<Self>, options: &HandlerOptions) -> Arc<BackendHub> {
        match &options.backend_hub {
            Some(HubOpt::Hub(hub)) => hub.clone(),
            Some(HubOpt::Options(opts)) => {
                let mut opts = (**opts).clone();
                if opts.state.is_none() {
                    opts.state = self.dashboard.as_ref().map(|d| d.state());
                }
                if opts.get_snapshots.is_none() {
                    let weak = Arc::downgrade(&self);
                    opts.get_snapshots = Some(Arc::new(move || {
                        weak.upgrade()
                            .map(|p| p.get_snapshots_value())
                            .unwrap_or(serde_json::json!({}))
                    }));
                }
                if opts.has_in_flight_generations.is_none() {
                    let flights = self.flights.clone();
                    opts.has_in_flight_generations = Some(Arc::new(move || flights.active_count() > 0));
                }
                BackendHub::new(opts)
            }
            None => {
                let mut opts = BackendHubOptions::default();
                opts.state = self.dashboard.as_ref().map(|d| d.state());
                opts.auto_spawn_host = Some(false);
                let weak = Arc::downgrade(&self);
                opts.get_snapshots = Some(Arc::new(move || {
                    weak.upgrade()
                        .map(|p| p.get_snapshots_value())
                        .unwrap_or(serde_json::json!({}))
                }));
                let flights = self.flights.clone();
                opts.has_in_flight_generations = Some(Arc::new(move || flights.active_count() > 0));
                BackendHub::new(opts)
            }
        }
    }

    pub fn backend_hub(&self) -> Option<Arc<BackendHub>> {
        self.backend_hub.lock().unwrap().clone()
    }

    pub fn log_line_pub(&self, level: &str, message: &str, account: Option<&str>, model: Option<AnyModel>) {
        log_line(&self.logs, &self.log_sequence, &self.backend_hub, self.dashboard.is_some(), level, message, account, model);
    }

    pub fn apply_settings_map(&self, changes: &Map<String, Value>) {
        self.settings.apply(changes);
        let limits = GateLimits {
            concurrency: {
                let v = self.settings.get_i64("concurrency");
                if v != 0 { Some(v) } else { None }
            },
            per_account: {
                let v = self.settings.get_i64("perAccount");
                if v != 0 { Some(v) } else { None }
            },
            per_model: self.settings.get_i64("perModel"),
            queue: self.settings.get_i64("queue"),
            queue_timeout_ms: self.settings.get_i64("queueTimeout"),
        };
        self.gate.configure(limits, self.settings.transport_order(), self.settings.transport_mode());
        self.vision.notify();
    }

    pub fn account_id(&self, index: usize) -> String {
        self.sources.lock().unwrap()[index].account_name(index)
    }

    pub fn read_setting_value(&self, id: LiveSetting) -> Option<String> {
        self.settings.read_setting(id, &process_env())
    }

    pub fn settings_fn(&self) -> SettingsFn {
        let settings = self.settings.clone();
        Arc::new(move |id: LiveSetting| settings.read_setting(id, &process_env()))
    }

    pub fn model_available(&self, model: AnyModel) -> bool {
        model_available_with(&self.sources, &self.removed, &self.gate, model)
    }

    pub fn available_models_list(&self) -> Vec<ModelId> {
        ModelId::all().into_iter().filter(|m| self.model_available(AnyModel::Playground(*m))).collect()
    }

    pub fn record_timing(&self, entry: &TimingEntry) {
        let state = self.dashboard.as_ref().map(|d| d.state());
        record_timing_with(state.as_deref(), entry);
    }

    pub fn pool_status(&self) -> Value {
        let snapshot = self.gate.snapshot();
        let sources = self.sources.lock().unwrap();
        let browsers = self.browsers.lock().unwrap();
        let removed = self.removed.lock().unwrap().clone();
        let mut accounts: Vec<Value> = Vec::new();
        for (index, source) in sources.iter().enumerate() {
            if removed.contains(&index) {
                continue;
            }
            let status = &snapshot.accounts[index];
            let mut account = Map::new();
            account.insert("id".to_string(), json!(source.account_name(index)));
            if !self.gate.transport_enabled(source.is_nvidia_api()) {
                account.insert("enabled".to_string(), json!(false));
            }
            match source {
                ProxySource::Browser { .. } => {
                    let state = browsers[index]
                        .as_ref()
                        .map(|b| match b.state() {
                            crate::proxy::transports::playground::BrowserStateKind::Open => "open",
                            crate::proxy::transports::playground::BrowserStateKind::Opening => "opening",
                            crate::proxy::transports::playground::BrowserStateKind::Closed => "closed",
                        })
                        .unwrap_or("closed");
                    account.insert("browser".to_string(), json!(state));
                }
                ProxySource::NvidiaApi(_) => {
                    account.insert("transport".to_string(), json!("nvidia-api"));
                }
            }
            account.insert("in_flight".to_string(), json!(status.in_flight));
            if let Some(latency) = status.latency_ms {
                account.insert("latency_ms".to_string(), json!(latency));
            }
            if status.available {
                account.insert("available".to_string(), json!(true));
            }
            accounts.push(Value::Object(account));
        }
        let mut pool = Map::new();
        pool.insert("queued".to_string(), json!(snapshot.queued));
        pool.insert("cooldown_ms".to_string(), json!(snapshot.cooldown_ms));
        pool.insert("accounts".to_string(), Value::Array(accounts));
        pool.insert("flights".to_string(), json!(self.flights.active_count()));
        Value::Object(pool)
    }

    pub fn configuration(&self, accounts_json: Option<&Value>) -> Vec<(String, String)> {
        let accounts: Vec<Value> = match accounts_json {
            Some(Value::Array(arr)) => arr.clone(),
            _ => self
                .pool_status()
                .get("accounts")
                .and_then(|a| a.as_array())
                .cloned()
                .unwrap_or_default(),
        };
        let id_of = |a: &Value| a.get("id").and_then(|v| v.as_str()).unwrap_or("").to_string();
        let is_api = |a: &Value| a.get("transport").and_then(|v| v.as_str()) == Some("nvidia-api");
        let keys: Vec<String> = accounts.iter().filter(|a| is_api(a)).map(id_of).collect();
        let profiles: Vec<String> = accounts.iter().filter(|a| !is_api(a)).map(id_of).collect();
        let limits = self.gate.limits();
        let base: Vec<(String, String)> = self.dashboard.as_ref().map(|d| d.configuration()).unwrap_or_default();
        let mut out = base;
        out.push(("Contas do Playground".to_string(), if profiles.is_empty() { "Nenhuma".to_string() } else { profiles.join(", ") }));
        out.push(("Chaves da API NVIDIA".to_string(), if keys.is_empty() { "Nenhuma".to_string() } else { keys.join(", ") }));
        out.push((
            "Origens para novas requisições".to_string(),
            self.settings.transport_mode().label().to_string(),
        ));
        out.push((
            "Prioridade de transporte".to_string(),
            if self.settings.transport_mode() == crate::proxy::config::TransportMode::Both {
                self.settings.transport_order().label().to_string()
            } else {
                "Origem exclusiva".to_string()
            },
        ));
        out.push(("Modelo padrão".to_string(), DEFAULT_MODEL.as_str().to_string()));
        let orch_config = self.orchestrator.get_config();
        out.push((
            "Orquestrador".to_string(),
            format!(
                "{} · {} modelos · janela {} s",
                orch_config.strategy.as_str(),
                orch_config.models.len(),
                (orch_config.response_timeout_ms as f64 / 1000.0).round() as i64
            ),
        ));
        out.push(("Concorrência global".to_string(), limits.0.to_string()));
        out.push(("Por modelo".to_string(), limits.2.to_string()));
        out.push((
            "Por conexão".to_string(),
            limits.3.map(|v| v.to_string()).unwrap_or_else(|| "Automática".to_string()),
        ));
        out.push(("Capacidade da fila".to_string(), limits.4.to_string()));
        out.push(("Prazo na fila".to_string(), format!("{} s", limits.5 / 1000)));
        out.push((
            "Abas pré-aquecidas".to_string(),
            crate::proxy::transports::playground::warm_pool_capacity(&self.settings_fn()).to_string(),
        ));
        out.push((
            "Mínimo de saída do GLM".to_string(),
            format!("{} tokens", self.settings.get_i64("glmMinOutputTokens")),
        ));
        out
    }

    pub fn runtime_snapshot(&self) -> RuntimePoolSnapshot {
        let gate_snap = self.gate.snapshot();
        let sources = self.sources.lock().unwrap();
        let browsers = self.browsers.lock().unwrap();
        let removed = self.removed.lock().unwrap().clone();
        let mut accounts: Vec<RuntimeAccountSnapshot> = Vec::new();
        let mut contexts_open = 0i64;
        let mut contexts_total = 0i64;
        let mut total_warm = 0i64;
        let mut total_in_flight = 0i64;
        for (index, source) in sources.iter().enumerate() {
            if removed.contains(&index) {
                continue;
            }
            let in_flight = gate_snap.accounts.get(index).map(|a| a.in_flight).unwrap_or(0);
            total_in_flight += in_flight;
            match source {
                ProxySource::NvidiaApi(_) => {
                    accounts.push(RuntimeAccountSnapshot {
                        id: source.account_name(index),
                        transport: RuntimeTransport::NvidiaApi,
                        browser: BrowserState::Api,
                        open_pages: 0,
                        warm_pages: 0,
                        in_flight,
                    });
                }
                ProxySource::Browser { .. } => {
                    contexts_total += 1;
                    let lifecycle = browsers[index].clone();
                    let state = lifecycle
                        .as_ref()
                        .map(|b| match b.state() {
                            crate::proxy::transports::playground::BrowserStateKind::Open => BrowserState::Open,
                            crate::proxy::transports::playground::BrowserStateKind::Opening => BrowserState::Opening,
                            crate::proxy::transports::playground::BrowserStateKind::Closed => BrowserState::Closed,
                        })
                        .unwrap_or(BrowserState::Closed);
                    if state == BrowserState::Open {
                        contexts_open += 1;
                    }
                    let open_pages = lifecycle.as_ref().map(|b| b.pages_count()).unwrap_or(0);
                    let warm_pages = lifecycle.as_ref().map(|b| b.warm_pages()).unwrap_or(0);
                    total_warm += warm_pages;
                    accounts.push(RuntimeAccountSnapshot {
                        id: source.account_name(index),
                        transport: RuntimeTransport::Playground,
                        browser: state,
                        open_pages,
                        warm_pages,
                        in_flight,
                    });
                }
            }
        }
        RuntimePoolSnapshot {
            contexts_open,
            contexts_total,
            warm_pages: total_warm,
            warm_pool_limit: crate::proxy::transports::playground::warm_pool_capacity(&self.settings_fn()),
            in_flight: total_in_flight,
            queued: gate_snap.queued,
            flights: self.flights.active_count() as i64,
            accounts,
        }
    }

    /// Sinal de parada corrente de uma conta do gate (cresce sob demanda se
    /// as fontes mudarem depois do build).
    pub fn account_stop_signal(&self, index: usize) -> AbortSignal {
        let mut stops = self.account_stop.lock().unwrap();
        if index >= stops.len() {
            stops.resize_with(index + 1, AbortSignal::new);
        }
        stops[index].clone()
    }

    /// Interrompe o processamento em andamento de um perfil: aborta o sinal
    /// de parada corrente da conta (gerações orquestradas em andamento) e
    /// os voos diretos presos à conta no gate. Pedidos novos seguem com um
    /// sinal novo, não abortado.
    pub fn stop_account(&self, id: &str) -> Result<Value, String> {
        let removed = self.removed.lock().unwrap().clone();
        let index = {
            let sources = self.sources.lock().unwrap();
            sources
                .iter()
                .enumerate()
                .find(|(i, s)| !removed.contains(i) && s.account_name(*i) == id)
                .map(|(i, _)| i)
        }
        .ok_or_else(|| format!("Perfil não encontrado: {id}"))?;
        let reason = UpstreamError::new(499, "Processamento interrompido pelo painel.".to_string());
        let flights_aborted = self.flights.abort_for_index(index, reason.clone());
        let current = {
            let mut stops = self.account_stop.lock().unwrap();
            if index >= stops.len() {
                stops.resize_with(index + 1, AbortSignal::new);
            }
            let current = stops[index].clone();
            stops[index] = AbortSignal::new();
            current
        };
        current.abort_with(Some(reason));
        if let Some(hub) = self.backend_hub() {
            hub.schedule_snapshot_push();
        }
        Ok(json!({
            "ok": true,
            "id": id,
            "index": index,
            "flights_aborted": flights_aborted,
        }))
    }

    pub fn state_snapshot(&self) -> Value {
        let pool = self.pool_status();
        let pool_accounts = pool.get("accounts").and_then(|a| a.as_array()).cloned().unwrap_or_default();
        let accounts: Vec<Value> = pool_accounts
            .iter()
            .map(|account| {
                let mut merged = account.as_object().cloned().unwrap_or_default();
                if let Some(store) = &self.live_chats {
                    let id = account.get("id").and_then(|v| v.as_str()).unwrap_or("");
                    let activity = store.account_activity(id);
                    let activity_value = serde_json::to_value(&activity).unwrap_or(Value::Null);
                    if let Some(obj) = activity_value.as_object() {
                        for (k, v) in obj {
                            merged.insert(k.clone(), v.clone());
                        }
                    }
                }
                Value::Object(merged)
            })
            .collect();
        let profiles: Vec<String> = self.dashboard.as_ref().map(|d| d.list_accounts()).unwrap_or_default();
        let mut identities = Map::new();
        if self.dashboard.is_some() {
            for id in &profiles {
                let value = self.cached_identity(id);
                identities.insert(id.clone(), serde_json::to_value(&value).unwrap_or(Value::Null));
            }
        }
        let mut out = pool.as_object().cloned().unwrap_or_default();
        out.insert("accounts".to_string(), Value::Array(accounts));
        out.insert(
            "configuration".to_string(),
            Value::Array(
                self.configuration(Some(&pool.get("accounts").cloned().unwrap_or(Value::Null)))
                    .into_iter()
                    .map(|(k, v)| json!([k, v]))
                    .collect(),
            ),
        );
        out.insert("settings".to_string(), Value::Array(self.settings.settings_list()));
        if self.dashboard.as_ref().and_then(|d| d.browser_settings()).is_some() {
            out.insert("browserEngine".to_string(), json!("chromium"));
        }
        out.insert("profiles".to_string(), json!(profiles));
        out.insert("identities".to_string(), Value::Object(identities));
        out.insert(
            "usage".to_string(),
            self.dashboard.as_ref().map(|d| d.state().usage()).unwrap_or_default().into_iter().collect::<Vec<Value>>().into(),
        );
        out.insert(
            "mascots".to_string(),
            self.dashboard.as_ref().map(|d| d.state().mascots()).unwrap_or_default().into(),
        );
        Value::Object(out)
    }

    fn cached_identity(&self, id: &str) -> Option<AccountIdentity> {
        let now = now_ms();
        {
            let cache = self.identity_cache.lock().unwrap();
            if let Some((at, value)) = cache.get(id) {
                if now - *at < 5_000 {
                    return value.clone();
                }
            }
        }
        let value = self.dashboard.as_ref().and_then(|d| d.identity(id));
        self.identity_cache.lock().unwrap().insert(id.to_string(), (now, value.clone()));
        value
    }

    pub fn get_snapshots_value(&self) -> Value {
        let mut out = Map::new();
        out.insert("state".to_string(), self.state_snapshot());
        if let Some(resources) = self.resources.lock().unwrap().clone() {
            out.insert("resources".to_string(), serde_json::to_value(resources.snapshot()).unwrap_or(Value::Null));
        }
        let telemetry = self
            .dashboard
            .as_ref()
            .map(|d| d.state().telemetry())
            .unwrap_or_else(|| json!({"totals": {}, "models": [], "daily": [], "items": [], "runs": [], "events": []}));
        out.insert("telemetry".to_string(), telemetry);
        out.insert(
            "orchestrator".to_string(),
            serde_json::to_value(self.orchestrator.snapshot(&self.available_models_list(), &|m| self.gate.has_available_slot(AnyModel::Playground(m)), *self.benchmark_running.lock().unwrap(), now_ms()))
                .unwrap_or(Value::Null),
        );
        out.insert(
            "logs".to_string(),
            json!({"logs": serde_json::to_value(self.logs.lock().unwrap().clone()).unwrap_or(Value::Null)}),
        );
        Value::Object(out)
    }

    pub async fn lookup_model_metadata(&self, model: ModelId, force: bool) -> ModelMetadata {
        let _ = model;
        let meta = self
            .metadata
            .metadata(adapter(model.as_str()).map(|a| a.page).unwrap_or(""), force)
            .await;
        self.vision.update_target_metadata(model, &meta);
        meta
    }

    pub async fn apply_vision_if_needed(&self, model: ModelId, base_payload: Value, signal: &AbortSignal) -> Result<Value, UpstreamError> {
        let payload = self.bridge_vision_if_needed(model, base_payload, signal).await?;
        let messages = match payload.get("messages").and_then(|m| m.as_array()) {
            Some(m) => m.clone(),
            None => return Ok(payload),
        };
        let cached_len = self
            .metadata
            .cached(adapter(model.as_str()).map(|a| a.page).unwrap_or(""))
            .and_then(|m| m.context_length);
        let requested_output = [
            payload.get("max_tokens").and_then(|v| v.as_i64()).unwrap_or(0),
            payload.get("max_completion_tokens").and_then(|v| v.as_i64()).unwrap_or(0),
        ]
        .into_iter()
        .max()
        .unwrap_or(0)
        .max(0);
        let sanitized = sanitize_tool_messages(&messages);
        let report = optimize_context_messages(
            &sanitized,
            &OptimizeOptions {
                tools: payload.get("tools").cloned(),
                model_context_length: cached_len,
                requested_output: Some(requested_output),
                ..Default::default()
            },
        );
        if report.compacted {
            self.log_line_pub(
                "info",
                &format!(
                    "Contexto otimizado ({}): {} -> {} tokens{}",
                    report.stage.as_str(),
                    report.tokens_before,
                    report.tokens_after,
                    if report.dropped_messages > 0 {
                        format!(", {} mensagens antigas omitidas", report.dropped_messages)
                    } else {
                        String::new()
                    }
                ),
                None,
                Some(AnyModel::Playground(model)),
            );
        }
        let final_messages = if report.dropped_messages > 0 {
            sanitize_tool_messages(&report.messages)
        } else {
            report.messages.clone()
        };
        let mut out = payload.as_object().cloned().unwrap_or_default();
        out.insert("messages".to_string(), Value::Array(final_messages));
        Ok(Value::Object(out))
    }

    async fn bridge_vision_if_needed(&self, model: ModelId, base_payload: Value, signal: &AbortSignal) -> Result<Value, UpstreamError> {
        let messages = base_payload.get("messages").cloned().unwrap_or(Value::Null);
        if !vision_images::has_images_in_messages(&messages) {
            return Ok(base_payload);
        }
        if !self.vision.get_config().enabled {
            return Ok(base_payload);
        }
        let mut supports = resolve_supports_vision(model.as_str(), None);
        if supports.is_none() && self.vision.get_model_policy(model) != crate::proxy::vision::VisionModelPolicy::Native {
            supports = resolve_supports_vision(model.as_str(), self.lookup_model_metadata(model, false).await.supports_vision);
        }
        if !self.vision.needs_bridge(model, supports) {
            return Ok(base_payload);
        }
        let messages_arr = messages.as_array().cloned().unwrap_or_default();
        let bridged = self.vision.bridge_messages(model, messages_arr, signal).await?;
        if bridged.described_images > 0 {
            self.log_line_pub(
                "info",
                &format!(
                    "Visão descreveu {} imagem(ns) ({} cache, {} ms)",
                    bridged.described_images, bridged.cache_hits, bridged.total_vision_ms
                ),
                None,
                Some(AnyModel::Playground(model)),
            );
        }
        let mut out = base_payload.as_object().cloned().unwrap_or_default();
        out.insert("messages".to_string(), Value::Array(bridged.messages));
        Ok(Value::Object(out))
    }

    pub fn prepare_model_payload(&self, base_input: &Value, model: ModelId) -> Result<Value, UpstreamError> {
        let mut payload = base_input.as_object().cloned().unwrap_or_default();
        payload.insert("model".to_string(), json!(model.as_str()));
        payload.insert("stream".to_string(), json!(true));
        if model == ModelId::Minimax {
            if let Some(messages) = payload.get("messages").and_then(|m| m.as_array()).cloned() {
                let moved = vision_images::move_tool_images_to_user(&messages);
                let mut excess = vision_images::count_images_in_messages(&Value::Array(moved.clone())) as i64 - 8;
                let mapped: Vec<Value> = moved
                    .iter()
                    .map(|message| {
                        let Some(content) = message.get("content").and_then(|c| c.as_array()) else {
                            return message.clone();
                        };
                        if excess <= 0 {
                            return message.clone();
                        }
                        let new_content: Vec<Value> = content
                            .iter()
                            .map(|part| {
                                if excess <= 0 || vision_images::extract_image_url(part).is_none() {
                                    return part.clone();
                                }
                                excess -= 1;
                                json!({"type": "text", "text": "[Imagem anterior omitida pelo limite de imagens do MiniMax]"})
                            })
                            .collect();
                        let mut msg = message.as_object().cloned().unwrap_or_default();
                        msg.insert("content".to_string(), Value::Array(new_content));
                        Value::Object(msg)
                    })
                    .collect();
                payload.insert("messages".to_string(), Value::Array(mapped));
            }
        }
        if model == ModelId::Glm {
            if payload.get("reasoning_effort") != Some(&json!("none")) {
                payload.insert("reasoning_effort".to_string(), json!("low"));
            }
            let limits: Vec<&Value> = [payload.get("max_tokens"), payload.get("max_completion_tokens")]
                .into_iter()
                .flatten()
                .filter(|v| !v.is_null())
                .collect();
            if limits.iter().any(|v| {
                v.as_i64().map(|n| n <= 0 || n.abs() > 9_007_199_254_740_991).unwrap_or(true)
            }) {
                return Err(UpstreamError::new(400, "O limite de saída deve ser um inteiro positivo.".to_string()));
            }
            let glm_min = self.settings.get_i64("glmMinOutputTokens");
            let max_limit = limits.iter().filter_map(|v| v.as_i64()).max().unwrap_or(0);
            payload.insert("max_tokens".to_string(), json!(glm_min.max(max_limit)));
            payload.shift_remove("max_completion_tokens");
        }
        let has_tools = base_input.get("tools").and_then(|t| t.as_array()).map(|a| !a.is_empty()).unwrap_or(false);
        if !has_tools {
            payload.shift_remove("tools");
            payload.shift_remove("tool_choice");
        }
        Ok(Value::Object(payload))
    }

    pub async fn warm_metadata(&self) {
        for model in ModelId::all() {
            let _ = self.lookup_model_metadata(model, false).await;
        }
    }

    pub async fn warm(&self) -> Result<(), String> {
        if !self.gate.transport_enabled(false)
            || (self.gate.transport_enabled(true)
                && self.settings.transport_order() == crate::proxy::config::TransportOrder::Api
                && self.sources.lock().unwrap().iter().any(|s| match s {
                    ProxySource::NvidiaApi(src) => src.models.contains(&DEFAULT_MODEL),
                    _ => false,
                }))
        {
            return Ok(());
        }
        let capacity = crate::proxy::transports::playground::warm_pool_capacity(&self.settings_fn());
        let targets: Vec<Arc<BrowserLifecycle>> = self
            .browsers
            .lock()
            .unwrap()
            .iter()
            .filter_map(|b| b.clone())
            .take(capacity.max(0) as usize)
            .collect();
        for lifecycle in targets {
            let lease = lifecycle.acquire(&AbortSignal::new()).await?;
            crate::proxy::transports::playground::warm_page(&lease.context, AnyModel::Playground(DEFAULT_MODEL), None, &self.settings_fn());
            lease.release();
        }
        Ok(())
    }

    pub async fn close(&self) {
        self.admin_signal.abort();
        self.flights.close();
        if let Some(resources) = self.resources.lock().unwrap().clone() {
            resources.close();
        }
        if let Some(hub) = self.backend_hub() {
            hub.close(!self.supervisor_token.is_empty()).await;
        }
        let browsers: Vec<Option<Arc<BrowserLifecycle>>> = self.browsers.lock().unwrap().clone();
        for browser in browsers.into_iter().flatten() {
            browser.close().await;
        }
        if let Some(cb) = &self.on_close {
            cb().await;
        }
    }

    pub fn record_timing_entry(&self, entry: &TimingEntry) {
        self.record_timing(entry);
    }
}

fn model_available_with(
    sources: &Arc<Mutex<Vec<ProxySource>>>,
    removed: &Arc<Mutex<std::collections::HashSet<usize>>>,
    gate: &Gate,
    model: AnyModel,
) -> bool {
    let removed = removed.lock().unwrap().clone();
    let sources = sources.lock().unwrap();
    sources.iter().enumerate().any(|(index, source)| {
        if removed.contains(&index) || !gate.transport_enabled(source.is_nvidia_api()) {
            return false;
        }
        match source {
            ProxySource::NvidiaApi(src) => match model {
                AnyModel::Vision(_) => true,
                AnyModel::Playground(m) => src.models.contains(&m),
            },
            ProxySource::Browser { .. } => model.as_str() != "google/paligemma",
        }
    })
}

fn prewarm_next(
    gate: &Gate,
    sources: &Arc<Mutex<Vec<ProxySource>>>,
    browsers: &Arc<Mutex<Vec<Option<Arc<BrowserLifecycle>>>>>,
    settings: &SettingsFn,
    active_index: usize,
    model: AnyModel,
) {
    if crate::proxy::transports::playground::warm_pool_capacity(settings) <= 1 {
        return;
    }
    let snapshot = gate.snapshot();
    let total = sources.lock().unwrap().len();
    if total <= 1 {
        return;
    }
    for offset in 1..total {
        let candidate = (active_index + offset) % total;
        let in_flight = snapshot.accounts.get(candidate).map(|a| a.in_flight).unwrap_or(0);
        let is_api = sources.lock().unwrap()[candidate].is_nvidia_api();
        if is_api || in_flight > 0 {
            continue;
        }
        let Some(lifecycle) = browsers.lock().unwrap()[candidate].clone() else {
            continue;
        };
        let settings2 = settings.clone();
        tokio::spawn(async move {
            if let Ok(lease) = lifecycle.acquire(&AbortSignal::new()).await {
                if !crate::proxy::transports::playground::has_warm_page(&lease.context) {
                    crate::proxy::transports::playground::warm_page(&lease.context, model, None, &settings2);
                }
                lease.release();
            }
        });
        return;
    }
}

pub fn is_client_rejection(error: &UpstreamError) -> bool {
    classify(error) == FailureKind::Client && error.status() != 413
}

pub async fn _unused_async() {}
