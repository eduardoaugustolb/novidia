use futures::StreamExt;
use novidia_backend_rust::models::ModelId;
use novidia_backend_rust::proxy::signal::AbortSignal;
use novidia_backend_rust::proxy::transports::nvidia_api::*;
use novidia_backend_rust::proxy::types::Step;
use serde_json::json;
use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::TcpListener;

fn serve_once(responses: Vec<(u16, &'static str, String)>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let base = format!("http://{addr}/v1");
    std::thread::spawn(move || {
        for (status, ctype, body) in responses {
            let (mut stream, _) = listener.accept().unwrap();
            let mut buf = [0u8; 8192];
            let _ = stream.read(&mut buf);
            let reason = if status == 200 { "OK" } else { "ERR" };
            let resp = format!(
                "HTTP/1.1 {status} {reason}\r\ncontent-type: {ctype}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(resp.as_bytes());
        }
    });
    base
}

fn env(pairs: &[(&str, &str)]) -> HashMap<String, String> {
    pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
}

#[tokio::test]
async fn catalogo_e_stream_sse() {
    let sse = "data: {\"id\":\"x\",\"choices\":[{\"delta\":{\"content\":\"olá\"}}]}\n\ndata: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n";
    let base = serve_once(vec![
        (200, "application/json", json!({"data": [{"id": "moonshotai/kimi-k3.1-pro"}, {"id": "z-ai/glm-5.3-flash"}, {"id": "outro"}]}).to_string()),
        (200, "text/event-stream", sse.to_string()),
    ]);
    let env = env(&[("NVIDIA_API_KEY", "nvapi-test-key-stream"), ("NVIDIA_API_KEY_2", "nvapi-test-key-stream")]);
    let sources = load_nvidia_api_sources_with_base(&env, &base).await;
    // chave duplicada é ignorada (mesmo regime do TS)
    assert_eq!(sources.len(), 1);
    assert_eq!(sources[0].account, "NVIDIA_API_KEY");
    assert_eq!(sources[0].models, vec![ModelId::Kimi, ModelId::Glm]);
    assert!(!sources[0].fingerprint().is_empty());

    let settings = |_: novidia_backend_rust::proxy::config::LiveSetting| None;
    let mut stream = sources[0]
        .predict(json!({"model": "moonshotai/kimi-k3.1-pro", "messages": [], "stream": true}), AbortSignal::new(), &settings, &env)
        .await;
    let mut seen = Vec::new();
    while let Some(step) = stream.next().await {
        seen.push(step.unwrap());
    }
    assert!(matches!(seen[0], Step::Timing { .. }), "{seen:?}");
    assert!(matches!(seen[1], Step::Meta { status: 200, .. }));
    let texts: Vec<String> = seen
        .iter()
        .filter_map(|s| match s {
            Step::Event { event } => event["choices"][0]["delta"]["content"].as_str().map(|x| x.to_string()),
            _ => None,
        })
        .collect();
    assert_eq!(texts, vec!["olá".to_string()]);
}

#[tokio::test]
async fn json_nao_stream() {
    let body = json!({"id": "c1", "created": 7, "model": "m", "choices": [{"message": {"content": "resposta"}, "finish_reason": "stop"}], "usage": {"prompt_tokens": 3, "completion_tokens": 2}}).to_string();
    let base = serve_once(vec![(200, "application/json", body)]);
    let source = NvidiaApiSource::with_base("NVIDIA_API_KEY".into(), "nvapi-json-key".into(), vec![ModelId::Kimi], base);
    let settings = |_: novidia_backend_rust::proxy::config::LiveSetting| None;
    let mut stream = source
        .predict(json!({"messages": [], "stream": false}), AbortSignal::new(), &settings, &env(&[]))
        .await;
    let mut events = Vec::new();
    while let Some(step) = stream.next().await {
        if let Ok(Step::Event { event }) = step {
            events.push(event);
        }
    }
    assert_eq!(events.len(), 1);
    assert_eq!(events[0]["choices"][0]["delta"]["content"], json!("resposta"));
    assert_eq!(events[0]["usage"], json!({"prompt_tokens": 3, "completion_tokens": 2}));
}

#[tokio::test]
async fn erro_http_e_limite_local() {
    let base = serve_once(vec![(401, "application/json", "{}".to_string())]);
    let source = NvidiaApiSource::with_base("NVIDIA_API_KEY".into(), "nvapi-401-key".into(), vec![ModelId::Kimi], base);
    let settings = |_: novidia_backend_rust::proxy::config::LiveSetting| None;
    let mut stream = source
        .predict(json!({"messages": []}), AbortSignal::new(), &settings, &env(&[]))
        .await;
    let mut got_err = None;
    while let Some(step) = stream.next().await {
        if let Err(e) = step {
            got_err = Some(e);
            break;
        }
    }
    let err = got_err.unwrap();
    assert_eq!(err.status(), 401);
    assert_eq!(err.message(), "A API da NVIDIA recusou a requisição (HTTP 401).");

    // limite local: 40/min por chave (endpoint inalcançável falha rápido)
    let source = NvidiaApiSource::with_base(
        "NVIDIA_API_KEY".into(),
        "nvapi-rate-key".into(),
        vec![ModelId::Kimi],
        "http://127.0.0.1:1/v1".into(),
    );
    let mut last_err = None;
    for _ in 0..41 {
        let mut stream = source
            .predict(json!({"messages": []}), AbortSignal::new(), &settings, &env(&[]))
            .await;
        while let Some(step) = stream.next().await {
            if let Err(e) = step {
                last_err = Some(e);
                break;
            }
        }
    }
    let err = last_err.unwrap();
    assert_eq!(err.status(), 429);
    assert_eq!(err.message(), "A chave da API NVIDIA atingiu o limite local de 40 gerações por minuto.");
}
