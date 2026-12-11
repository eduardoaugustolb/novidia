//! Execução dos comandos da CLI — port das ações de `backend/cli.ts`.

use super::dashboard::CliDashboard;
use super::paths::{account_paths, has_local_account, local_accounts, rename_profile, state_for};
use crate::dashboard_state::{load_dashboard_settings, open_dashboard_state};
use crate::identity::{has_configured_proxy, identity_for_env, mask_enabled, process_env};
use crate::identity_options::LaunchBase;
use crate::models::{adapter, ModelId};
use crate::playground::account::capture_account_identity;
use crate::playground::cdp::Locator;
use crate::playground::page::{ask as page_ask, playground_signed_in};
use crate::playground::session::{
    launch_profile, profile_owner, run_login, run_worker, save_storage_state, SharedBrowser, LoginStrategy,
};
use crate::proxy::config::{playground_state_dir, print_configuration};
use crate::proxy::signal::AbortSignal;
use crate::supervisor::process::{run_dashboard_build, spawn_core_process, validate_core_modules, SpawnCoreOptions};
use crate::supervisor::Supervisor;
use crate::updater;
use serde_json::json;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

fn repo_root() -> PathBuf {
    updater::repo_root_from_cwd()
}

fn launch_base(headed: bool) -> LaunchBase {
    let env = process_env();
    LaunchBase {
        headless: Some(!headed),
        executable_path: crate::identity::resolve_chromium_binary(&env).map(|p| p.to_string_lossy().into_owned()),
        ..Default::default()
    }
}

fn runtime_settings(db_path: &Path) -> (bool, bool) {
    let settings = load_dashboard_settings(db_path);
    let device_mask = match settings.get("deviceMask") {
        Some(serde_json::Value::Bool(b)) => *b,
        _ => mask_enabled(),
    };
    let rotation = match settings.get("rotateDeviceMask") {
        Some(serde_json::Value::Bool(b)) => *b,
        _ => {
            let raw = std::env::var("PLAYGROUND_DEVICE_MASK_ROTATE").unwrap_or_default();
            let value = raw.trim().to_lowercase();
            !(value == "0" || value == "off" || value == "false" || value == "nao" || value == "não")
        }
    };
    (device_mask, rotation)
}

fn browser_configuration(headed: bool, device_mask: bool, rotation: bool) -> Vec<(String, String)> {
    vec![
        (
            "Navegador".to_string(),
            if headed { "Chromium com janela".to_string() } else { "Chromium sem janela".to_string() },
        ),
        ("Máscara de dispositivo".to_string(), if device_mask { "Ativa".to_string() } else { "Desativada".to_string() }),
        (
            "Regras de proxy de saída".to_string(),
            if has_configured_proxy(&process_env()) { "Configuradas".to_string() } else { "Nenhuma (o IP não muda)".to_string() },
        ),
        (
            "Troca de máscara após stall local".to_string(),
            if rotation { "Ativa".to_string() } else { "Desativada".to_string() },
        ),
    ]
}

fn mkdir_700(path: &Path) -> Result<(), String> {
    std::fs::create_dir_all(path).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700));
    }
    Ok(())
}

pub async fn run_update(args: &super::UpdateArgs) -> Result<i32, String> {
    let fetch = updater::ReqwestFetch {
        client: reqwest::Client::new(),
        timeout: std::time::Duration::from_secs(10),
    };
    let env = process_env();
    let status = updater::check_for_update(
        &fetch,
        &updater::CheckOptions {
            repo: None,
            force: args.force,
            novidia_home: None,
            current_version: None,
            token: None,
            now_ms: None,
        },
        &env,
    )
    .await;
    if status.error.is_some() && args.requested_tag.is_none() {
        eprintln!("Falha ao verificar atualizações: {}", status.error.clone().unwrap_or_default());
        return Ok(1);
    }
    if args.check_only {
        if status.update_available {
            if let Some(tag) = &status.tag {
                println!("Nova versão disponível: {tag} (atual: v{}).", status.current);
            }
            if let Some(url) = &status.url {
                println!("Release: {url}");
            }
        } else {
            println!("Novidia backend já está atualizado (v{}).", status.current);
        }
        return Ok(0);
    }
    let target_tag = args.requested_tag.clone().or_else(|| status.tag.clone());
    let Some(target_tag) = target_tag else {
        println!("Novidia backend já está atualizado (v{}).", status.current);
        return Ok(0);
    };
    if args.requested_tag.is_none() && !status.update_available {
        println!("Novidia backend já está atualizado (v{}).", status.current);
        return Ok(0);
    }
    println!("Aplicando atualização do backend para {target_tag}...");
    let spawn = updater::ProcessSpawn;
    let result = updater::apply_backend_update(
        &fetch,
        &spawn,
        &updater::ApplyOptions {
            tag: &target_tag,
            repo: None,
            backend_dir: None,
            novidia_home: None,
            current_version: None,
            token: None,
            now_ms: None,
        },
        &env,
    )
    .await;
    if !result.ok {
        eprintln!("Falha ao atualizar: {}", result.error.clone().unwrap_or_else(|| "erro desconhecido".to_string()));
        return Ok(1);
    }
    println!("Atualizado de v{} para v{}.", result.from, result.to);
    if result.restart_required {
        println!("Reinicie o proxy para carregar a nova versão (ex.: bun run novidia restart).");
    }
    Ok(0)
}

pub async fn run_parsed(parsed: &super::ParsedArgs) -> Result<i32, String> {
    let root = playground_state_dir();
    let db_path = root.join("dashboard.sqlite");
    match parsed.command.as_str() {
        "rename" => {
            let (from, to) = (&parsed.rest[0], &parsed.rest[1]);
            state_for(&root, from)?;
            state_for(&root, to)?;
            print_configuration("rename", &[("Conta atual", from.clone()), ("Novo nome", to.clone())]);
            rename_profile(&root, from, to).await?;
            let state = open_dashboard_state(&db_path);
            state.rename(from, to);
            println!("Perfil renomeado para {to}.");
            Ok(0)
        }
        "logout" => {
            if parsed.selected_accounts.len() != 1 {
                return Err(format!(
                    "Informe uma conta com --account.\nConsulte bun run playground logout --help."
                ));
            }
            let name = parsed.selected_accounts[0].clone();
            let paths = account_paths(&root, &name)?;
            print_configuration("logout", &[("Conta", name.clone())]);
            if !has_local_account(&root, &name)? {
                println!("Perfil local não encontrado para {name}.");
                return Ok(0);
            }
            if profile_owner(&paths.profile).await.is_some()
                || crate::playground::session::running_worker_pid(&paths.worker).await.is_some()
            {
                return Err(format!(
                    "O perfil {name} está em uso. Pare o proxy ou feche o Chromium e tente novamente."
                ));
            }
            let _ = std::fs::remove_file(&paths.storage_state);
            let _ = std::fs::remove_dir_all(&paths.profile);
            let state_dir = state_for(&root, &name)?;
            let _ = std::fs::remove_file(crate::playground::account::account_identity_path(&state_dir));
            let _ = std::fs::remove_file(crate::playground::account::account_login_flow_path(&state_dir));
            if db_path.exists() {
                let state = open_dashboard_state(&db_path);
                state.remove(&name);
            }
            println!("Sessão local removida para {name}.");
            Ok(0)
        }
        "restart" => run_restart(parsed).await,
        "serve" => run_serve(parsed, &root, &db_path).await,
        "ask" => run_ask(parsed, &root, &db_path).await,
        "login" => {
            let (device_mask, rotation) = runtime_settings(&db_path);
            let configuration = browser_command_configuration(parsed, device_mask, rotation);
            print_configuration_refs("login", &configuration);
            let paths = account_paths(&root, &parsed.account)?;
            mkdir_700(&state_for(&root, &parsed.account)?)?;
            let model = ModelId::from_id(&parsed.model).unwrap_or(ModelId::Kimi);
            let options = launch_base(parsed.headed);
            let strategy = if parsed.record_login {
                LoginStrategy { auto: Some(false), record: Some(true), fresh: Some(true) }
            } else {
                LoginStrategy::default()
            };
            run_login(&paths, &options, model, None, &parsed.account, device_mask, &strategy).await?;
            Ok(0)
        }
        "worker" => {
            let (device_mask, rotation) = runtime_settings(&db_path);
            let configuration = browser_command_configuration(parsed, device_mask, rotation);
            print_configuration_refs("worker", &configuration);
            let paths = account_paths(&root, &parsed.account)?;
            let model = ModelId::from_id(&parsed.model).unwrap_or(ModelId::Kimi);
            let options = launch_base(parsed.headed);
            run_worker(&paths, &options, model, &parsed.account, Some(device_mask)).await?;
            Ok(0)
        }
        _ => Err(format!("{}: comando não portado para execução.", parsed.command)),
    }
}

fn print_configuration_refs(command: &str, rows: &[(String, String)]) {
    let refs: Vec<(&str, String)> = rows.iter().map(|(k, v)| (k.as_str(), v.clone())).collect();
    print_configuration(command, &refs);
}

fn browser_command_configuration(parsed: &super::ParsedArgs, device_mask: bool, rotation: bool) -> Vec<(String, String)> {
    let mut rows = browser_configuration(parsed.headed, device_mask, rotation);
    rows.push(("Conta".to_string(), parsed.account.clone()));
    rows.push(("Modelo".to_string(), parsed.model.clone()));
    rows.push(("Chaves da API NVIDIA".to_string(), "Nenhuma neste comando".to_string()));
    if parsed.command == "ask" {
        rows.push(("Ferramentas".to_string(), if parsed.tools { "Ativas".to_string() } else { "Desativadas".to_string() }));
    }
    rows
}

async fn run_restart(parsed: &super::ParsedArgs) -> Result<i32, String> {
    let port: i64 = std::env::var("PLAYGROUND_PORT").ok().and_then(|v| v.trim().parse().ok()).unwrap_or(8788);
    let origin = format!("http://127.0.0.1:{port}");
    let dashboard_only = parsed.dashboard_only;
    print_configuration("restart", &[
        ("Proxy", origin.clone()),
        ("Escopo", if dashboard_only { "Dashboard".to_string() } else { "Proxy e dashboard".to_string() }),
    ]);
    let client = reqwest::Client::new();
    let response = client
        .post(format!("{origin}/dashboard/restart"))
        .header("origin", &origin)
        .header("content-type", "application/json")
        .body(json!({"scope": if dashboard_only { "dashboard" } else { "all" }, "wait": true}).to_string())
        .send()
        .await
        .map_err(|_| format!("Não foi possível conectar ao proxy em {origin}."))?;
    let status = response.status().as_u16();
    let result: serde_json::Value = response.json().await.unwrap_or(serde_json::Value::Null);
    if !(200..300).contains(&(status as i64)) || result.get("ok") == Some(&serde_json::Value::Bool(false)) {
        let detail = result
            .get("error")
            .and_then(|e| e.get("message"))
            .and_then(|m| m.as_str())
            .map(|s| s.to_string())
            .or_else(|| result.get("error").and_then(|e| e.as_str()).map(|s| s.to_string()))
            .unwrap_or_else(|| format!("HTTP {status}"));
        return Err(detail);
    }
    if dashboard_only {
        println!("Dashboard reconstruído e recarregado.");
    } else {
        let generation = result
            .get("system")
            .and_then(|s| s.get("restart"))
            .and_then(|r| r.get("generation"))
            .cloned()
            .unwrap_or_else(|| json!("?"));
        println!("Proxy reiniciado sem interrupções (geração #{}).", generation);
    }
    Ok(0)
}

async fn run_ask(parsed: &super::ParsedArgs, root: &Path, db_path: &Path) -> Result<i32, String> {
    let (device_mask, rotation) = runtime_settings(db_path);
    let configuration = browser_command_configuration(parsed, device_mask, rotation);
    print_configuration_refs("ask", &configuration);
    if !has_local_account(root, &parsed.account)? {
        let available = local_accounts(root)?;
        let detail = if !available.is_empty() {
            format!("Use --account NOME para selecionar uma conta salva ({}).", available.join(", "))
        } else {
            format!("Use bun playground login --account {} para autenticar.", parsed.account)
        };
        return Err(format!("A conta \"{}\" não tem sessão local. {}", parsed.account, detail));
    }
    let paths = account_paths(root, &parsed.account)?;
    mkdir_700(&state_for(root, &parsed.account)?)?;
    let model = ModelId::from_id(&parsed.model).unwrap_or(ModelId::Kimi);
    let options = launch_base(parsed.headed);
    if let Some(owner) = profile_owner(&paths.profile).await {
        return Err(format!(
            "O perfil do Chromium está em uso (pid {owner}). Pare a destilação ou use ./reauth para reautenticar com ela rodando."
        ));
    }
    let shared = SharedBrowser::new(options.clone(), device_mask);
    let answer = ask_with_browser(&shared, parsed, &paths, model, device_mask).await;
    shared.close().await;
    let answer = answer?;
    println!("{answer}");
    Ok(0)
}

async fn ask_with_browser(
    shared: &Arc<SharedBrowser>,
    parsed: &super::ParsedArgs,
    paths: &crate::playground::session::AccountPaths,
    model: ModelId,
    _device_mask: bool,
) -> Result<String, String> {
    let ctx = shared.open_context(&parsed.account, paths, None).await?;
    let headed = parsed.headed;
    let mut persist_session = false;
    let result: Result<String, String> = async {
        let mut pages = ctx.pages();
        let page = if pages.is_empty() {
            ctx.new_page().await.map_err(|e| e)?
        } else {
            pages.remove(0)
        };
        let target_url = adapter(model.as_str()).map(|a| a.page).unwrap_or("");
        page.goto(target_url, 30_000).await.map_err(|e| e)?;
        if headed && !playground_signed_in(&page).await.unwrap_or(false) {
            eprintln!(
                "Aguardando a sessão de \"{}\". Se aparecer Login, autentique-se e volte ao Playground.",
                parsed.account
            );
        }
        let profile_locator = Locator::css("header button[aria-label=\"Profile\"]");
        let wait_timeout = if headed { 300_000 } else { 15_000 };
        if let Err(e) = page
            .wait_for_locator(&profile_locator, crate::playground::cdp::WaitState::Visible, wait_timeout)
            .await
        {
            if e.starts_with("Timeout") {
                return Err(format!(
                    "O Playground não confirmou a sessão de \"{}\". Use bun playground login --account {}.",
                    parsed.account, parsed.account
                ));
            }
            return Err(e);
        }
        persist_session = headed;
        let answer = crate::playground::page::ask(&page, &parsed.prompt, headed, parsed.tools, false, model, None)
            .await
            .map_err(|e| e.to_string())?;
        persist_session = true;
        Ok(answer)
    }
    .await;
    if persist_session {
        let _ = save_storage_state(&ctx, &paths.storage_state).await;
        let state_dir = crate::playground::account::parent_account_dir(&paths.storage_state);
        let _ = capture_account_identity(&state_dir, &crate::playground::account::now_iso());
    }
    ctx.close().await;
    result
}

async fn run_serve(parsed: &super::ParsedArgs, root: &Path, db_path: &Path) -> Result<i32, String> {
    let help_hint = "Consulte bun run playground serve --help.";
    if parsed.all_accounts && !parsed.selected_accounts.is_empty() {
        return Err(format!("Use --all-accounts ou --account, uma opção por vez.\n{help_hint}"));
    }
    let env_accounts_set = std::env::var("PLAYGROUND_ACCOUNTS").is_ok();
    let mut names: Vec<String> = if !parsed.selected_accounts.is_empty() {
        parsed.selected_accounts.clone()
    } else if parsed.all_accounts {
        Vec::new()
    } else {
        std::env::var("PLAYGROUND_ACCOUNTS")
            .unwrap_or_else(|_| "default".to_string())
            .split(',')
            .map(|s| s.trim().to_string())
            .collect()
    };
    if parsed.all_accounts {
        names = local_accounts(root)?;
    }
    let mut profiles: Vec<String> = Vec::new();
    for n in names {
        if !profiles.contains(&n) {
            profiles.push(n);
        }
    }
    let mut found: Vec<String> = Vec::new();
    for name in &profiles {
        state_for(root, name)?;
        if has_local_account(root, name)? {
            found.push(name.clone());
        } else if !parsed.all_accounts && (!parsed.selected_accounts.is_empty() || env_accounts_set) {
            return Err(format!("Perfil não encontrado. Execute bun playground login --account {name}."));
        }
    }

    let (device_mask, rotation) = if parsed.core_mode {
        (true, true)
    } else {
        runtime_settings(db_path)
    };
    let _ = rotation;

    if !parsed.core_mode {
        return run_supervisor_serve(parsed, root, found).await;
    }
    run_core_serve(parsed, root, db_path, found, device_mask).await
}

async fn run_core_serve(
    parsed: &super::ParsedArgs,
    root: &Path,
    db_path: &Path,
    found: Vec<String>,
    device_mask: bool,
) -> Result<i32, String> {
    let env = process_env();
    let api_sources = if parsed.nvidia_api {
        crate::proxy::transports::nvidia_api::load_nvidia_api_sources(&env).await
    } else {
        Vec::new()
    };
    if parsed.nvidia_api && api_sources.is_empty() {
        let hint = "Nenhuma chave da API da NVIDIA pôde ser carregada. Confira NVIDIA_API_KEY e NVIDIA_API_KEY_2 no Fish ou o arquivo de PLAYGROUND_KEYS_FILE.";
        if found.is_empty() {
            return Err(hint.to_string());
        }
        eprintln!("{hint} Iniciando com os perfis do Playground.");
    }
    mkdir_700(root)?;
    let state = Arc::new(open_dashboard_state(db_path));
    let options = launch_base(parsed.headed);
    let shared = SharedBrowser::new(options.clone(), device_mask);
    let configuration_rows = browser_configuration(parsed.headed, device_mask, true);
    let dashboard = Arc::new(CliDashboard {
        root: root.to_path_buf(),
        repo_root: repo_root(),
        state: state.clone(),
        shared: shared.clone(),
        device_mask,
        configuration_rows,
        launch_options: options.clone(),
    });
    let mut sources: Vec<crate::http::proxy::ProxySource> = Vec::new();
    for account in &found {
        let paths = account_paths(root, account)?;
        let source = Arc::new(crate::playground::session::SharedBrowserSource {
            shared: shared.clone(),
            account: account.clone(),
            paths,
        });
        sources.push(crate::http::proxy::ProxySource::from_handle(
            crate::proxy::transports::playground::BrowserHandle::Source(source),
            Some(account.clone()),
        ));
    }
    for source in api_sources {
        sources.push(crate::http::proxy::ProxySource::NvidiaApi(Arc::new(source)));
    }
    let mut handler_options = crate::http::proxy::HandlerOptions::default();
    handler_options.glm_min_output_tokens = parsed.glm_min_output_tokens;
    handler_options.port = Some(0);
    handler_options.predict_is_generate = true;
    let shared2 = shared.clone();
    handler_options.on_close = Some(Arc::new(move || {
        let shared = shared2.clone();
        Box::pin(async move {
            shared.close().await;
        })
    }));
    handler_options.on_listening = Some(Arc::new(|port: i64, _url: String| {
        println!("PLAYGROUND_CORE_READY:{}", json!({"port": port}));
    }));
    crate::http::serve::serve_proxy(sources, Some(dashboard), handler_options).await?;
    Ok(0)
}

async fn run_supervisor_serve(
    parsed: &super::ParsedArgs,
    root: &Path,
    _found: Vec<String>,
) -> Result<i32, String> {
    let repo = repo_root();
    mkdir_700(root)?;
    run_dashboard_build(&repo).await?;
    let mut core_args: Vec<String> = vec!["serve".to_string(), "--core".to_string()];
    if parsed.all_accounts {
        core_args.push("--all-accounts".to_string());
    }
    for name in &parsed.selected_accounts {
        core_args.push("--account".to_string());
        core_args.push(name.clone());
    }
    if parsed.nvidia_api {
        core_args.push("--nvidia-api".to_string());
    }
    if let Some(glm) = parsed.glm_min_output_tokens {
        core_args.push("--glm-min-output-tokens".to_string());
        core_args.push(glm.to_string());
    }
    let repo2 = repo.clone();
    let core_args2 = core_args.clone();
    let spawn_core: crate::supervisor::SpawnCoreFn = Arc::new(move |ctx: crate::supervisor::SpawnContext| {
        let repo = repo2.clone();
        let args = core_args2.clone();
        Box::pin(async move {
            spawn_core_process(SpawnCoreOptions {
                exe_path: None,
                args,
                cwd: repo,
                env: vec![
                    ("PLAYGROUND_SUPERVISOR_TOKEN".to_string(), ctx.token),
                    ("PLAYGROUND_SUPERVISOR_PUBLIC_ORIGIN".to_string(), ctx.public_origin),
                    ("PLAYGROUND_SUPERVISOR_PID".to_string(), std::process::id().to_string()),
                ],
                startup_timeout_ms: 20_000,
            })
            .await
        })
    });
    let repo3 = repo.clone();
    let supervisor = Supervisor::new(crate::supervisor::SupervisorOptions {
        dashboard_dir: repo.join("dashboard").join("dist"),
        spawn_core,
        build_dashboard: Arc::new(move || {
            let repo = repo3.clone();
            Box::pin(async move { run_dashboard_build(&repo).await })
        }),
        validate_core: Some(Arc::new(move || {
            let repo = repo.clone();
            Box::pin(async move { validate_core_modules(&repo).await })
        })),
        drain_timeout_ms: None,
        readiness_timeout_ms: None,
        public_origin: None,
    });

    // servidor externo mínimo (proxy core vazio só para o estado do axum)
    let empty_proxy = crate::http::proxy::ProxyCore::build(
        Vec::new(),
        crate::http::proxy::default_predict(),
        crate::http::proxy::HandlerOptions::default(),
        None,
    );
    let port_wanted: i64 = std::env::var("PLAYGROUND_PORT")
        .ok()
        .and_then(|v| v.trim().parse().ok())
        .unwrap_or(8788);
    let (outcome, app_state) = crate::http::server::serve_with_supervisor(empty_proxy, supervisor.clone(), port_wanted).await?;
    supervisor.start(Some(outcome.url.trim_end_matches('/'))).await.map_err(|e| e.to_string())?;

    let supervisor_file = root.join("supervisor.json");
    let payload = json!({
        "pid": std::process::id(),
        "port": outcome.port,
        "startedAt": chrono::Utc::now().format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string()
    });
    let _ = write_600(&supervisor_file, &serde_json::to_string(&payload).unwrap_or_default());

    eprintln!("Aurea Playground proxy at {}", outcome.url);
    eprintln!("Dashboard: {}", outcome.url);

    let mut sigint = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::interrupt())
        .map_err(|e| e.to_string())?;
    let mut sigterm = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        .map_err(|e| e.to_string())?;
    let mut sigusr2 = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::user_defined2())
        .map_err(|e| e.to_string())?;
    let mut sighup = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::hangup())
        .map_err(|e| e.to_string())?;
    loop {
        tokio::select! {
            _ = sigint.recv() => break,
            _ = sigterm.recv() => break,
            _ = sigusr2.recv() => {
                eprintln!("Supervisor: reinício gracioso solicitado...");
                let sup = supervisor.clone();
                tokio::spawn(async move {
                    let result = sup.restart_all(true).await;
                    if result.ok {
                        let generation = result.system.get("restart").and_then(|r| r.get("generation")).cloned().unwrap_or(json!(0));
                        eprintln!("Supervisor: proxy reiniciado (geração #{generation}).");
                    } else {
                        eprintln!("Supervisor: reinício falhou: {}", result.error.clone().unwrap_or_default());
                    }
                });
            }
            _ = sighup.recv() => {
                eprintln!("Supervisor: reinício gracioso solicitado...");
                let sup = supervisor.clone();
                tokio::spawn(async move {
                    let result = sup.restart_all(true).await;
                    if result.ok {
                        let generation = result.system.get("restart").and_then(|r| r.get("generation")).cloned().unwrap_or(json!(0));
                        eprintln!("Supervisor: proxy reiniciado (geração #{generation}).");
                    } else {
                        eprintln!("Supervisor: reinício falhou: {}", result.error.clone().unwrap_or_default());
                    }
                });
            }
        }
    }
    let _ = std::fs::remove_file(&supervisor_file);
    remove_owned_backend_file();
    supervisor.close().await;
    app_state.shutdown_signal.abort();
    // pequeno respiro para o axum encerrar
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    Ok(0)
}

fn remove_owned_backend_file() {
    let home = crate::backend_hub::resolve_novidia_home(None);
    let file = home.join("backend.json");
    if let Ok(raw) = std::fs::read_to_string(&file) {
        if let Ok(parsed) = serde_json::from_str::<serde_json::Value>(&raw) {
            if parsed.get("pid").and_then(|p| p.as_i64()) == Some(std::process::id() as i64) {
                let _ = std::fs::remove_file(&file);
            }
        }
    }
}

fn write_600(path: &Path, text: &str) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(path)?;
        file.write_all(text.as_bytes())
    }
    #[cfg(not(unix))]
    {
        std::fs::write(path, text)
    }
}

#[allow(dead_code)]
fn _unused(_: HashMap<String, String>) {}
