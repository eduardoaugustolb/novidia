use novidia_backend::backend_hub::{format_sse_event, BackendHub, BackendHubOptions};
use serde_json::json;
use std::sync::Arc;

fn temp_hub() -> (Arc<BackendHub>, std::path::PathBuf) {
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let home = std::env::temp_dir().join(format!("novidia-hub-test-{}-{seq}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home).unwrap();
    let hub = BackendHub::new(BackendHubOptions {
        novidia_home: Some(home.to_string_lossy().into_owned()),
        auto_spawn_host: Some(false),
        auto_update_mode: Some("off".to_string()),
        version: Some("0.2.0".to_string()),
        proxy_url: Some("http://127.0.0.1:18789".to_string()),
        ..Default::default()
    });
    (hub, home.join("backend.json"))
}

#[tokio::test]
async fn escreve_backend_json_atomico_e_remove_so_se_proprio() {
    let (hub, file) = temp_hub();
    let info = hub.start(Some("http://127.0.0.1:18789"), None).await;
    assert_eq!(info.url, "http://127.0.0.1:18789");
    assert_eq!(info.version, "0.2.0");

    let raw = std::fs::read_to_string(&file).expect("backend.json escrito");
    let parsed: serde_json::Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(parsed["url"], json!("http://127.0.0.1:18789"));
    assert_eq!(parsed["pid"], info.pid);
    assert_eq!(parsed["version"], json!("0.2.0"));
    assert!(parsed["started_at"].as_str().is_some_and(|s| s.ends_with('Z')));
    // sem arquivo temporário residual do rename atômico
    let leftovers: Vec<_> = std::fs::read_dir(file.parent().unwrap())
        .unwrap()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().contains(".tmp."))
        .collect();
    assert!(leftovers.is_empty(), "temporários: {leftovers:?}");

    hub.close(true).await;
    assert!(file.exists(), "close(true) preserva o arquivo");

    let hub2 = BackendHub::new(BackendHubOptions {
        novidia_home: Some(file.parent().unwrap().to_string_lossy().into_owned()),
        auto_spawn_host: Some(false),
        auto_update_mode: Some("off".to_string()),
        version: Some("0.2.0".to_string()),
        proxy_url: Some("http://127.0.0.1:18789".to_string()),
        ..Default::default()
    });
    // outro hub (outro pid dono? mesmo processo, mas owned_backend_file=false)
    // não remove arquivo que não escreveu
    hub2.close(false).await;
    assert!(file.exists(), "hub que não escreveu não remove o arquivo alheio");

    hub.close(false).await;
    assert!(!file.exists(), "dono remove o próprio backend.json");
    let _ = std::fs::remove_dir_all(file.parent().unwrap());
}

#[tokio::test]
async fn barramento_publica_reproduz_por_last_event_id_e_formata_sse() {
    let (hub, file) = temp_hub();
    hub.start(None, None).await;

    let e1 = hub.publish("backend.state", json!({"n": 1}), None);
    let e2 = hub.publish("session.event", json!({"n": 2}), Some("s-1".to_string()));
    let e3 = hub.publish("backend.logs", json!({"n": 3}), None);
    assert_eq!([e1.id, e2.id, e3.id], [1, 2, 3]);

    let replay = hub.replay_after(1);
    assert_eq!(replay.iter().map(|e| e.id).collect::<Vec<_>>(), vec![2, 3]);
    assert_eq!(replay[0].session_id.as_deref(), Some("s-1"));
    assert!(hub.replay_after(-1).is_empty());
    assert!(hub.replay_after(3).is_empty());

    let frame = format_sse_event(&replay[0]);
    assert!(frame.starts_with("id: 2\nevent: session.event\ndata: "), "frame: {frame}");
    assert!(frame.ends_with("\n\n"));
    let data: serde_json::Value = serde_json::from_str(frame.lines().nth(2).unwrap().strip_prefix("data: ").unwrap()).unwrap();
    assert_eq!(data["data"], json!({"n": 2}));
    assert_eq!(data["sessionId"], json!("s-1"));

    hub.close(false).await;
    let _ = std::fs::remove_dir_all(file.parent().unwrap());
}

#[tokio::test]
async fn stream_volta_apos_falha_na_primeira_redescoberta_do_host() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    let (fixture, file) = temp_hub();
    let home = file.parent().unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let hub = BackendHub::new(BackendHubOptions {
        host_url: Some(url),
        novidia_home: Some(home.to_string_lossy().into_owned()),
        auto_spawn_host: Some(false),
        auto_update_mode: Some("off".to_string()),
        ..Default::default()
    });
    drop(fixture);

    let stream_requests = Arc::new(AtomicUsize::new(0));
    let health_requests = Arc::new(AtomicUsize::new(0));
    let app = axum::Router::new()
        .route(
            "/health",
            axum::routing::get(move || {
                let status = if health_requests.fetch_add(1, Ordering::SeqCst) < 2 {
                    axum::http::StatusCode::SERVICE_UNAVAILABLE
                } else {
                    axum::http::StatusCode::OK
                };
                async move { status }
            }),
        )
        .route(
            "/events",
            axum::routing::get(move |headers: axum::http::HeaderMap| {
                let first = stream_requests.fetch_add(1, Ordering::SeqCst) == 0;
                async move {
                    let frame = if first {
                        "id: 90\nevent: assistant.delta\ndata: {\"text\":\"before\"}\n\n"
                    } else if headers.contains_key("last-event-id") {
                        "event: stale_cursor\ndata: {}\n\n"
                    } else {
                        "id: 1\nevent: assistant.delta\ndata: {\"text\":\"after\"}\n\n"
                    };
                    ([("content-type", "text/event-stream")], frame)
                }
            }),
        );
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    hub.start(None, None).await;

    let observed = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let events = hub.replay_after(0);
            if events.iter().any(|event| event.data["text"] == "after") {
                break events;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await;
    hub.close(false).await;
    server.abort();
    let _ = std::fs::remove_dir_all(home);

    let events = observed.expect("o hub deve recuperar a assinatura");
    assert!(events.iter().any(|event| event.data["text"] == "before"));
}
