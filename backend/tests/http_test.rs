use futures::StreamExt;
use ivvo_backend::dashboard_state::{DashboardState, open_dashboard_state};
use ivvo_backend::http::proxy::*;
use ivvo_backend::http::routes::handle_http_request;
use ivvo_backend::http::types::{HttpRequest, HttpResponse, ResponseBody};
use ivvo_backend::models::{AnyModel, ModelId};
use ivvo_backend::playground::account::AccountIdentity;
use ivvo_backend::playground::cdp::CdpContext;
use ivvo_backend::proxy::errors::UpstreamError;
use ivvo_backend::proxy::signal::AbortSignal;
use ivvo_backend::proxy::transports::nvidia_api::NvidiaApiSource;
use ivvo_backend::proxy::types::Step;
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::Arc;

struct FakeDashboard {
    state: Arc<DashboardState>,
    dir: PathBuf,
}

#[async_trait::async_trait]
impl DashboardPort for FakeDashboard {
    fn directory(&self) -> PathBuf {
        self.dir.clone()
    }
    fn configuration(&self) -> Vec<(String, String)> {
        vec![("Navegador".to_string(), "Chromium sem janela".to_string())]
    }
    fn browser_settings(&self) -> Option<BrowserSettings> {
        Some(BrowserSettings { device_mask: true })
    }
    fn state(&self) -> Arc<DashboardState> {
        self.state.clone()
    }
    fn list_accounts(&self) -> Vec<String> {
        vec!["default".to_string()]
    }
    fn identity(&self, _id: &str) -> Option<AccountIdentity> {
        None
    }
    fn source(&self, id: &str) -> ProxySource {
        ProxySource::NvidiaApi(Arc::new(NvidiaApiSource::with_base(
            id.to_string(),
            "test-key".to_string(),
            ModelId::all().to_vec(),
            "http://127.0.0.1:1/v1".to_string(),
        )))
    }
    async fn perform(
        &self,
        _action: &str,
        _id: &str,
        _name: Option<&str>,
        _signal: &AbortSignal,
        _context: Option<Arc<CdpContext>>,
    ) -> Result<Value, String> {
        Ok(json!({}))
    }
}

fn fake_predict(fail_kimi: bool) -> PredictFn {
    Arc::new(move |_ctx, model, _payload, _signal, _settings| {
        let fail = fail_kimi && model == AnyModel::Playground(ModelId::Kimi);
        Box::pin(async move {
            let model_name = model.as_str().to_string();
            if fail {
                return Ok(Box::pin(futures::stream::once(async move {
                    Err(UpstreamError::new(503, "falha simulada".to_string()))
                }))
                    as ivvo_backend::proxy::generation::StepStream);
            }
            Ok(Box::pin(futures::stream::iter(vec![
                Ok(Step::Meta {
                    status: 200,
                    headers: vec![],
                }),
                Ok(Step::Event {
                    event: json!({
                        "id": "chatcmpl-test",
                        "created": 1,
                        "model": model_name,
                        "choices": [{"index": 0, "delta": {"content": format!("ok-de-{model_name}")}, "finish_reason": "stop"}],
                        "usage": {"prompt_tokens": 5, "completion_tokens": 2}
                    }),
                }),
            ]))
                as ivvo_backend::proxy::generation::StepStream)
        })
    })
}

fn chromium_available() -> bool {
    ivvo_backend::identity::resolve_chromium_binary(&ivvo_backend::identity::process_env())
        .is_some()
}

async fn proxy_with_predict(predict: PredictFn) -> Option<Arc<ProxyCore>> {
    proxy_with_predict_and_dir(predict, PathBuf::from("/tmp/ivvo-test-dashboard")).await
}

async fn proxy_with_predict_and_dir(predict: PredictFn, dir: PathBuf) -> Option<Arc<ProxyCore>> {
    if !chromium_available() {
        eprintln!("skipping: Chromium binary not found");
        return None;
    }
    let state = Arc::new(open_dashboard_state(std::path::Path::new(":memory:")));
    let dashboard: Arc<dyn DashboardPort> = Arc::new(FakeDashboard { state, dir });
    let dir = ivvo_backend::playground::cdp::temp_user_data_dir("ivvo-http-test-");
    let browser = ivvo_backend::playground::cdp::CdpBrowser::launch(
        ivvo_backend::playground::cdp::LaunchSpec {
            executable_path: None,
            args: vec!["--no-sandbox".to_string(), "--disable-gpu".to_string()],
            headless: true,
            user_data_dir: dir,
            proxy: None,
        },
    )
    .await
    .expect("launch chromium de teste");
    let ctx = browser
        .new_context(Default::default(), None, false, false, None)
        .await
        .expect("contexto de teste");
    let source = ProxySource::from_handle(
        ivvo_backend::proxy::transports::playground::BrowserHandle::Context(ctx),
        Some("default".to_string()),
    );
    let mut options = HandlerOptions::default();
    options.predict_is_generate = false;
    Some(ProxyCore::build(
        vec![source],
        predict,
        options,
        Some(dashboard),
    ))
}

fn request(method: &str, path: &str, body: Option<Value>) -> HttpRequest {
    HttpRequest {
        method: method.to_string(),
        url: format!("http://127.0.0.1:8788{path}"),
        path: path.to_string(),
        query: Vec::new(),
        headers: vec![("host".to_string(), "127.0.0.1:8788".to_string())],
        body: body
            .map(|v| serde_json::to_string(&v).unwrap().into_bytes())
            .unwrap_or_default(),
        signal: AbortSignal::new(),
    }
}

async fn body_json(resp: HttpResponse) -> Value {
    match resp.body {
        ResponseBody::Bytes(bytes) => serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        _ => panic!("esperava corpo em bytes"),
    }
}

#[tokio::test]
async fn accounts_e_chat_nao_stream() {
    let Some(proxy) = proxy_with_predict(fake_predict(false)).await else {
        return;
    };
    let resp = handle_http_request(&proxy, &request("GET", "/v1/accounts", None))
        .await
        .unwrap();
    assert_eq!(resp.status, 200);
    let body = body_json(resp).await;
    assert!(body.get("accounts").is_some());
    assert!(body.get("flights").is_some());
    assert_eq!(body["accounts"][0]["id"], json!("default"));

    let resp = handle_http_request(
        &proxy,
        &request(
            "POST",
            "/v1/chat/completions",
            Some(json!({
                "model": "moonshotai/kimi-k3.1-pro",
                "messages": [{"role": "user", "content": "Oi"}]
            })),
        ),
    )
    .await
    .unwrap();
    assert_eq!(resp.status, 200, "status {}", resp.status);
    let body = body_json(resp).await;
    assert_eq!(body["object"], json!("chat.completion"));
    assert_eq!(
        body["choices"][0]["message"]["content"],
        json!("ok-de-moonshotai/kimi-k3.1-pro")
    );
    assert_eq!(body["usage"]["prompt_tokens"], json!(5));
}

#[tokio::test]
async fn claude_messages_e_stream() {
    let Some(proxy) = proxy_with_predict(fake_predict(false)).await else {
        return;
    };
    let resp = handle_http_request(
        &proxy,
        &request(
            "POST",
            "/v1/messages",
            Some(json!({
                "model": "minimaxai/minimax-m3.1-flash",
                "max_tokens": 100,
                "messages": [{"role": "user", "content": "Oi"}]
            })),
        ),
    )
    .await
    .unwrap();
    assert_eq!(resp.status, 200);
    let body = body_json(resp).await;
    assert_eq!(body["type"], json!("message"));
    assert_eq!(
        body["content"][0]["text"],
        json!("ok-de-minimaxai/minimax-m3.1-flash")
    );
    assert_eq!(body["usage"]["input_tokens"], json!(5));

    let resp = handle_http_request(
        &proxy,
        &request(
            "POST",
            "/v1/chat/completions",
            Some(json!({
                "model": "z-ai/glm-5.3-flash",
                "messages": [{"role": "user", "content": "Oi"}],
                "stream": true
            })),
        ),
    )
    .await
    .unwrap();
    assert_eq!(resp.status, 200);
    let ResponseBody::Stream(stream) = resp.body else {
        panic!("stream")
    };
    let mut text = String::new();
    let mut stream = Box::pin(stream);
    while let Some(chunk) = stream.next().await {
        text.push_str(&String::from_utf8_lossy(&chunk.unwrap()));
    }
    assert!(text.contains("ok-de-z-ai/glm-5.3-flash"), "wire: {text}");
    assert!(text.contains("data: [DONE]"));
    assert!(text.starts_with(": connected"));
}

#[tokio::test]
async fn orquestrador_faz_failover_transparente() {
    let Some(proxy) = proxy_with_predict(fake_predict(true)).await else {
        return;
    };
    let resp = handle_http_request(
        &proxy,
        &request(
            "POST",
            "/v1/chat/completions",
            Some(json!({
                "model": "orchestrator",
                "messages": [{"role": "user", "content": "Oi"}]
            })),
        ),
    )
    .await
    .unwrap();
    assert_eq!(resp.status, 200, "status {}", resp.status);
    let orch_model = resp
        .headers
        .iter()
        .find(|(k, _)| k == "x-orchestrator-model")
        .map(|(_, v)| v.clone());
    assert!(orch_model.is_some(), "headers: {:?}", resp.headers);
    let attempts = resp
        .headers
        .iter()
        .find(|(k, _)| k == "x-orchestrator-attempts")
        .map(|(_, v)| v.clone());
    assert_eq!(attempts.as_deref(), Some("2"));
    let body = body_json(resp).await;
    assert!(
        body["choices"][0]["message"]["content"]
            .as_str()
            .unwrap()
            .starts_with("ok-de-")
    );
}

#[tokio::test]
async fn erros_de_validacao_e_desconhecido() {
    let Some(proxy) = proxy_with_predict(fake_predict(false)).await else {
        return;
    };
    let resp = handle_http_request(
        &proxy,
        &request(
            "POST",
            "/v1/chat/completions",
            Some(json!({"model": "nope", "messages": [{"role": "user", "content": "x"}]})),
        ),
    )
    .await
    .unwrap();
    assert_eq!(resp.status, 400);
    let body = body_json(resp).await;
    assert!(
        body["error"]["message"]
            .as_str()
            .unwrap()
            .starts_with("Modelo inválido")
    );

    let resp = handle_http_request(&proxy, &request("GET", "/v1/inexistente", None))
        .await
        .unwrap();
    assert_eq!(resp.status, 404);
    let body = body_json(resp).await;
    assert_eq!(body["error"]["message"], json!("Endpoint desconhecido."));

    let resp = handle_http_request(&proxy, &request("GET", "/dashboard/state", None))
        .await
        .unwrap();
    assert_eq!(resp.status, 200);
    let body = body_json(resp).await;
    assert!(body.get("accounts").is_some());
    assert!(body.get("settings").is_some());
    assert_eq!(body["browserEngine"], json!("chromium"));
}

#[tokio::test]
async fn catalogo_modelos_e_api_json() {
    let Some(proxy) = proxy_with_predict(fake_predict(false)).await else {
        return;
    };

    let resp = handle_http_request(&proxy, &request("GET", "/v1/models", None))
        .await
        .unwrap();
    assert_eq!(resp.status, 200);
    let body = body_json(resp).await;
    assert_eq!(body["object"], json!("list"));
    let ids: Vec<&str> = body["data"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["id"].as_str().unwrap())
        .collect();
    for expected in [
        "moonshotai/kimi-k3.1-pro",
        "minimaxai/minimax-m3.1-flash",
        "z-ai/glm-5.3-flash",
        "thinkingmachines/inkling-2-mini",
    ] {
        assert!(ids.contains(&expected), "modelo {expected} em {ids:?}");
    }
    let kimi = body["data"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["id"] == "moonshotai/kimi-k3.1-pro")
        .unwrap();
    assert_eq!(kimi["context_length"], json!(1_048_576));

    let resp = handle_http_request(&proxy, &request("GET", "/api.json", None))
        .await
        .unwrap();
    assert_eq!(resp.status, 200);
    let body = body_json(resp).await;
    assert_eq!(body["nvidia-playground"]["name"], json!("Ivvo"));
    assert_eq!(body["nvidia-playground"]["id"], json!("nvidia-playground"));
    assert!(body["nvidia-playground"]["models"]["moonshotai/kimi-k3.1-pro"].is_object());
    assert_eq!(
        body["nvidia-playground"]["models"]["moonshotai/kimi-k3.1-pro"]["limit"]["context"],
        json!(1_048_576)
    );
}

#[tokio::test]
async fn dashboard_assets_tem_content_type_por_extensao() {
    // Sem Content-Type + nosniff, o navegador mostra o HTML como texto puro.
    let dir =
        std::path::Path::new("/tmp").join(format!("ivvo-dash-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("assets")).unwrap();
    std::fs::write(
        dir.join("index.html"),
        "<!doctype html><title>painel</title>",
    )
    .unwrap();
    std::fs::write(dir.join("assets").join("style.css"), "body{}").unwrap();
    std::fs::write(dir.join("assets").join("app.js"), "void 0").unwrap();
    std::fs::write(dir.join("assets").join("logo.png"), [137, 80, 78, 71]).unwrap();

    let Some(proxy) = proxy_with_predict_and_dir(fake_predict(false), dir.clone()).await else {
        return;
    };
    let header = |resp: &HttpResponse, name: &str| {
        resp.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.clone())
    };

    let resp = handle_http_request(&proxy, &request("GET", "/", None))
        .await
        .unwrap();
    assert_eq!(resp.status, 200);
    assert_eq!(
        header(&resp, "content-type").as_deref(),
        Some("text/html; charset=utf-8")
    );
    assert_eq!(
        header(&resp, "x-content-type-options").as_deref(),
        Some("nosniff")
    );
    let ResponseBody::Bytes(bytes) = &resp.body else {
        panic!("esperava bytes")
    };
    assert_eq!(bytes, b"<!doctype html><title>painel</title>");

    for (path, mime) in [
        ("/assets/style.css", "text/css; charset=utf-8"),
        ("/assets/app.js", "text/javascript; charset=utf-8"),
        ("/assets/logo.png", "image/png"),
    ] {
        let resp = handle_http_request(&proxy, &request("GET", path, None))
            .await
            .unwrap();
        assert_eq!(resp.status, 200, "{path}");
        assert_eq!(
            header(&resp, "content-type").as_deref(),
            Some(mime),
            "{path}"
        );
    }

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn parar_perfil_aborta_geracao_em_andamento_e_proximo_pedido_funciona() {
    use std::sync::atomic::{AtomicBool, Ordering};

    // Predict que bloqueia até o sinal abortar (só no modo bloqueio).
    let blocking = Arc::new(AtomicBool::new(true));
    let blocking2 = blocking.clone();
    let predict: PredictFn = Arc::new(move |_ctx, model, _payload, signal, _settings| {
        let blocking = blocking2.clone();
        Box::pin(async move {
            if blocking.load(Ordering::SeqCst) {
                signal.wait_aborted().await;
                return Err(UpstreamError::new(499, "cancelado".to_string()));
            }
            let model_name = model.as_str().to_string();
            Ok(Box::pin(futures::stream::iter(vec![
                Ok(Step::Meta {
                    status: 200,
                    headers: vec![],
                }),
                Ok(Step::Event {
                    event: json!({
                        "id": "chatcmpl-test",
                        "created": 1,
                        "model": model_name,
                        "choices": [{"index": 0, "delta": {"content": "ok-depois-do-stop"}, "finish_reason": "stop"}],
                        "usage": {"prompt_tokens": 5, "completion_tokens": 2}
                    }),
                }),
            ]))
                as ivvo_backend::proxy::generation::StepStream)
        })
    });

    let Some(proxy) = proxy_with_predict(predict).await else {
        return;
    };
    let req = request(
        "POST",
        "/v1/chat/completions",
        Some(json!({
            "model": "orchestrator",
            "messages": [{"role": "user", "content": "Oi"}]
        })),
    );
    let proxy2 = proxy.clone();
    let task = tokio::spawn(async move { handle_http_request(&proxy2, &req).await });
    // Espera a geração entrar no predict bloqueante.
    for _ in 0..100 {
        let in_flight = proxy
            .gate
            .snapshot()
            .accounts
            .first()
            .map(|a| a.in_flight)
            .unwrap_or(0);
        if in_flight > 0 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert_eq!(
        proxy.gate.snapshot().accounts.first().map(|a| a.in_flight),
        Some(1),
        "geração deveria estar em andamento no perfil default"
    );

    let stopped = proxy.stop_account("default").expect("stop_account");
    assert_eq!(stopped["ok"], json!(true));

    let resp = tokio::time::timeout(std::time::Duration::from_secs(15), task)
        .await
        .expect("requisição não terminou após o stop")
        .expect("task terminou")
        .expect("resposta presente");
    assert_eq!(resp.status, 499, "status {}", resp.status);
    assert_eq!(
        proxy.gate.snapshot().accounts.first().map(|a| a.in_flight),
        Some(0),
        "slot do perfil liberado após o aborto"
    );

    // Pedidos novos não são afetados pelo stop anterior.
    blocking.store(false, Ordering::SeqCst);
    let resp = handle_http_request(
        &proxy,
        &request(
            "POST",
            "/v1/chat/completions",
            Some(json!({
                "model": "minimaxai/minimax-m3.1-flash",
                "messages": [{"role": "user", "content": "Oi de novo"}]
            })),
        ),
    )
    .await
    .unwrap();
    assert_eq!(resp.status, 200, "status {}", resp.status);
    let body = body_json(resp).await;
    assert_eq!(
        body["choices"][0]["message"]["content"],
        json!("ok-depois-do-stop")
    );

    // Perfil inexistente: erro claro.
    assert!(proxy.stop_account("fantasma").is_err());
}

#[tokio::test]
async fn rejeita_origem_cruzada_e_dns_rebinding() {
    let Some(proxy) = proxy_with_predict(fake_predict(false)).await else {
        return;
    };

    // POST com Origin de outro host: 403 antes de qualquer rota/dashboard.
    let mut cross = request("POST", "/dashboard/settings", Some(json!({"settings": {}})));
    cross
        .headers
        .push(("origin".to_string(), "https://evil.example".to_string()));
    cross
        .headers
        .push(("content-type".to_string(), "application/json".to_string()));
    let resp = handle_http_request(&proxy, &cross).await.unwrap();
    assert_eq!(resp.status, 403);
    let body = body_json(resp).await;
    assert_eq!(body["error"]["message"], json!("Use um cliente local."));

    // Host não-loopback (Host header adulterado): 403.
    let mut rebound = request("GET", "/v1/models", None);
    rebound.url = "http://attacker.example/v1/models".to_string();
    rebound.headers = vec![("host".to_string(), "attacker.example".to_string())];
    let resp = handle_http_request(&proxy, &rebound).await.unwrap();
    assert_eq!(resp.status, 403);
}
