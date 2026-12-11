//! Sessões de navegador — port de `backend/playground/session.ts` sobre CDP.

use super::account::{capture_account_identity, parent_account_dir};
use super::cdp::{proxy_server_string, temp_user_data_dir, CdpBrowser, CdpContext, LaunchSpec};
use super::login_flow::{attach_login_recorder, read_login_flow, replay_login};
use super::page::{ask, playground_signed_in};
use crate::identity::{
    device_context_options_env, device_launch_options_env, has_configured_proxy, identity_for_env, mask_enabled_env,
    process_env, shared_browser_launch_options, ContextBase, ContextConfig, LaunchBase,
};
use crate::identity_script::device_script;
use crate::models::ModelId;
use crate::proxy::signal::AbortSignal;
use crate::proxy::transports::playground::BrowserSourcePort;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncBufReadExt, BufReader};

#[derive(Debug, Clone)]
pub struct AccountPaths {
    pub profile: PathBuf,
    pub storage_state: PathBuf,
    pub worker: PathBuf,
    pub request: PathBuf,
    pub ready: PathBuf,
    pub done: PathBuf,
}

pub fn account_paths(state_dir: &Path) -> AccountPaths {
    AccountPaths {
        profile: state_dir.join("nvidia-playground"),
        storage_state: state_dir.join("storage-state.json"),
        worker: state_dir.join("worker.json"),
        request: state_dir.join("reauth.request"),
        ready: state_dir.join("reauth.ready"),
        done: state_dir.join("reauth.done"),
    }
}

async fn sleep_async(ms: i64) {
    tokio::time::sleep(std::time::Duration::from_millis(ms.max(0) as u64)).await;
}

fn msg_of(error: &str) -> String {
    error.to_string()
}

pub fn exists(path: &Path) -> bool {
    path.symlink_metadata().is_ok()
}

pub fn exists_file(path: &Path) -> bool {
    path.metadata().map(|m| m.is_file()).unwrap_or(false)
}

pub fn exists_dir(path: &Path) -> bool {
    path.metadata().map(|m| m.is_dir()).unwrap_or(false)
}

static PARTIAL_CONTEXTS: Mutex<Option<HashSet<usize>>> = Mutex::new(None);
static STATE_SAVES: Mutex<Option<HashMap<PathBuf, Arc<tokio::sync::Mutex<()>>>>> = Mutex::new(None);
static MIGRATIONS: Mutex<Option<HashMap<PathBuf, Arc<tokio::sync::Mutex<()>>>>> = Mutex::new(None);
static LAST_DIAGNOSTIC: Mutex<i64> = Mutex::new(0);

pub fn mark_partial_storage_context(context: &CdpContext) {
    let key = context as *const CdpContext as usize;
    PARTIAL_CONTEXTS.lock().unwrap().get_or_insert_with(HashSet::new).insert(key);
}

fn is_partial(context: &CdpContext) -> bool {
    let key = context as *const CdpContext as usize;
    PARTIAL_CONTEXTS
        .lock()
        .unwrap()
        .as_ref()
        .map(|s| s.contains(&key))
        .unwrap_or(false)
}

fn save_lock_for(path: &Path) -> Arc<tokio::sync::Mutex<()>> {
    STATE_SAVES
        .lock()
        .unwrap()
        .get_or_insert_with(HashMap::new)
        .entry(path.to_path_buf())
        .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(())))
        .clone()
}

/// Persiste cookies/localStorage de forma atômica em `storage-state.json`.
pub async fn save_storage_state(context: &CdpContext, file_path: &Path) -> Result<bool, String> {
    let partial = is_partial(context);
    let lock = save_lock_for(file_path);
    let _guard = lock.lock().await;
    let mut state = context.storage_state().await.map_err(|e| e.to_string())?;
    let has_cookies = state.get("cookies").and_then(|c| c.as_array()).map(|a| !a.is_empty()).unwrap_or(false);
    let has_origins = state.get("origins").and_then(|c| c.as_array()).map(|a| !a.is_empty()).unwrap_or(false);
    if !has_cookies && !has_origins && exists_file(file_path) {
        return Ok(false);
    }
    if partial && exists_file(file_path) {
        if let Ok(raw) = std::fs::read_to_string(file_path) {
            if let Ok(existing) = serde_json::from_str::<Value>(&raw) {
                let mut preserved: Vec<(String, Value)> = Vec::new();
                if let Some(origins) = existing.get("origins").and_then(|o| o.as_array()) {
                    for entry in origins {
                        if entry.get("indexedDB").map(|v| !v.is_null()).unwrap_or(false) {
                            if let Some(origin) = entry.get("origin").and_then(|v| v.as_str()) {
                                preserved.push((origin.to_string(), entry.get("indexedDB").cloned().unwrap()));
                            }
                        }
                    }
                }
                if !preserved.is_empty() {
                    if let Some(origins) = state.get_mut("origins").and_then(|o| o.as_array_mut()) {
                        for entry in origins.iter_mut() {
                            if let Some(origin) = entry.get("origin").and_then(|v| v.as_str()) {
                                if let Some((_, idb)) = preserved.iter().find(|(o, _)| o == origin) {
                                    if let Some(obj) = entry.as_object_mut() {
                                        obj.insert("indexedDB".to_string(), idb.clone());
                                    }
                                }
                            }
                        }
                        let existing_origins: Vec<String> = origins
                            .iter()
                            .filter_map(|e| e.get("origin").and_then(|v| v.as_str()).map(|s| s.to_string()))
                            .collect();
                        for (origin, idb) in &preserved {
                            if !existing_origins.contains(origin) {
                                origins.push(json!({"origin": origin, "localStorage": [], "indexedDB": idb}));
                            }
                        }
                    }
                }
            }
        }
    }
    if let Some(parent) = file_path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700));
        }
    }
    let random_suffix: String = {
        use rand::Rng;
        format!("{:06x}", rand::rng().random::<u32>() & 0xff_ffff)
    };
    let tmp = PathBuf::from(format!(
        "{}.{}.{}.{}.tmp",
        file_path.display(),
        std::process::id(),
        chrono::Utc::now().timestamp_millis(),
        random_suffix
    ));
    let text = serde_json::to_string(&state).unwrap_or_default();
    let write_result = (|| {
        write_file_600(&tmp, &text)?;
        std::fs::rename(&tmp, file_path)
    })();
    if write_result.is_err() {
        let _ = std::fs::remove_file(&tmp);
        return Err(write_result.unwrap_err().to_string());
    }
    Ok(true)
}

fn write_file_600(path: &Path, text: &str) -> std::io::Result<()> {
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

async fn wait_for_file(path: &Path, timeout_ms: i64) -> Result<(), String> {
    let deadline = std::time::Instant::now() + std::time::Duration::from_millis(timeout_ms.max(1) as u64);
    while std::time::Instant::now() < deadline {
        if exists(path) {
            return Ok(());
        }
        sleep_async(500).await;
    }
    Err(format!("Tempo esgotado aguardando {}", path.display()))
}

pub async fn running_worker_pid(worker_file: &Path) -> Option<i64> {
    let raw = std::fs::read_to_string(worker_file).ok()?;
    let parsed: Value = serde_json::from_str(&raw).ok()?;
    let pid = parsed.get("pid")?.as_i64()?;
    if pid <= 0 {
        return None;
    }
    if !process_alive(pid) {
        return None;
    }
    if cfg!(target_os = "linux") {
        let cmdline = std::fs::read_to_string(format!("/proc/{pid}/cmdline")).ok()?;
        if !(cmdline.contains("cli.ts") || cmdline.contains("novidia-backend-rust")) {
            return None;
        }
    }
    Some(pid)
}

fn process_alive(pid: i64) -> bool {
    #[cfg(unix)]
    unsafe {
        libc::kill(pid as libc::pid_t, 0) == 0
    }
    #[cfg(not(unix))]
    {
        let _ = pid;
        true
    }
}

/// PID do Chromium que segura o perfil, lido do SingletonLock.
pub async fn profile_owner(profile: &Path) -> Option<i64> {
    let target = std::fs::read_link(profile.join("SingletonLock")).ok()?;
    let text = target.to_string_lossy().into_owned();
    let pid: i64 = text.rsplit('-').next()?.parse().ok()?;
    if pid <= 0 {
        return None;
    }
    if !process_alive(pid) {
        return None;
    }
    Some(pid)
}

pub async fn wait_profile_free(profile: &Path, timeout_ms: i64, signal: Option<&AbortSignal>) -> Result<(), String> {
    let deadline = std::time::Instant::now() + std::time::Duration::from_millis(timeout_ms.max(1) as u64);
    let mut announced = false;
    while std::time::Instant::now() < deadline {
        if let Some(sig) = signal {
            if sig.aborted() {
                return Err(crate::proxy::signal::abort_error(sig).message().to_string());
            }
        }
        if profile_owner(profile).await.is_none() {
            return Ok(());
        }
        if !announced {
            announced = true;
            eprintln!("Playground: perfil do Chromium em uso; aguardando liberar...");
        }
        sleep_async(500).await;
    }
    let owner = profile_owner(profile).await;
    Err(format!(
        "O perfil do Chromium continua em uso (pid {}).",
        owner.map(|p| p.to_string()).unwrap_or_else(|| "desconhecido".to_string())
    ))
}

/// Abre o perfil persistente com a identidade de dispositivo da conta.
pub async fn launch_profile(
    name: &str,
    directory: &Path,
    options: &LaunchBase,
    device_mask: bool,
) -> Result<Arc<CdpContext>, String> {
    let env = process_env();
    let merged = device_launch_options_env(name, options, Some(device_mask), &env);
    let browser = CdpBrowser::launch(LaunchSpec {
        executable_path: merged.executable_path.clone().or_else(|| options.executable_path.clone()),
        args: merged.args.clone(),
        headless: merged.headless != Some(false),
        user_data_dir: directory.to_path_buf(),
        proxy: merged.context.proxy.as_ref().map(proxy_server_string).filter(|s| !s.is_empty()),
    })
    .await?;
    let identity = if device_mask { Some(identity_for_env(name, &env)) } else { None };
    let ctx = Arc::new(CdpContext {
        browser: Arc::downgrade(&browser),
        browser_context_id: None,
        persistent: true,
        options: merged.context.clone(),
        identity,
        noise_blocking: merged.headless != Some(false),
        slim_assets: true,
        pages: Mutex::new(Vec::new()),
        visited_origins: Mutex::new(Vec::new()),
        bindings: Mutex::new(Default::default()),
        init_scripts: Mutex::new(Vec::new()),
        restore_origins: Mutex::new(Vec::new()),
        disposed: Mutex::new(false),
        ever_had_page: Mutex::new(false),
    });
    browser.contexts.lock().unwrap().push(ctx.clone());
    if device_mask {
        let native_viewport = options.headless == Some(false);
        ctx.add_init_script(&device_script(name, native_viewport)).await;
    }
    Ok(ctx)
}

/// Garante `storage-state.json`, migrando uma única vez de um perfil persistente legado.
pub async fn ensure_storage_state(
    account: &str,
    paths: &AccountPaths,
    options: &LaunchBase,
    signal: Option<&AbortSignal>,
    device_mask: Option<bool>,
) -> Result<Option<PathBuf>, String> {
    if exists_file(&paths.storage_state) {
        return Ok(Some(paths.storage_state.clone()));
    }
    if !exists_dir(&paths.profile) {
        return Ok(None);
    }
    let lock = MIGRATIONS
        .lock()
        .unwrap()
        .get_or_insert_with(HashMap::new)
        .entry(paths.storage_state.clone())
        .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(())))
        .clone();
    let _guard = lock.lock().await;
    if exists_file(&paths.storage_state) {
        return Ok(Some(paths.storage_state.clone()));
    }
    wait_profile_free(&paths.profile, 120_000, signal).await?;
    if let Some(sig) = signal {
        if sig.aborted() {
            return Err(crate::proxy::signal::abort_error(sig).message().to_string());
        }
    }
    let mut headed_options = options.clone();
    headed_options.headless = Some(true);
    let ctx = launch_profile(account, &paths.profile, &headed_options, device_mask.unwrap_or_else(|| mask_enabled_env(&process_env()))).await?;
    let migration = async {
        let mut pages = ctx.pages();
        let page = if pages.is_empty() {
            ctx.new_page().await?
        } else {
            pages.remove(0)
        };
        let origin = crate::models::playground_page_for_model(crate::models::DEFAULT_MODEL.as_str())
            .and_then(|url| url::Url::parse(url).ok())
            .map(|u| u.origin().ascii_serialization())
            .unwrap_or_default();
        let _ = page.goto(&origin, 30_000).await;
        save_storage_state(&ctx, &paths.storage_state).await?;
        Ok::<(), String>(())
    }
    .await;
    ctx.close().await;
    migration?;
    if exists_file(&paths.storage_state) {
        eprintln!("Playground: sessão de {account} migrada para storage-state.json.");
        return Ok(Some(paths.storage_state.clone()));
    }
    Ok(None)
}

pub struct SharedBrowser {
    base_options: LaunchBase,
    device_mask: bool,
    per_context_proxy: bool,
    browser: Mutex<Option<Arc<CdpBrowser>>>,
    launch_lock: tokio::sync::Mutex<()>,
    disposed: Mutex<bool>,
}

impl SharedBrowser {
    pub fn new(base_options: LaunchBase, device_mask: bool) -> Arc<Self> {
        let per_context_proxy = has_configured_proxy(&process_env());
        Arc::new(SharedBrowser {
            base_options,
            device_mask,
            per_context_proxy,
            browser: Mutex::new(None),
            launch_lock: tokio::sync::Mutex::new(()),
            disposed: Mutex::new(false),
        })
    }

    pub fn is_connected(&self) -> bool {
        self.browser.lock().unwrap().as_ref().map(|b| !b.is_closed()).unwrap_or(false)
    }

    async fn get_browser(&self, signal: Option<&AbortSignal>) -> Result<Arc<CdpBrowser>, String> {
        if *self.disposed.lock().unwrap() {
            return Err("O proxy está encerrando.".to_string());
        }
        if let Some(sig) = signal {
            if sig.aborted() {
                return Err(crate::proxy::signal::abort_error(sig).message().to_string());
            }
        }
        if let Some(b) = self.browser.lock().unwrap().clone() {
            if !b.is_closed() {
                return Ok(b);
            }
        }
        let _guard = self.launch_lock.lock().await;
        if let Some(b) = self.browser.lock().unwrap().clone() {
            if !b.is_closed() {
                return Ok(b);
            }
        }
        let env = process_env();
        let is_linux = cfg!(target_os = "linux");
        let merged = shared_browser_launch_options(&self.base_options, self.per_context_proxy, is_linux, &env);
        let browser = CdpBrowser::launch(LaunchSpec {
            executable_path: self.base_options.executable_path.clone(),
            args: merged.args.clone(),
            headless: self.base_options.headless != Some(false),
            user_data_dir: temp_user_data_dir("novidia-shared-"),
            proxy: None,
        })
        .await
        .map_err(|e| e)?;
        if *self.disposed.lock().unwrap() {
            browser.close().await;
            return Err("O proxy está encerrando.".to_string());
        }
        *self.browser.lock().unwrap() = Some(browser.clone());
        Ok(browser)
    }

    pub async fn open_context(
        self: &Arc<Self>,
        account: &str,
        paths: &AccountPaths,
        signal: Option<&AbortSignal>,
    ) -> Result<Arc<CdpContext>, String> {
        if *self.disposed.lock().unwrap() {
            return Err("O proxy está encerrando.".to_string());
        }
        let storage_path = ensure_storage_state(account, paths, &self.base_options, signal, Some(self.device_mask)).await?;
        let browser = self.get_browser(signal).await?;
        let env = process_env();
        let context_options = device_context_options_env(
            account,
            &ContextBase::default(),
            &ContextConfig {
                shared_proxy_placeholder: self.per_context_proxy,
                native_viewport: self.base_options.headless == Some(false),
                device_mask: Some(self.device_mask),
            },
            &env,
        );
        let storage_state_json: Option<Value> = match &storage_path {
            Some(p) => std::fs::read_to_string(p).ok().and_then(|t| serde_json::from_str(&t).ok()),
            None => None,
        };
        let identity = if self.device_mask { Some(identity_for_env(account, &env)) } else { None };
        let ctx = browser
            .new_context(
                context_options,
                identity,
                true,
                self.base_options.headless != Some(false),
                storage_state_json.as_ref(),
            )
            .await?;
        if let Some(sig) = signal {
            if sig.aborted() {
                ctx.close().await;
                return Err(crate::proxy::signal::abort_error(sig).message().to_string());
            }
        }
        if self.device_mask {
            ctx.add_init_script(&device_script(account, self.base_options.headless == Some(false))).await;
        }
        Ok(ctx)
    }

    pub async fn close(&self) {
        *self.disposed.lock().unwrap() = true;
        let _guard = self.launch_lock.lock().await;
        let taken = self.browser.lock().unwrap().take();
        if let Some(browser) = taken {
            browser.close().await;
        }
    }
}

pub struct SharedBrowserSource {
    pub shared: Arc<SharedBrowser>,
    pub account: String,
    pub paths: AccountPaths,
}

#[async_trait::async_trait]
impl BrowserSourcePort for SharedBrowserSource {
    async fn launch(&self, signal: &AbortSignal) -> Result<Arc<CdpContext>, String> {
        self.shared.open_context(&self.account, &self.paths, Some(signal)).await
    }
    async fn persist(&self, context: &CdpContext) -> Result<(), String> {
        save_storage_state(context, &self.paths.storage_state).await.map(|_| ())
    }
}

async fn confirm_session(context: &CdpContext, timeout_ms: i64, signal: Option<&AbortSignal>) -> bool {
    let deadline = std::time::Instant::now() + std::time::Duration::from_millis(timeout_ms.max(1) as u64);
    let mut confirmed: Option<usize> = None;
    while std::time::Instant::now() < deadline {
        if let Some(sig) = signal {
            if sig.aborted() {
                return false;
            }
        }
        let mut signed: Option<usize> = None;
        for (i, page) in context.pages().iter().enumerate() {
            if page.is_closed() {
                continue;
            }
            if playground_signed_in(page).await.unwrap_or(false) {
                signed = Some(i);
                break;
            }
        }
        if signed.is_some() && signed == confirmed {
            return true;
        }
        confirmed = signed;
        sleep_async(750).await;
    }
    false
}

#[derive(Debug, Clone, Default)]
pub struct LoginStrategy {
    pub auto: Option<bool>,
    pub record: Option<bool>,
    pub fresh: Option<bool>,
}

pub async fn run_login(
    paths: &AccountPaths,
    options: &LaunchBase,
    model: ModelId,
    signal: Option<&AbortSignal>,
    account: &str,
    device_mask: bool,
    strategy: &LoginStrategy,
) -> Result<(), String> {
    let worker_pid = running_worker_pid(&paths.worker).await;
    if let Some(_pid) = worker_pid {
        let _ = std::fs::remove_file(&paths.ready);
        std::fs::write(&paths.request, std::process::id().to_string()).map_err(|e| e.to_string())?;
        eprintln!("Playground: destilação ativa — aguardando ela liberar o perfil...");
        if let Err(e) = wait_for_file(&paths.ready, 180_000).await {
            let _ = std::fs::remove_file(&paths.request);
            return Err(format!("A destilação não liberou o perfil a tempo. {}", msg_of(&e)));
        }
    } else {
        let _ = std::fs::remove_file(&paths.worker);
        let _ = std::fs::remove_file(&paths.request);
        let _ = std::fs::remove_file(&paths.ready);
        let _ = std::fs::remove_file(&paths.done);
        if let Some(owner) = profile_owner(&paths.profile).await {
            return Err(format!(
                "O perfil do Chromium está em uso (pid {owner}) e não há worker de reautenticação ativo. Se a destilação está rodando, reinicie o serviço uma vez (./restart) para carregar o worker novo e tente ./reauth de novo."
            ));
        }
    }

    let result = run_login_inner(paths, options, model, signal, account, device_mask, strategy, worker_pid.is_some()).await;
    if worker_pid.is_some() {
        let _ = std::fs::remove_file(&paths.ready);
        let _ = std::fs::write(&paths.done, std::process::id().to_string());
        eprintln!("Playground: a destilação vai reabrir o perfil agora.");
    }
    result
}

#[allow(clippy::too_many_arguments)]
async fn run_login_inner(
    paths: &AccountPaths,
    options: &LaunchBase,
    model: ModelId,
    signal: Option<&AbortSignal>,
    account: &str,
    device_mask: bool,
    strategy: &LoginStrategy,
    had_worker: bool,
) -> Result<(), String> {
    let _ = had_worker;
    wait_profile_free(&paths.profile, 120_000, signal).await?;
    let storage_state = ensure_storage_state(account, paths, options, signal, Some(device_mask)).await?;
    let per_context_proxy = has_configured_proxy(&process_env());
    let mut headed = options.clone();
    headed.headless = Some(false);
    let env = process_env();
    let merged = shared_browser_launch_options(&headed, per_context_proxy, cfg!(target_os = "linux"), &env);
    let browser = CdpBrowser::launch(LaunchSpec {
        executable_path: options.executable_path.clone(),
        args: merged.args.clone(),
        headless: false,
        user_data_dir: temp_user_data_dir("novidia-login-"),
        proxy: None,
    })
    .await?;
    let state_dir = parent_account_dir(&paths.storage_state);
    let flow_path = state_dir.join("login-flow.json");
    let start_url = crate::models::playground_page_for_model(model.as_str()).unwrap_or("").to_string();

    let open_context = |browser: &Arc<CdpBrowser>, storage_state: &Option<PathBuf>, fresh: bool| {
        let browser = browser.clone();
        let storage_state = storage_state.clone();
        let account = account.to_string();
        let device_mask = device_mask;
        async move {
            let env = process_env();
            let context_options = device_context_options_env(
                &account,
                &ContextBase::default(),
                &ContextConfig {
                    shared_proxy_placeholder: per_context_proxy,
                    native_viewport: true,
                    device_mask: Some(device_mask),
                },
                &env,
            );
            let identity = if device_mask { Some(identity_for_env(&account, &env)) } else { None };
            let storage_json: Option<Value> = if fresh {
                None
            } else {
                match &storage_state {
                    Some(p) => std::fs::read_to_string(p).ok().and_then(|t| serde_json::from_str(&t).ok()),
                    None => None,
                }
            };
            let ctx = browser
                .new_context(context_options, identity, true, false, storage_json.as_ref())
                .await?;
            if device_mask {
                ctx.add_init_script(&device_script(&account, true)).await;
            }
            Ok::<Arc<CdpContext>, String>(ctx)
        }
    };

    let mut completed = false;
    let inner_result: Result<(), String> = async {
        // 1. Reprodução automática do fluxo gravado.
        if strategy.auto != Some(false) && strategy.fresh != Some(true) {
            if let Some(flow) = read_login_flow(&flow_path) {
                let context = open_context(&browser, &storage_state, false).await?;
                let auto_result: Result<(), String> = async {
                    let mut pages = context.pages();
                    let page = if pages.is_empty() { context.new_page().await? } else { pages.remove(0) };
                    let goto_url = if flow.start_url.is_empty() { start_url.clone() } else { flow.start_url.clone() };
                    page.goto(&goto_url, 30_000).await?;
                    if !confirm_session(&context, 3_000, signal).await {
                        eprintln!(
                            "Playground: reproduzindo o login gravado de {} ({} ações)...",
                            account,
                            flow.steps.len()
                        );
                        replay_login(&page, &flow).await?;
                    }
                    Ok(())
                }
                .await;
                let mut confirmed = false;
                if auto_result.is_ok() {
                    confirmed = confirm_session(&context, 90_000, signal).await;
                }
                match auto_result {
                    Ok(()) if confirmed => {
                        completed = true;
                        let _ = save_storage_state(&context, &paths.storage_state).await;
                        let identity = capture_account_identity(&state_dir, &crate::playground::account::now_iso()).ok().flatten();
                        match identity.as_ref().and_then(|i| i.email.clone()) {
                            Some(email) => eprintln!("Playground: sessão de {account} renovada automaticamente ({email})."),
                            None => eprintln!("Playground: sessão de {account} renovada automaticamente."),
                        }
                    }
                    Ok(()) => {
                        eprintln!("Playground: a reprodução automática não confirmou a sessão; abrindo o login assistido.");
                    }
                    Err(e) => {
                        if signal.map(|s| s.aborted()).unwrap_or(false) {
                            context.close().await;
                            return Err(e);
                        }
                        eprintln!("Playground: reprodução automática falhou ({}); abrindo o login assistido.", msg_of(&e));
                    }
                }
                context.close().await;
            }
        }

        // 2. Login assistido.
        if !completed {
            let context = open_context(&browser, &storage_state, strategy.fresh == Some(true)).await?;
            let assisted: Result<(), String> = async {
                let recorder = if strategy.record == Some(false) {
                    None
                } else {
                    match attach_login_recorder(&context, &flow_path).await {
                        Ok(r) => Some(r),
                        Err(e) => {
                            eprintln!("Playground: não foi possível gravar o login ({}).", msg_of(&e));
                            None
                        }
                    }
                };
                let mut pages = context.pages();
                let page = if pages.is_empty() { context.new_page().await? } else { pages.remove(0) };
                page.goto(&start_url, 30_000).await?;
                eprintln!("No Chromium, clique em Login e volte ao Playground. A janela fecha quando a sessão for reconhecida.");
                let mut confirmed: Option<usize> = None;
                let mut done = false;
                while !context.is_closed() {
                    if let Some(sig) = signal {
                        if sig.aborted() {
                            break;
                        }
                    }
                    let mut signed: Option<usize> = None;
                    for (i, candidate) in context.pages().iter().enumerate() {
                        if candidate.is_closed() {
                            continue;
                        }
                        if playground_signed_in(candidate).await.unwrap_or(false) {
                            signed = Some(i);
                            break;
                        }
                    }
                    if signed.is_some() && signed == confirmed {
                        done = true;
                        break;
                    }
                    confirmed = signed;
                    sleep_async(750).await;
                }
                if !done {
                    return Err("O Chromium foi fechado antes de o Playground confirmar o login.".to_string());
                }
                completed = true;
                let _ = save_storage_state(&context, &paths.storage_state).await;
                let identity = capture_account_identity(&state_dir, &crate::playground::account::now_iso()).ok().flatten();
                if let Some(email) = identity.as_ref().and_then(|i| i.email.clone()) {
                    eprintln!("Playground: conta identificada como {email}.");
                }
                if let Some(recorder) = &recorder {
                    if let Some(flow) = recorder.save(account, &start_url).await {
                        eprintln!("Playground: fluxo de login gravado ({} ações) para {}.", flow.steps.len(), account);
                    }
                }
                eprintln!("Sessão reconhecida. Fechando o Chromium.");
                Ok(())
            }
            .await;
            context.close().await;
            assisted?;
        }
        Ok(())
    }
    .await;
    browser.close().await;
    inner_result
}

async fn diagnose(page: &crate::playground::cdp::CdpPage, id: &str, paths: &AccountPaths) {
    let now = chrono::Utc::now().timestamp_millis();
    {
        let mut last = LAST_DIAGNOSTIC.lock().unwrap();
        if now - *last < 60_000 {
            return;
        }
        *last = now;
    }
    let dir = paths.profile.parent().map(|p| p.join("diagnostics")).unwrap_or_default();
    let _ = std::fs::create_dir_all(&dir);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700));
    }
    let stamp = chrono::Utc::now().format("%Y-%m-%dT%H-%M-%S-%3fZ").to_string().replace([':', '.'], "-");
    let base = dir.join(format!("{stamp}-{id}"));
    let url = page.url().await;
    let title = page.title().await;
    let payload = json!({"id": id, "url": url, "title": title});
    let _ = std::fs::write(format!("{}.json", base.display()), serde_json::to_string_pretty(&payload).unwrap_or_default());
    if let Ok(png) = page.screenshot_png().await {
        let _ = std::fs::write(format!("{}.png", base.display()), png);
    }
    eprintln!("Playground {}: diagnóstico salvo em {}.png ({})", id, base.display(), url);
}

pub async fn run_worker(
    paths: &AccountPaths,
    options: &LaunchBase,
    default_worker_model: ModelId,
    account: &str,
    device_mask: Option<bool>,
) -> Result<(), String> {
    let mask = device_mask.unwrap_or_else(|| mask_enabled_env(&process_env()));
    let shared = SharedBrowser::new(options.clone(), mask);
    let context_slot: Arc<Mutex<Option<Arc<CdpContext>>>> = Arc::new(Mutex::new(None));
    let gate_notify = Arc::new(tokio::sync::Notify::new());
    let gate_open = Arc::new(Mutex::new(true));
    let reauthing = Arc::new(Mutex::new(false));
    let launching = Arc::new(Mutex::new(false));

    let launch = {
        let shared = shared.clone();
        let context_slot = context_slot.clone();
        let paths = paths.clone();
        let account = account.to_string();
        move || {
            let shared = shared.clone();
            let context_slot = context_slot.clone();
            let paths = paths.clone();
            let account = account.clone();
            async move {
                let ctx = shared.open_context(&account, &paths, None).await?;
                *context_slot.lock().unwrap() = Some(ctx.clone());
                let payload = json!({"pid": std::process::id(), "startedAt": chrono::Utc::now().format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string()});
                std::fs::write(&paths.worker, serde_json::to_string(&payload).unwrap_or_default())
                    .map_err(|e| e.to_string())?;
                Ok::<(), String>(())
            }
        }
    };
    let launch_with_retry = {
        let launch = launch.clone();
        move || {
            let launch = launch.clone();
            async move {
                let mut last_error = String::new();
                for attempt in 1..=10 {
                    match launch().await {
                        Ok(()) => return Ok(()),
                        Err(e) => {
                            last_error = e;
                            eprintln!("Playground: falha ao abrir o navegador ({attempt}/10): {}", msg_of(&last_error));
                            sleep_async(2_000).await;
                        }
                    }
                }
                Err(last_error)
            }
        }
    };

    let _ = std::fs::remove_file(&paths.done);
    let _ = std::fs::remove_file(&paths.ready);
    launch_with_retry().await?;

    // watcher de reautenticação/reabertura
    let shared2 = shared.clone();
    let context_slot2 = context_slot.clone();
    let gate_open2 = gate_open.clone();
    let gate_notify2 = gate_notify.clone();
    let reauthing2 = reauthing.clone();
    let launching2 = launching.clone();
    let launch_with_retry2 = launch_with_retry.clone();
    let paths2 = paths.clone();
    let watcher = tokio::spawn(async move {
        loop {
            tokio::time::sleep(std::time::Duration::from_millis(1_000)).await;
            if *reauthing2.lock().unwrap() {
                continue;
            }
            if exists(&paths2.request) {
                let shared = shared2.clone();
                let context_slot = context_slot2.clone();
                let gate_open = gate_open2.clone();
                let gate_notify = gate_notify2.clone();
                let reauthing = reauthing2.clone();
                let launching = launching2.clone();
                let launch_with_retry = launch_with_retry2.clone();
                let paths = paths2.clone();
                tokio::spawn(async move {
                    // drena e libera o perfil
                    while *launching.lock().unwrap() {
                        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
                    }
                    if *reauthing.lock().unwrap() {
                        return;
                    }
                    *reauthing.lock().unwrap() = true;
                    *gate_open.lock().unwrap() = false;
                    eprintln!("Playground: reautenticação solicitada — drenando requisições em voo...");
                    let _ = std::fs::remove_file(&paths.request);
                    std::fs::write(&paths.ready, std::process::id().to_string()).ok();
                    eprintln!("Playground: perfil liberado. Conclua o login no Chromium.");
                    let result: Result<(), String> = async {
                        wait_for_file(&paths.done, 30 * 60_000).await?;
                        let _ = std::fs::remove_file(&paths.done);
                        eprintln!("Playground: login concluído — recarregando a sessão com os dados novos...");
                        launch_with_retry().await?;
                        Ok(())
                    }
                    .await;
                    let _ = std::fs::remove_file(&paths.ready);
                    *gate_open.lock().unwrap() = true;
                    gate_notify.notify_waiters();
                    *reauthing.lock().unwrap() = false;
                    match result {
                        Ok(()) => eprintln!("Playground: sessão recarregada; retomando a destilação."),
                        Err(e) => eprintln!("Playground: reautenticação falhou: {}", msg_of(&e)),
                    }
                    let _ = (shared, context_slot);
                });
                continue;
            }
            // ensureBrowser
            if context_slot2.lock().unwrap().is_none()
                && !*launching2.lock().unwrap()
                && !*reauthing2.lock().unwrap()
            {
                *launching2.lock().unwrap() = true;
                let launch_with_retry = launch_with_retry2.clone();
                match launch_with_retry().await {
                    Ok(()) => eprintln!("Playground: navegador reaberto automaticamente."),
                    Err(e) => eprintln!("Playground: não foi possível reabrir o navegador: {}", msg_of(&e)),
                }
                *launching2.lock().unwrap() = false;
            }
        }
    });

    let stdin = tokio::io::stdin();
    let mut lines = BufReader::new(stdin).lines();
    let mut jobs: Vec<tokio::task::JoinHandle<()>> = Vec::new();
    let mut fatal: Option<String> = None;

    while let Ok(Some(line)) = lines.next_line().await {
        if line.trim().is_empty() {
            continue;
        }
        // mantém no máximo 2 jobs (Promise.race do TS)
        if jobs.len() >= 2 {
            // aguarda qualquer job terminar
            let mut done_idx = None;
            loop {
                for (i, h) in jobs.iter().enumerate() {
                    if h.is_finished() {
                        done_idx = Some(i);
                        break;
                    }
                }
                if let Some(i) = done_idx {
                    let _ = jobs.remove(i).await;
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            }
        }
        let parsed: Value = match serde_json::from_str(&line) {
            Ok(v) => v,
            Err(e) => {
                fatal = Some(e.to_string());
                break;
            }
        };
        let id = parsed.get("id").and_then(|v| v.as_str()).unwrap_or("").to_string();
        let prompt = parsed.get("prompt").and_then(|v| v.as_str()).unwrap_or("").to_string();
        let tools = parsed.get("tools").and_then(|v| v.as_bool()).unwrap_or(false);
        let model_value = parsed.get("model").cloned();
        let context_slot = context_slot.clone();
        let gate_open = gate_open.clone();
        let gate_notify = gate_notify.clone();
        let shared = shared.clone();
        let account_owned = account.to_string();
        let paths_owned = paths.clone();
        let job = tokio::spawn(async move {
            // gate: espera reabrir
            loop {
                if *gate_open.lock().unwrap() {
                    break;
                }
                gate_notify.notified().await;
            }
            let run_job = async {
                let ctx = context_slot.lock().unwrap().clone();
                let Some(ctx) = ctx else {
                    return Err("Navegador indisponível durante a reautenticação.".to_string());
                };
                let page = ctx.new_page().await?;
                let job_result: Result<String, String> = async {
                    let selected = match &model_value {
                        Some(v) => match v.as_str() {
                            Some(s) => crate::models::select_model(Some(s)).map_err(|e| e.to_string())?,
                            None => crate::models::select_model(Some("\u{0}")).map_err(|e| e.to_string())?,
                        },
                        None => crate::models::DEFAULT_MODEL.as_str(),
                    };
                    let selected_id = ModelId::from_id(selected).unwrap_or(ModelId::Kimi);
                    let timeout = if selected_id == ModelId::Minimax { Some(180_000) } else { None };
                    let _ = &account_owned;
                    let _ = &shared;
                    ask(&page, &prompt, false, tools, true, selected_id, timeout)
                        .await
                        .map_err(|e| e.to_string())
                }
                .await;
                let result = match job_result {
                    Ok(answer) => {
                        println!("{}", json!({"id": id, "answer": answer}));
                        Ok(())
                    }
                    Err(e) => {
                        diagnose(&page, &id, &paths_owned).await;
                        Err(e)
                    }
                };
                page.close().await;
                result
            };
            match run_job.await {
                Ok(()) => {}
                Err(e) => {
                    let reason = extract_error_reason(&e);
                    eprintln!(
                        "Playground {}: {}",
                        id,
                        reason.unwrap_or_else(|| "falha no navegador ou resposta incompleta".to_string())
                    );
                    println!("{}", json!({"id": id}));
                }
            }
        });
        jobs.push(job);
    }
    for job in jobs {
        let _ = job.await;
    }
    watcher.abort();
    let _ = std::fs::remove_file(&paths.worker);
    if let Some(ctx) = context_slot.lock().unwrap().take() {
        let _ = save_storage_state(&ctx, &paths.storage_state).await;
        ctx.close().await;
    }
    shared.close().await;
    match fatal {
        Some(e) => Err(e),
        None => Ok(()),
    }
}

fn extract_error_reason(message: &str) -> Option<String> {
    // /HTTP \d{3}|CAPTCHA exigido|Aviso de uso pendente|aviso de privacidade|Falha ao [^.]+|Resposta de geração incompleta/
    let first_line = message.split('\n').next().unwrap_or("");
    let mut i = 0;
    let bytes = first_line.as_bytes();
    let candidates = ["CAPTCHA exigido", "Aviso de uso pendente", "aviso de privacidade", "Resposta de geração incompleta"];
    while i < bytes.len() {
        if first_line[i..].starts_with("HTTP ") {
            let rest = &first_line[i + 5..];
            let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
            if digits.len() == 3 {
                return Some(format!("HTTP {digits}"));
            }
        }
        for c in candidates {
            if first_line[i..].starts_with(c) {
                return Some(c.to_string());
            }
        }
        if first_line[i..].starts_with("Falha ao ") {
            let rest = &first_line[i..];
            let end = rest.find('.').map(|p| i + p).unwrap_or(first_line.len());
            return Some(first_line[i..end].to_string());
        }
        i += first_line[i..].chars().next().map(|c| c.len_utf8()).unwrap_or(1);
    }
    None
}
