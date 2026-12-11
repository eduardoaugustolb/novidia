use novidia_backend_rust::dashboard_state::open_dashboard_state;
use novidia_backend_rust::models::{ModelId, VisionModelId};
use novidia_backend_rust::proxy::errors::UpstreamError;
use novidia_backend_rust::proxy::signal::AbortSignal;
use novidia_backend_rust::proxy::vision::*;
use serde_json::{json, Value};
use std::path::Path;
use std::sync::{Arc, Mutex};

struct FakeInvoker {
    now: Arc<Mutex<i64>>,
    calls: Arc<Mutex<Vec<(VisionModelId, Value)>>>,
    fail_paligemma: Arc<Mutex<bool>>,
    cache_enabled_note: (),
}

#[async_trait::async_trait]
impl VisionInvoker for FakeInvoker {
    async fn invoke(
        &self,
        model: VisionModelId,
        payload: Value,
        _signal: AbortSignal,
    ) -> Result<VisionInvokeResult, UpstreamError> {
        self.calls.lock().unwrap().push((model, payload));
        match model {
            VisionModelId::PaliGemma => {
                if *self.fail_paligemma.lock().unwrap() {
                    return Err(UpstreamError::new(503, "Upstream 503".into()));
                }
                *self.now.lock().unwrap() += 80;
                Ok(VisionInvokeResult {
                    text: "Descrição rápida do PaliGemma".into(),
                    ttft_ms: Some(35),
                    duration_ms: 80,
                    account: Some("NVIDIA_API_KEY".into()),
                    transport: Some("nvidia-api".into()),
                })
            }
            VisionModelId::NemotronOmni => {
                *self.now.lock().unwrap() += 420;
                Ok(VisionInvokeResult {
                    text: "Descrição detalhada do Nemotron".into(),
                    ttft_ms: Some(180),
                    duration_ms: 420,
                    account: Some("pg1".into()),
                    transport: Some("playground".into()),
                })
            }
        }
    }
}

#[tokio::test]
async fn roteamento_fastest_failover_e_oversize() {
    let state = Arc::new(open_dashboard_state(Path::new(":memory:")));
    let now = Arc::new(Mutex::new(1_000_000i64));
    let now2 = now.clone();
    let calls = Arc::new(Mutex::new(Vec::new()));
    let fail_paligemma = Arc::new(Mutex::new(false));
    let invoker = Arc::new(FakeInvoker {
        now: now.clone(),
        calls: calls.clone(),
        fail_paligemma: fail_paligemma.clone(),
        cache_enabled_note: (),
    });
    let manager = VisionManager::new(
        Some(state),
        Some(&json!({"strategy": "fastest", "exploreEvery": 0, "cacheEnabled": false, "circuitBreakerFailures": 2})),
        Arc::new(|_| true),
        Some(invoker),
        Arc::new(ReqwestImageFetcher::new()),
        Arc::new(move || *now2.lock().unwrap()),
    )
    .unwrap();

    let small = SAMPLE_BENCHMARK_IMAGE_DATA_URL;
    // sonda inicial mede os dois modelos
    let mut probed = Vec::new();
    for _ in 0..2 {
        let out = manager
            .describe_single_image(small, "O que há?", &AbortSignal::new(), Some(ModelId::Glm), "bridge", false)
            .await
            .unwrap();
        probed.push(out.vision_model);
    }
    assert_ne!(probed[0], probed[1], "sonda mede ambos: {probed:?}");
    assert!(probed.contains(&VisionModelId::PaliGemma) && probed.contains(&VisionModelId::NemotronOmni));

    // fastest: PaliGemma vence; payload traz image_url como string (formato PaliGemma)
    let third = manager
        .describe_single_image(small, "Tela", &AbortSignal::new(), None, "bridge", false)
        .await
        .unwrap();
    assert_eq!(third.vision_model, VisionModelId::PaliGemma);
    {
        let calls = calls.lock().unwrap();
        let (_m, payload) = calls.last().unwrap();
        assert_eq!(payload["messages"][0]["content"][1]["image_url"], json!(small));
    }

    // >180KB base64 pula PaliGemma sem desperdiçar requisição
    let large = format!("data:image/png;base64,{}", "A".repeat(200_000));
    let count_before = calls.lock().unwrap().len();
    let big = manager
        .describe_single_image(&large, "Grande", &AbortSignal::new(), None, "bridge", false)
        .await
        .unwrap();
    assert_eq!(big.vision_model, VisionModelId::NemotronOmni);
    assert_eq!(calls.lock().unwrap().len(), count_before + 1);
    {
        let calls = calls.lock().unwrap();
        let (_m, payload) = calls.last().unwrap();
        assert_eq!(payload["messages"][0]["content"][1]["image_url"]["url"], json!(large));
    }

    // PaliGemma falha -> failover para Nemotron; circuito abre após 2 falhas
    *fail_paligemma.lock().unwrap() = true;
    let f1 = manager
        .describe_single_image(small, "Retry 1", &AbortSignal::new(), None, "bridge", false)
        .await
        .unwrap();
    assert_eq!(f1.vision_model, VisionModelId::NemotronOmni);
    let f2 = manager
        .describe_single_image(small, "Retry 2", &AbortSignal::new(), None, "bridge", false)
        .await
        .unwrap();
    assert_eq!(f2.vision_model, VisionModelId::NemotronOmni);

    let snap = manager.snapshot();
    let pali = snap.vision_models.iter().find(|m| m.model == "google/paligemma").unwrap();
    assert_eq!(pali.circuit, "open");
    assert!(snap.summary.failovers >= 2);
}

#[tokio::test]
async fn cache_e_ponte_de_mensagens() {
    let now = Arc::new(Mutex::new(5_000_000i64));
    let now2 = now.clone();
    let calls = Arc::new(Mutex::new(Vec::new()));
    let invoker = Arc::new(FakeInvoker {
        now: now.clone(),
        calls: calls.clone(),
        fail_paligemma: Arc::new(Mutex::new(false)),
        cache_enabled_note: (),
    });
    let manager = VisionManager::new(
        None,
        Some(&json!({"cacheEnabled": true})),
        Arc::new(|_| true),
        Some(invoker),
        Arc::new(ReqwestImageFetcher::new()),
        Arc::new(move || *now2.lock().unwrap()),
    )
    .unwrap();

    let messages = vec![json!({
        "role": "user",
        "content": [
            {"type": "text", "text": "O que é isto?"},
            {"type": "image_url", "image_url": {"url": SAMPLE_BENCHMARK_IMAGE_DATA_URL}}
        ]
    })];
    let bridged = manager
        .bridge_messages(ModelId::Glm, messages.clone(), &AbortSignal::new())
        .await
        .unwrap();
    assert_eq!(bridged.described_images, 1);
    assert_eq!(bridged.cache_hits, 0);
    let content = bridged.messages[0]["content"].as_str().unwrap();
    assert!(content.contains("[Descrição da imagem ("), "content: {content}");
    assert!(content.contains("O que é isto?"));

    // segunda ponte identica: cache hit
    let bridged2 = manager
        .bridge_messages(ModelId::Glm, messages, &AbortSignal::new())
        .await
        .unwrap();
    assert_eq!(bridged2.cache_hits, 1);
    let content2 = bridged2.messages[0]["content"].as_str().unwrap();
    assert!(content2.contains("cache)"));
    assert_eq!(calls.lock().unwrap().len(), 1, "cache evitou nova invocação");
}

#[test]
fn move_tool_images_e_validacao() {
    let msgs = vec![
        json!({"role": "assistant", "content": "", "tool_calls": [{"id": "t1", "type": "function", "function": {"name": "shot", "arguments": "{}"}}]}),
        json!({"role": "tool", "tool_call_id": "t1", "content": [{"type": "text", "text": "captura"}, {"type": "image_url", "image_url": {"url": "https://x/img.png"}}]}),
        json!({"role": "user", "content": "e agora?"}),
    ];
    let out = move_tool_images_to_user(&msgs);
    assert_eq!(out[1]["content"], json!("captura"));
    assert_eq!(out[2]["role"], json!("user"));
    assert_eq!(out[2]["content"][1]["image_url"]["url"], json!("https://x/img.png"));
    assert_eq!(out[3]["content"], json!("e agora?"));
    assert!(has_images_in_messages(&Value::Array(msgs.clone())));
    assert_eq!(count_images_in_messages(&Value::Array(vec![json!({"role": "user", "content": "sem imagem"})])), 0);

    // validações com mensagens exatas
    let base = default_vision_config();
    let err = validate_vision_config(&json!({"paligemmaTemperature": 3}), &base).unwrap_err();
    assert_eq!(err, "PaliGemma temperature deve ser um número entre 0 e 2.");
    let err = validate_vision_config(&json!({"models": ["foo"]}), &base).unwrap_err();
    assert_eq!(err, "Modelo de visão desconhecido: foo.");
    let err = validate_vision_config(&json!({"timeoutMs": 10}), &base).unwrap_err();
    assert_eq!(err, "Timeout da visão (ms) deve ser um inteiro entre 500 e 300000.");
    let ok = validate_vision_config(&json!({"modelOverrides": {"z-ai/glm-5.3-flash": "bridge", "moonshotai/kimi-k3.1-pro": "auto"}}), &base).unwrap();
    assert_eq!(ok.model_overrides.get("z-ai/glm-5.3-flash"), Some(VisionModelPolicy::Bridge));
    assert_eq!(ok.model_overrides.get("moonshotai/kimi-k3.1-pro"), None);
}

#[tokio::test]
async fn sem_executor_retorna_503() {
    let manager = VisionManager::with_defaults(None).unwrap();
    let err = manager
        .describe_single_image(SAMPLE_BENCHMARK_IMAGE_DATA_URL, "ctx", &AbortSignal::new(), None, "bridge", false)
        .await
        .unwrap_err();
    assert_eq!(err.status(), 503);
    assert_eq!(err.message(), "Executor de visão não configurado.");
}
