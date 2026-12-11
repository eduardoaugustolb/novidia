//! `serveProxy` — port de `backend/http.ts` (sobe o core como processo
//! supervisionado ou direto).

use super::proxy::{default_predict, DashboardPort, HandlerOptions, ProxyCore, ProxySource};
use super::server::{build_router, AppState};
use crate::backend_hub::{resolve_novidia_home, BackendHubOptions};
use crate::dashboard_state::DashboardState;
use crate::proxy::config::print_configuration;
use std::path::PathBuf;
use std::sync::Arc;

pub async fn serve_proxy(
    sources: Vec<ProxySource>,
    dashboard: Option<Arc<dyn DashboardPort>>,
    mut options: HandlerOptions,
) -> Result<(), String> {
    let supervisor_origin = std::env::var("PLAYGROUND_SUPERVISOR_PUBLIC_ORIGIN")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let supervisor_pid: i64 = std::env::var("PLAYGROUND_SUPERVISOR_PID")
        .ok()
        .and_then(|v| v.trim().parse().ok())
        .filter(|p| *p > 0)
        .unwrap_or(-1);

    // hubDefaults do TS: autoSpawnHost true salvo instância existente.
    match &mut options.backend_hub {
        Some(super::proxy::HubOpt::Hub(_)) => {}
        Some(super::proxy::HubOpt::Options(opts)) => {
            if opts.auto_spawn_host.is_none() {
                opts.auto_spawn_host = Some(true);
            }
        }
        None => {
            let mut opts = BackendHubOptions::default();
            opts.auto_spawn_host = Some(true);
            options.backend_hub = Some(super::proxy::HubOpt::Options(Box::new(opts)));
        }
    }
    let on_listening = options.on_listening.take();
    let port_wanted = options.port.unwrap_or_else(|| {
        std::env::var("PLAYGROUND_PORT")
            .ok()
            .and_then(|v| v.trim().parse::<i64>().ok())
            .unwrap_or(8788)
    });

    let proxy = ProxyCore::build(sources, default_predict(), options, dashboard.clone());
    let _ = &proxy;

    let listener = tokio::net::TcpListener::bind(("127.0.0.1", port_wanted as u16))
        .await
        .map_err(|e| e.to_string())?;
    let addr = listener.local_addr().map_err(|e| e.to_string())?;
    let server_url = format!("http://127.0.0.1:{}/", addr.port());
    let app_state = Arc::new(AppState {
        proxy: proxy.clone(),
        supervisor: None,
        shutdown_signal: crate::proxy::signal::AbortSignal::new(),
    });
    let shutdown_signal = app_state.shutdown_signal.clone();
    let server = axum::serve(listener, build_router(app_state.clone())).with_graceful_shutdown(async move {
        shutdown_signal.wait_aborted().await;
    });
    let server_task = tokio::spawn(async move {
        let _ = server.await;
    });

    if let Some(hub) = proxy.backend_hub() {
        let hub_url = supervisor_origin.clone().unwrap_or_else(|| server_url.trim_end_matches('/').to_string());
        let hub_pid = if supervisor_pid > 0 { supervisor_pid } else { std::process::id() as i64 };
        hub.start(Some(&hub_url), Some(hub_pid)).await;
    }

    let config_rows: Vec<(String, String)> = proxy
        .configuration(None)
        .into_iter()
        .map(|(k, v)| (k, v))
        .collect();
    let config_refs: Vec<(&str, String)> = config_rows.iter().map(|(k, v)| (k.as_str(), v.clone())).collect();
    print_configuration("serve", &config_refs);

    if let Some(cb) = &on_listening {
        cb(addr.port() as i64, server_url.clone());
    } else {
        eprintln!("Aurea Playground proxy at {server_url}");
        if dashboard.is_some() {
            eprintln!("Dashboard: {server_url}");
        }
    }

    let proxy2 = proxy.clone();
    tokio::spawn(async move {
        proxy2.warm_metadata().await;
    });
    let proxy3 = proxy.clone();
    tokio::spawn(async move {
        if let Err(e) = proxy3.warm().await {
            eprintln!("Playground: falha ao abrir o navegador no boot ({e}); nova tentativa na primeira request.");
        }
    });

    // aguarda SIGINT/SIGTERM
    let mut sigint = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::interrupt())
        .map_err(|e| e.to_string())?;
    let mut sigterm = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        .map_err(|e| e.to_string())?;
    tokio::select! {
        _ = sigint.recv() => {}
        _ = sigterm.recv() => {}
    }
    app_state.shutdown_signal.abort();
    proxy.close().await;
    if let Some(d) = &dashboard {
        let _ = &d.state();
        // DashboardState fecha ao dropar a conexão; nada explícito aqui.
    }
    let _ = server_task.await;
    Ok(())
}

pub fn _unused(_: PathBuf, _: Option<Arc<DashboardState>>) {
    let _ = resolve_novidia_home(None);
}
