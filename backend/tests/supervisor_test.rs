use novidia_backend::supervisor::{
    CoreProcess, SpawnContext, SpawnFuture, Supervisor, SupervisorOptions,
};
use std::sync::{Arc, Mutex};

/// Core fake: servidor mínimo em axum respondendo `/_internal/ready` e um
/// processo `sleep` real encapsulado como core.
fn fake_spawn(
    calls: Arc<Mutex<Vec<i64>>>,
    fail_after: Option<i64>,
) -> novidia_backend::supervisor::SpawnCoreFn {
    Arc::new(move |ctx: SpawnContext| -> SpawnFuture {
        let calls = calls.clone();
        Box::pin(async move {
            calls.lock().unwrap().push(ctx.generation);
            if let Some(limit) = fail_after {
                if ctx.generation > limit {
                    return Err("spawn recusado pelo teste".to_string());
                }
            }
            let app = axum::Router::new().route(
                "/_internal/ready",
                axum::routing::get(|| async { "ready" }),
            );
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.map_err(|e| e.to_string())?;
            let port = listener.local_addr().map_err(|e| e.to_string())?.port();
            tokio::spawn(async move {
                let _ = axum::serve(listener, app).await;
            });
            let child = tokio::process::Command::new("sleep")
                .arg("60")
                .kill_on_drop(true)
                .spawn()
                .map_err(|e| e.to_string())?;
            let pid = child.id().map(|i| i as i64);
            Ok(CoreProcess::new(format!("http://127.0.0.1:{port}"), pid, child))
        })
    })
}

fn supervisor_with(
    spawn: novidia_backend::supervisor::SpawnCoreFn,
    validate_fails: bool,
) -> Arc<Supervisor> {
    Supervisor::new(SupervisorOptions {
        dashboard_dir: std::path::PathBuf::from("/tmp/novidia-supervisor-test"),
        spawn_core: spawn,
        build_dashboard: Arc::new(|| Box::pin(async { Ok(()) })),
        validate_core: Some(Arc::new(move || {
            Box::pin(async move {
                if validate_fails {
                    Err("validação simulada falhou".to_string())
                } else {
                    Ok(())
                }
            })
        })),
        drain_timeout_ms: Some(5_000),
        readiness_timeout_ms: Some(5_000),
        public_origin: Some("http://127.0.0.1:8788".to_string()),
    })
}

#[tokio::test]
async fn start_sobe_geracao_1_e_restart_all_avanca_sem_respawn_no_dashboard() {
    let calls: Arc<Mutex<Vec<i64>>> = Arc::new(Mutex::new(Vec::new()));
    let sup = supervisor_with(fake_spawn(calls.clone(), None), false);
    sup.start(Some("http://127.0.0.1:8788")).await.expect("start");
    assert_eq!(*calls.lock().unwrap(), vec![1]);
    let v1 = sup.status().dashboard_version.clone();

    let dash = sup.restart_dashboard().await;
    assert!(dash.ok, "dashboard: {:?}", dash.system);
    assert_ne!(dash.dashboard_version, v1);
    assert_eq!(*calls.lock().unwrap(), vec![1], "restart de dashboard não respawna o core");

    let restarted = sup.restart_all(true).await;
    assert!(restarted.ok, "restart_all: {:?}", restarted.error);
    assert_eq!(*calls.lock().unwrap(), vec![1, 2]);
    let status = sup.status();
    assert_eq!(status.generation, 2);
    assert_eq!(status.status, novidia_backend::supervisor::RestartPhase::Idle);
    assert!(status.last_completed_at.is_some());

    sup.close().await;
}

#[tokio::test]
async fn dashboard_assets_do_supervisor_tem_content_type() {
    // O supervisor é quem serve o painel publicamente; sem Content-Type +
    // nosniff o navegador mostrava o HTML como texto puro.
    let dir = std::env::temp_dir().join(format!("novidia-sup-dash-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("assets")).unwrap();
    std::fs::write(dir.join("index.html"), "<!doctype html><title>painel</title>").unwrap();
    std::fs::write(dir.join("assets").join("style.css"), "body{}").unwrap();

    let calls: Arc<Mutex<Vec<i64>>> = Arc::new(Mutex::new(Vec::new()));
    let sup = Supervisor::new(SupervisorOptions {
        dashboard_dir: dir.clone(),
        spawn_core: fake_spawn(calls, None),
        build_dashboard: Arc::new(|| Box::pin(async { Ok(()) })),
        validate_core: None,
        drain_timeout_ms: Some(5_000),
        readiness_timeout_ms: Some(5_000),
        public_origin: Some("http://127.0.0.1:8788".to_string()),
    });

    let get = |path: &str| novidia_backend::http::types::HttpRequest {
        method: "GET".to_string(),
        url: format!("http://127.0.0.1:8788{path}"),
        path: path.to_string(),
        query: Vec::new(),
        headers: vec![("host".to_string(), "127.0.0.1:8788".to_string())],
        body: Vec::new(),
        signal: novidia_backend::proxy::signal::AbortSignal::new(),
    };
    let content_type = |resp: &novidia_backend::http::types::HttpResponse| {
        resp.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case("content-type"))
            .map(|(_, v)| v.clone())
    };

    let resp = sup.handle_fetch(&get("/")).await.expect("resposta /");
    assert_eq!(resp.status, 200);
    assert_eq!(content_type(&resp).as_deref(), Some("text/html; charset=utf-8"));

    let resp = sup.handle_fetch(&get("/assets/style.css")).await.expect("resposta css");
    assert_eq!(resp.status, 200);
    assert_eq!(content_type(&resp).as_deref(), Some("text/css; charset=utf-8"));

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn falha_no_build_do_dashboard_retorna_erro_sem_travar_nem_respawn() {
    let calls: Arc<Mutex<Vec<i64>>> = Arc::new(Mutex::new(Vec::new()));
    let sup = Supervisor::new(SupervisorOptions {
        dashboard_dir: std::path::PathBuf::from("/tmp/novidia-supervisor-test"),
        spawn_core: fake_spawn(calls.clone(), None),
        build_dashboard: Arc::new(|| Box::pin(async { Err("build simulado falhou".to_string()) })),
        validate_core: None,
        drain_timeout_ms: Some(5_000),
        readiness_timeout_ms: Some(5_000),
        public_origin: Some("http://127.0.0.1:8788".to_string()),
    });
    sup.start(None).await.expect("start");
    let dash = sup.restart_dashboard().await;
    assert!(!dash.ok);
    assert_eq!(dash.system["error"], "build simulado falhou");
    assert_eq!(*calls.lock().unwrap(), vec![1], "core não foi tocado");
    sup.close().await;
}

#[tokio::test]
async fn validacao_falhando_mantem_core_antigo_e_falha_de_spawn_reporta_erro() {
    let calls: Arc<Mutex<Vec<i64>>> = Arc::new(Mutex::new(Vec::new()));
    let sup = supervisor_with(fake_spawn(calls.clone(), None), true);
    sup.start(None).await.expect("start");
    let failed = sup.restart_all(true).await;
    assert!(!failed.ok);
    assert_eq!(failed.error.as_deref(), Some("validação simulada falhou"));
    assert_eq!(*calls.lock().unwrap(), vec![1], "nada novo foi spawnado");
    assert_eq!(sup.status().generation, 1);
    sup.close().await;

    // spawn que falha na geração 2: erro propagado, sem core ativo novo
    let calls2: Arc<Mutex<Vec<i64>>> = Arc::new(Mutex::new(Vec::new()));
    let sup2 = supervisor_with(fake_spawn(calls2.clone(), Some(1)), false);
    sup2.start(None).await.expect("start2");
    let failed2 = sup2.restart_all(false).await;
    assert!(!failed2.ok);
    assert!(failed2.error.unwrap_or_default().contains("spawn recusado"), "erro propagado");
    sup2.close().await;
}
