use futures::StreamExt;
use novidia_backend_rust::dashboard_state::{open_dashboard_state, DashboardState};
use novidia_backend_rust::http::proxy::*;
use novidia_backend_rust::http::routes::handle_http_request;
use novidia_backend_rust::http::types::{HttpRequest, HttpResponse, ResponseBody};
use novidia_backend_rust::models::{AnyModel, ModelId};
use novidia_backend_rust::playground::account::AccountIdentity;
use novidia_backend_rust::playground::cdp::CdpContext;
use novidia_backend_rust::proxy::errors::UpstreamError;
use novidia_backend_rust::proxy::signal::AbortSignal;
use novidia_backend_rust::proxy::transports::nvidia_api::NvidiaApiSource;
use novidia_backend_rust::proxy::types::Step;
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::Arc;

struct FakeDashboard {
    state: Arc<DashboardState>,
}

#[async_trait::async_trait]
impl DashboardPort for FakeDashboard {
    fn directory(&self) -> PathBuf {
        PathBuf::from("/tmp/novidia-test-dashboard")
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
                })) as novidia_backend_rust::proxy::generation::StepStream);
            }
            Ok(Box::pin(futures::stream::iter(vec![
                Ok(Step::Meta { status: 200, headers: vec![] }),
                Ok(Step::Event {
                    event: json!({
                        "id": "chatcmpl-test",
                        "created": 1,
                        "model": model_name,
                        "choices": [{"index": 0, "delta": {"content": format!("ok-de-{model_name}")}, "finish_reason": "stop"}],
                        "usage": {"prompt_tokens": 5, "completion_tokens": 2}
                    }),
                }),
            ])) as novidia_backend_rust::proxy::generation::StepStream)
        })
    })
}

async fn proxy_with_predict(predict: PredictFn) -> Arc<ProxyCore> {
    let state = Arc::new(open_dashboard_state(std::path::Path::new(":memory:")));
    let dashboard: Arc<dyn DashboardPort> = Arc::new(FakeDashboard { state });
    let dir = novidia_backend_rust::playground::cdp::temp_user_data_dir("novidia-http-test-");
    let browser = novidia_backend_rust::playground::cdp::CdpBrowser::launch(
        novidia_backend_rust::playground::cdp::LaunchSpec {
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
        novidia_backend_rust::proxy::transports::playground::BrowserHandle::Context(ctx),
        Some("default".to_string()),
    );
    let mut options = HandlerOptions::default();
    options.predict_is_generate = false;
    ProxyCore::build(vec![source], predict, options, Some(dashboard))
}

fn request(method: &str, path: &str, body: Option<Value>) -> HttpRequest {
    HttpRequest {
        method: method.to_string(),
        url: format!("http://127.0.0.1:8788{path}"),
        path: path.to_string(),
        query: Vec::new(),
        headers: vec![("host".to_string(), "127.0.0.1:8788".to_string())],
        body: body.map(|v| serde_json::to_string(&v).unwrap().into_bytes()).unwrap_or_default(),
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
    let proxy = proxy_with_predict(fake_predict(false)).await;
    let resp = handle_http_request(&proxy, &request("GET", "/v1/accounts", None)).await.unwrap();
    assert_eq!(resp.status, 200);
    let body = body_json(resp).await;
    assert!(body.get("accounts").is_some());
    assert!(body.get("flights").is_some());
    assert_eq!(body["accounts"][0]["id"], json!("default"));

    let resp = handle_http_request(
        &proxy,
        &request("POST", "/v1/chat/completions", Some(json!({
            "model": "moonshotai/kimi-k3.1-pro",
            "messages": [{"role": "user", "content": "Oi"}]
        }))),
    )
    .await
    .unwrap();
    assert_eq!(resp.status, 200, "status {}", resp.status);
    let body = body_json(resp).await;
    assert_eq!(body["object"], json!("chat.completion"));
    assert_eq!(body["choices"][0]["message"]["content"], json!("ok-de-moonshotai/kimi-k3.1-pro"));
    assert_eq!(body["usage"]["prompt_tokens"], json!(5));
}

#[tokio::test]
async fn claude_messages_e_stream() {
    let proxy = proxy_with_predict(fake_predict(false)).await;
    let resp = handle_http_request(
        &proxy,
        &request("POST", "/v1/messages", Some(json!({
            "model": "minimaxai/minimax-m3.1-flash",
            "max_tokens": 100,
            "messages": [{"role": "user", "content": "Oi"}]
        }))),
    )
    .await
    .unwrap();
    assert_eq!(resp.status, 200);
    let body = body_json(resp).await;
    assert_eq!(body["type"], json!("message"));
    assert_eq!(body["content"][0]["text"], json!("ok-de-minimaxai/minimax-m3.1-flash"));
    assert_eq!(body["usage"]["input_tokens"], json!(5));

    let resp = handle_http_request(
        &proxy,
        &request("POST", "/v1/chat/completions", Some(json!({
            "model": "z-ai/glm-5.3-flash",
            "messages": [{"role": "user", "content": "Oi"}],
            "stream": true
        }))),
    )
    .await
    .unwrap();
    assert_eq!(resp.status, 200);
    let ResponseBody::Stream(stream) = resp.body else { panic!("stream") };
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
    let proxy = proxy_with_predict(fake_predict(true)).await;
    let resp = handle_http_request(
        &proxy,
        &request("POST", "/v1/chat/completions", Some(json!({
            "model": "orchestrator",
            "messages": [{"role": "user", "content": "Oi"}]
        }))),
    )
    .await
    .unwrap();
    assert_eq!(resp.status, 200, "status {}", resp.status);
    let orch_model = resp.headers.iter().find(|(k, _)| k == "x-orchestrator-model").map(|(_, v)| v.clone());
    assert!(orch_model.is_some(), "headers: {:?}", resp.headers);
    let attempts = resp.headers.iter().find(|(k, _)| k == "x-orchestrator-attempts").map(|(_, v)| v.clone());
    assert_eq!(attempts.as_deref(), Some("2"));
    let body = body_json(resp).await;
    assert!(body["choices"][0]["message"]["content"].as_str().unwrap().starts_with("ok-de-"));
}

#[tokio::test]
async fn erros_de_validacao_e_desconhecido() {
    let proxy = proxy_with_predict(fake_predict(false)).await;
    let resp = handle_http_request(
        &proxy,
        &request("POST", "/v1/chat/completions", Some(json!({"model": "nope", "messages": [{"role": "user", "content": "x"}]}))),
    )
    .await
    .unwrap();
    assert_eq!(resp.status, 400);
    let body = body_json(resp).await;
    assert!(body["error"]["message"].as_str().unwrap().starts_with("Modelo inválido"));

    let resp = handle_http_request(&proxy, &request("GET", "/v1/inexistente", None)).await.unwrap();
    assert_eq!(resp.status, 404);
    let body = body_json(resp).await;
    assert_eq!(body["error"]["message"], json!("Endpoint desconhecido."));

    let resp = handle_http_request(&proxy, &request("GET", "/dashboard/state", None)).await.unwrap();
    assert_eq!(resp.status, 200);
    let body = body_json(resp).await;
    assert!(body.get("accounts").is_some());
    assert!(body.get("settings").is_some());
    assert_eq!(body["browserEngine"], json!("chromium"));
}

#[tokio::test]
async fn catalogo_modelos_e_api_json() {
    let proxy = proxy_with_predict(fake_predict(false)).await;

    let resp = handle_http_request(&proxy, &request("GET", "/v1/models", None)).await.unwrap();
    assert_eq!(resp.status, 200);
    let body = body_json(resp).await;
    assert_eq!(body["object"], json!("list"));
    let ids: Vec<&str> = body["data"].as_array().unwrap().iter().map(|m| m["id"].as_str().unwrap()).collect();
    for expected in [
        "moonshotai/kimi-k3.1-pro",
        "minimaxai/minimax-m3.1-flash",
        "z-ai/glm-5.3-flash",
        "thinkingmachines/inkling-2-mini",
    ] {
        assert!(ids.contains(&expected), "modelo {expected} em {ids:?}");
    }
    let kimi = body["data"].as_array().unwrap().iter().find(|m| m["id"] == "moonshotai/kimi-k3.1-pro").unwrap();
    assert_eq!(kimi["context_length"], json!(1_048_576));

    let resp = handle_http_request(&proxy, &request("GET", "/api.json", None)).await.unwrap();
    assert_eq!(resp.status, 200);
    let body = body_json(resp).await;
    assert_eq!(body["nvidia-playground"]["id"], json!("nvidia-playground"));
    assert!(body["nvidia-playground"]["models"]["moonshotai/kimi-k3.1-pro"].is_object());
    assert_eq!(
        body["nvidia-playground"]["models"]["moonshotai/kimi-k3.1-pro"]["limit"]["context"],
        json!(1_048_576)
    );
}

#[tokio::test]
async fn rejeita_origem_cruzada_e_dns_rebinding() {
    let proxy = proxy_with_predict(fake_predict(false)).await;

    // POST com Origin de outro host: 403 antes de qualquer rota/dashboard.
    let mut cross = request("POST", "/dashboard/settings", Some(json!({"settings": {}})));
    cross.headers.push(("origin".to_string(), "https://evil.example".to_string()));
    cross.headers.push(("content-type".to_string(), "application/json".to_string()));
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
