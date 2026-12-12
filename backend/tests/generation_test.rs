use futures::StreamExt;
use novidia_backend::dashboard_state::{open_dashboard_state, DashboardState};
use novidia_backend::models::{AnyModel, ModelId};
use novidia_backend::proxy::errors::{FailureKind, UpstreamError};
use novidia_backend::proxy::generation::*;
use novidia_backend::proxy::gate::Gate;
use novidia_backend::proxy::signal::AbortSignal;
use novidia_backend::proxy::types::{Step, TimingBreakdown, TimingPageMode};
use serde_json::json;
use std::collections::HashMap;
use std::path::Path;
use std::pin::Pin;
use std::sync::{Arc, Mutex};

fn stream_of(steps: Vec<Result<Step, UpstreamError>>) -> StepStream {
    Box::pin(futures::stream::iter(steps))
}

fn make_deps(
    upstream: Arc<dyn Fn(usize, AnyModel, serde_json::Value, AbortSignal) -> Pin<Box<dyn std::future::Future<Output = Result<StepStream, UpstreamError>> + Send>> + Send + Sync>,
    state: Option<Arc<DashboardState>>,
    policy_override: Option<HashMap<FailureKind, PolicyOverride>>,
) -> GenerationDeps {
    let gate = Gate::new(None, 99, 10, 500, vec![false], Box::new(|_, _| true), None, None);
    let mut policy = GenerationDeps::default_policy();
    if let Some(o) = policy_override {
        for (k, v) in o {
            let e = policy.get(&k).copied().unwrap();
            policy.insert(k, novidia_backend::proxy::errors::FailurePolicy {
                tries: v.tries.unwrap_or(e.tries),
                base_ms: v.base_ms.unwrap_or(e.base_ms),
                cooldown429_ms: v.cooldown429_ms.or(e.cooldown429_ms),
            });
        }
    }
    GenerationDeps {
        account_id: Arc::new(|_| "conta-1".to_string()),
        gate,
        live_chats: None,
        log: Arc::new(|_, _, _, _| {}),
        pending_calls: Arc::new(Mutex::new(HashMap::new())),
        policy,
        state,
        show_glm_reasoning: Arc::new(|| true),
        rotate_device: None,
        transport: Arc::new(|_| TransportKind::Playground),
        upstream,
    }
}

async fn lease_for(deps: &GenerationDeps) -> novidia_backend::proxy::gate::GateLease {
    let sig = AbortSignal::new();
    deps.gate.enter(AnyModel::Playground(ModelId::Minimax), &sig).await.unwrap()
}

#[tokio::test]
async fn runner_combina_timestamps_no_sucesso_e_na_falha() {
    let state = Arc::new(open_dashboard_state(Path::new(":memory:")));
    let attempt = Arc::new(Mutex::new(0));
    let attempt2 = attempt.clone();
    let upstream: Arc<dyn Fn(usize, AnyModel, serde_json::Value, AbortSignal) -> Pin<Box<dyn std::future::Future<Output = Result<StepStream, UpstreamError>> + Send>> + Send + Sync> =
        Arc::new(move |_, _, _, _| {
            let attempt3 = attempt2.clone();
            Box::pin(async move {
                let n = {
                    let mut a = attempt3.lock().unwrap();
                    *a += 1;
                    *a
                };
                if n == 1 {
                    Ok(stream_of(vec![
                        Ok(Step::Timing { timing: TimingBreakdown {
                            page_mode: Some(TimingPageMode::Recycled),
                            page_prep_ms: Some(14),
                            submit_ms: Some(38),
                            dispatch_ms: Some(165),
                            upstream_wait_ms: Some(210),
                            http_status: Some(200),
                            ..Default::default()
                        }}),
                        Ok(Step::Meta { status: 200, headers: vec![("content-type".into(), "text/event-stream".into())] }),
                        Ok(Step::Event { event: json!({"choices": [{"index": 0, "delta": {"content": "olá"}}]}) }),
                        Ok(Step::Event { event: json!({"choices": [{"index": 0, "delta": {}, "finish_reason": "stop"}], "usage": {"prompt_tokens": 12, "completion_tokens": 3}}) }),
                    ]))
                } else {
                    Ok(stream_of(vec![
                        Ok(Step::Timing { timing: TimingBreakdown {
                            page_mode: Some(TimingPageMode::Cold),
                            page_prep_ms: Some(420),
                            submit_ms: Some(55),
                            dispatch_ms: Some(300),
                            http_status: Some(504),
                            ..Default::default()
                        }}),
                        Err(UpstreamError::new(504, "timeout simulado".into())),
                    ]))
                }
            })
        });
    let deps = make_deps(upstream, Some(state.clone()), None);
    let completed = Arc::new(Mutex::new(None::<TimingBreakdown>));
    let completed2 = completed.clone();
    let options = RunOptions {
        queue_ms: Some(25),
        on_complete: Some(Arc::new(move |m| *completed2.lock().unwrap() = Some(m.timing.clone()))),
        ..Default::default()
    };
    let lease = lease_for(&deps).await;
    let completion = run_generation(&deps, std::sync::Arc::new(lease), AnyModel::Playground(ModelId::Minimax), json!({"messages": [{"role": "user", "content": "oi"}], "stream": true}), AbortSignal::new(), Some(Arc::new(|_| true)), None, &options).await.unwrap();
    assert!(completion.complete());
    let ct = completed.lock().unwrap().clone().unwrap();
    assert_eq!(ct.queue_ms, Some(25));
    assert_eq!(ct.page_mode, Some(TimingPageMode::Recycled));
    assert_eq!(ct.page_prep_ms, Some(14));
    assert_eq!(ct.submit_ms, Some(38));
    assert_eq!(ct.dispatch_ms, Some(165));
    assert_eq!(ct.upstream_wait_ms, Some(210));
    assert_eq!(ct.http_status, Some(200));
    assert!(ct.first_byte_ms.unwrap() >= 0);
    assert!(ct.stream_ms.unwrap() >= 0);
    assert!(ct.total_ms.unwrap() >= 25);

    // falha: stall com tries=1 via override de policy da rodada
    let deps2 = make_deps(
        {
            let attempt2 = attempt.clone();
            Arc::new(move |_, _, _, _| {
                let attempt3 = attempt2.clone();
                Box::pin(async move {
                    let mut a = attempt3.lock().unwrap();
                    *a += 1;
                    Ok(stream_of(vec![
                        Ok(Step::Timing { timing: TimingBreakdown {
                            page_mode: Some(TimingPageMode::Cold),
                            page_prep_ms: Some(420),
                            submit_ms: Some(55),
                            dispatch_ms: Some(300),
                            http_status: Some(504),
                            ..Default::default()
                        }}),
                        Err(UpstreamError::new(504, "timeout simulado".into())),
                    ]))
                })
            })
        },
        Some(state.clone()),
        Some(HashMap::from([(FailureKind::Stall, PolicyOverride { tries: Some(1), base_ms: Some(1), cooldown429_ms: None })])),
    );
    let failed = Arc::new(Mutex::new(None::<TimingBreakdown>));
    let failed2 = failed.clone();
    let options2 = RunOptions {
        queue_ms: Some(9),
        on_failure: Some(Arc::new(move |info| *failed2.lock().unwrap() = Some(info.timing.clone()))),
        ..Default::default()
    };
    let lease2 = lease_for(&deps2).await;
    let err = run_generation(&deps2, std::sync::Arc::new(lease2), AnyModel::Playground(ModelId::Minimax), json!({"messages": [{"role": "user", "content": "oi"}]}), AbortSignal::new(), None, None, &options2).await.unwrap_err();
    assert_eq!(err.message(), "timeout simulado");
    let ft = failed.lock().unwrap().clone().unwrap();
    assert_eq!(ft.queue_ms, Some(9));
    assert_eq!(ft.page_mode, Some(TimingPageMode::Cold));
    assert_eq!(ft.page_prep_ms, Some(420));
    assert_eq!(ft.http_status, Some(504));
}

#[tokio::test]
async fn repete_quando_token_captcha_recusado() {
    let calls = Arc::new(Mutex::new(0));
    let calls2 = calls.clone();
    let upstream: Arc<dyn Fn(usize, AnyModel, serde_json::Value, AbortSignal) -> Pin<Box<dyn std::future::Future<Output = Result<StepStream, UpstreamError>> + Send>> + Send + Sync> =
        Arc::new(move |_, _, _, _| {
            let calls3 = calls2.clone();
            Box::pin(async move {
                let n = {
                    let mut c = calls3.lock().unwrap();
                    *c += 1;
                    *c
                };
                if n == 1 {
                    Ok(stream_of(vec![
                        Ok(Step::Meta { status: 400, headers: vec![] }),
                        Ok(Step::Event { event: json!({"error": {"message": "captcha token is invalid"}}) }),
                    ]))
                } else {
                    Ok(stream_of(vec![
                        Ok(Step::Meta { status: 200, headers: vec![] }),
                        Ok(Step::Event { event: json!({"choices": [{"index": 0, "delta": {"content": "ok"}, "finish_reason": "stop"}]}) }),
                    ]))
                }
            })
        });
    let deps = make_deps(upstream, None, None);
    let lease = lease_for(&deps).await;
    let completion = run_generation(&deps, std::sync::Arc::new(lease), AnyModel::Playground(ModelId::Minimax), json!({"messages": []}), AbortSignal::new(), None, None, &RunOptions::default()).await.unwrap();
    assert!(completion.complete());
    assert_eq!(*calls.lock().unwrap(), 2);
}

#[tokio::test]
async fn glm_sem_saida_repete_com_orcamento_maior() {
    let seen_max_tokens = Arc::new(Mutex::new(Vec::new()));
    let seen2 = seen_max_tokens.clone();
    let upstream: Arc<dyn Fn(usize, AnyModel, serde_json::Value, AbortSignal) -> Pin<Box<dyn std::future::Future<Output = Result<StepStream, UpstreamError>> + Send>> + Send + Sync> =
        Arc::new(move |_, _, payload, _| {
            let seen3 = seen2.clone();
            Box::pin(async move {
                seen3.lock().unwrap().push(payload.get("max_tokens").and_then(|v| v.as_i64()).unwrap_or(0));
                Ok(stream_of(vec![
                    Ok(Step::Meta { status: 200, headers: vec![] }),
                    Ok(Step::Event { event: json!({"choices": [{"index": 0, "delta": {}, "finish_reason": "length"}], "usage": {"prompt_tokens": 1, "completion_tokens": 1}}) }),
                ]))
            })
        });
    let deps = make_deps(upstream, None, None);
    let lease = lease_for(&deps).await;
    let err = run_generation(
        &deps,
        std::sync::Arc::new(lease),
        AnyModel::Playground(ModelId::Glm),
        json!({"messages": [], "max_tokens": 100}),
        AbortSignal::new(),
        Some(Arc::new(|_| true)),
        None,
        &RunOptions::default(),
    )
    .await
    .unwrap_err();
    assert_eq!(err.status(), 502);
    assert!(err.message().contains("GLM atingiu o limite de saída"));
    let seen = seen_max_tokens.lock().unwrap();
    assert_eq!(seen.len(), 2, "primeira tentativa + retry com orçamento");
    assert_eq!(seen[1], 32_768.min(16_384.max(200)), "budget = min(32768, max(16384, 2*100))");
}

#[tokio::test]
async fn conclui_quando_finish_chega_mesmo_com_stream_aberto() {
    // O transporte pode manter o canal aberto depois do finish_reason
    // (clones do canal em closures na página). A geração precisa encerrar
    // pela conclusão, não pelo fim do stream.
    let upstream: Arc<dyn Fn(usize, AnyModel, serde_json::Value, AbortSignal) -> Pin<Box<dyn std::future::Future<Output = Result<StepStream, UpstreamError>> + Send>> + Send + Sync> =
        Arc::new(move |_, _, _, _| {
            Box::pin(async move {
                Ok(Box::pin(
                    futures::stream::iter(vec![
                        Ok(Step::Meta { status: 200, headers: vec![] }),
                        Ok(Step::Event { event: json!({"choices": [{"index": 0, "delta": {"content": "4"}}]}) }),
                        Ok(Step::Event { event: json!({"choices": [{"index": 0, "delta": {}, "finish_reason": "stop"}], "usage": {"prompt_tokens": 29, "completion_tokens": 3}}) }),
                    ])
                    .chain(futures::stream::pending()),
                ) as StepStream)
            })
        });
    let deps = make_deps(upstream, None, None);
    let lease = lease_for(&deps).await;
    let result = tokio::time::timeout(
        std::time::Duration::from_secs(15),
        run_generation(
            &deps,
            std::sync::Arc::new(lease),
            AnyModel::Playground(ModelId::Glm),
            json!({"messages": [{"role": "user", "content": "Quanto é 2 + 2?"}]}),
            AbortSignal::new(),
            None,
            None,
            &RunOptions::default(),
        ),
    )
    .await
    .expect("geração travou esperando o fim do stream após o finish_reason");
    let completion = result.expect("geração deveria concluir");
    assert!(completion.complete());
    assert_eq!(
        deps.gate.snapshot().accounts.first().map(|a| a.in_flight),
        Some(0),
        "lease liberado ao concluir"
    );
}

#[tokio::test]
async fn cancellation_interrupts_silent_upstream_after_first_delta() {
    let deps = make_deps(Arc::new(|_, _, _, _| Box::pin(async {
        Ok(Box::pin(futures::stream::iter([
            Ok(Step::Meta { status: 200, headers: vec![] }),
            Ok(Step::Event { event: json!({"choices":[{"index":0,"delta":{"content":"partial"}}]}) }),
        ]).chain(futures::stream::pending())) as StepStream)
    })), None, None);
    let lease = Arc::new(lease_for(&deps).await);
    let stop = AbortSignal::new();
    let signal = AbortSignal::any(&[AbortSignal::any(&[stop.clone()])]);
    let result = tokio::time::timeout(std::time::Duration::from_secs(2), run_generation(
        &deps, lease.clone(), AnyModel::Playground(ModelId::Glm),
        json!({"messages":[]}), signal, Some(Arc::new(move |_| {
            stop.abort();
            true
        })), None, &RunOptions::default(),
    )).await.expect("cancellation must not wait for another chunk");
    assert_eq!(result.unwrap_err().status(), 499);
    assert_eq!(deps.gate.snapshot().accounts[0].in_flight, 0);
}

#[tokio::test]
async fn cancellation_during_retry_clears_dashboard_activity() {
    use novidia_backend::proxy::live_chats::LiveChatStore;
    let mut deps = make_deps(Arc::new(|_, _, _, _| Box::pin(async {
        Err(UpstreamError::new(502, "temporary failure".into()))
    })), None, None);
    let chats = Arc::new(LiveChatStore::new());
    deps.live_chats = Some(chats.clone());
    let signal = AbortSignal::new();
    let stop = signal.clone();
    deps.log = Arc::new(move |_, message, _, _| {
        if message.starts_with("Nova tentativa") {
            stop.abort();
        }
    });
    let lease = Arc::new(lease_for(&deps).await);
    let result = run_generation(
        &deps, lease, AnyModel::Playground(ModelId::Minimax),
        json!({"messages":[]}), signal, None, None, &RunOptions::default(),
    ).await;
    assert_eq!(result.unwrap_err().status(), 499);
    let activity = chats.account_activity("conta-1");
    assert!(activity.latest_chat_id.is_some());
    assert!(activity.active_chat_id.is_none());
    assert_eq!(deps.gate.snapshot().accounts[0].in_flight, 0);
}
