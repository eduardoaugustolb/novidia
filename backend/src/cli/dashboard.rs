//! DashboardPort da CLI — port do objeto `dashboard` montado em
//! `backend/cli.ts` (serve) e do `perform` de contas.

use super::paths::{account_paths, has_local_account, rename_profile, state_for};
use crate::dashboard_state::DashboardState;
use crate::http::proxy::{BrowserSettings, DashboardPort, ProxySource};
use crate::models::DEFAULT_MODEL;
use crate::playground::account::{now_iso, read_account_identity, AccountIdentity};
use crate::playground::cdp::{CdpContext, Locator};
use crate::playground::page::playground_signed_in;
use crate::identity::LaunchBase as SessionLaunchBase;
use crate::playground::session::{profile_owner, running_worker_pid, run_login, save_storage_state, SharedBrowser, SharedBrowserSource};
use crate::proxy::transports::playground::BrowserSourcePort;
use crate::proxy::signal::AbortSignal;
use crate::proxy::transports::playground::{create_browser, default_settings, BrowserHandle};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::Arc;

pub struct CliDashboard {
    pub root: PathBuf,
    pub repo_root: PathBuf,
    pub state: Arc<DashboardState>,
    pub shared: Arc<SharedBrowser>,
    pub device_mask: bool,
    pub configuration_rows: Vec<(String, String)>,
    pub launch_options: SessionLaunchBase,
}

#[async_trait::async_trait]
impl DashboardPort for CliDashboard {
    fn directory(&self) -> PathBuf {
        self.repo_root.join("dashboard").join("dist")
    }
    fn configuration(&self) -> Vec<(String, String)> {
        self.configuration_rows.clone()
    }
    fn browser_settings(&self) -> Option<BrowserSettings> {
        Some(BrowserSettings { device_mask: self.device_mask })
    }
    fn state(&self) -> Arc<DashboardState> {
        self.state.clone()
    }
    fn list_accounts(&self) -> Vec<String> {
        super::paths::local_accounts(&self.root).unwrap_or_default()
    }
    fn identity(&self, id: &str) -> Option<AccountIdentity> {
        let state_dir = state_for(&self.root, id).ok()?;
        read_account_identity(&state_dir, &now_iso()).ok().flatten()
    }
    fn source(&self, id: &str) -> ProxySource {
        let paths = account_paths(&self.root, id).expect("conta válida");
        let source = Arc::new(SharedBrowserSource {
            shared: self.shared.clone(),
            account: id.to_string(),
            paths,
        });
        ProxySource::Browser {
            lifecycle: create_browser(BrowserHandle::Source(source), default_settings()),
            account: Some(id.to_string()),
        }
    }
    async fn perform(
        &self,
        action: &str,
        id: &str,
        name: Option<&str>,
        signal: &AbortSignal,
        context: Option<Arc<CdpContext>>,
    ) -> Result<Value, String> {
        let paths = account_paths(&self.root, id)?;
        if action == "rename" {
            let to = name.unwrap_or("");
            rename_profile(&self.root, id, to).await?;
            return Ok(json!({}));
        }
        if action == "remove" {
            if profile_owner(&paths.profile).await.is_some() || running_worker_pid(&paths.worker).await.is_some() {
                return Err("Feche o Chromium ou pare o worker antes de remover este perfil.".to_string());
            }
            let _ = std::fs::remove_file(&paths.storage_state);
            let _ = std::fs::remove_dir_all(&paths.profile);
            return Ok(json!({}));
        }
        if action == "add" {
            let existing = has_local_account(&self.root, id)?;
            let state_dir = state_for(&self.root, id)?;
            std::fs::create_dir_all(&state_dir).map_err(|e| e.to_string())?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = std::fs::set_permissions(&state_dir, std::fs::Permissions::from_mode(0o700));
            }
            let mut headed = self.launch_options.clone();
            headed.headless = Some(false);
            let login_result = run_login(
                &paths,
                &headed,
                DEFAULT_MODEL,
                Some(signal),
                id,
                self.device_mask,
                &crate::playground::session::LoginStrategy::default(),
            )
            .await;
            if let Err(e) = login_result {
                if !existing && profile_owner(&paths.profile).await.is_none() {
                    // limpa perfil parcial do login que falhou
                    let _ = std::fs::remove_file(&paths.storage_state);
                    let _ = std::fs::remove_dir_all(&paths.profile);
                }
                return Err(e);
            }
            return Ok(json!({}));
        }
        // validate (padrão)
        if !has_local_account(&self.root, id)? {
            return Err("Perfil não encontrado.".to_string());
        }
        let (owned_ctx, page) = match &context {
            Some(ctx) => {
                let mut pages = ctx.pages();
                let page = if pages.is_empty() {
                    ctx.new_page().await.map_err(|e| e)?
                } else {
                    pages.remove(0)
                };
                (None, page)
            }
            None => {
                let source = SharedBrowserSource {
                    shared: self.shared.clone(),
                    account: id.to_string(),
                    paths: paths.clone(),
                };
                let ctx = source.launch(signal).await?;
                let mut pages = ctx.pages();
                let page = if pages.is_empty() {
                    ctx.new_page().await.map_err(|e| e)?
                } else {
                    pages.remove(0)
                };
                (Some(ctx), page)
            }
        };
        let result = validate_with_page(&page).await;
        page.close().await;
        if let Some(ctx) = owned_ctx {
            ctx.close().await;
        }
        result
    }
}

async fn validate_with_page(page: &crate::playground::cdp::CdpPage) -> Result<Value, String> {
    let start_url = crate::models::playground_page_for_model(DEFAULT_MODEL.as_str()).unwrap_or("");
    page.goto(start_url, 30_000).await?;
    let profile = Locator::css("header button[aria-label=\"Profile\"]");
    match page.wait_for_locator(&profile, crate::playground::cdp::WaitState::Visible, 10_000).await {
        Ok(()) => {
            let authenticated = playground_signed_in(page).await.unwrap_or(false);
            Ok(json!({"authenticated": authenticated}))
        }
        Err(e) => {
            if !e.starts_with("Timeout") {
                return Err(e);
            }
            let login_button = Locator::role("button", Some("Login"), true);
            if page.locator_is_visible(&login_button).await {
                return Ok(json!({"authenticated": false}));
            }
            Err("O Playground não mostrou o estado da sessão. Tente novamente.".to_string())
        }
    }
}
