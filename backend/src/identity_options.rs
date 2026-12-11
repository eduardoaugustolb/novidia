//! Opções de lançamento/contexto do Chromium — port das funções
//! `sharedBrowserLaunchOptions`, `deviceContextOptions`,
//! `deviceLaunchOptions` e `playwrightProxy` de `backend/identity.ts`.
//!
//! No port Rust estas estruturas são dados planos consumidos pelo adaptador
//! CDP (`playground::session`), sem tipos do Playwright.

use crate::identity::{
    accept_language, identity_for_env, identity_variant, mask_enabled_env, proxy_for_env, DeviceIdentity, Geo, Size,
};
use std::collections::HashMap;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ProxyConfig {
    pub server: String,
    pub username: Option<String>,
    pub password: Option<String>,
    pub bypass: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum IgnoreDefaultArgs {
    All(bool),
    List(Vec<String>),
}

impl Default for IgnoreDefaultArgs {
    fn default() -> Self {
        IgnoreDefaultArgs::List(Vec::new())
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct LaunchBase {
    pub headless: Option<bool>,
    pub args: Vec<String>,
    pub ignore_default_args: IgnoreDefaultArgs,
    pub executable_path: Option<String>,
    pub proxy: Option<ProxyConfig>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ContextBase {
    pub proxy: Option<ProxyConfig>,
    /// `Some(None)` = viewport nulo explícito; `None` = ausente.
    pub viewport: Option<Option<Size>>,
    pub extra_http_headers: Vec<(String, String)>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ContextConfig {
    pub shared_proxy_placeholder: bool,
    pub native_viewport: bool,
    pub device_mask: Option<bool>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ContextOptionsData {
    pub proxy: Option<ProxyConfig>,
    pub viewport: Option<Option<Size>>,
    pub screen: Option<Size>,
    pub device_scale_factor: Option<f64>,
    pub user_agent: Option<String>,
    pub locale: Option<String>,
    pub timezone_id: Option<String>,
    pub color_scheme: Option<String>,
    pub has_touch: Option<bool>,
    pub is_mobile: Option<bool>,
    pub permissions: Option<Vec<String>>,
    pub geolocation: Option<Geo>,
    pub extra_http_headers: Vec<(String, String)>,
}

impl Default for ContextOptionsData {
    fn default() -> Self {
        ContextOptionsData {
            proxy: None,
            viewport: None,
            screen: None,
            device_scale_factor: None,
            user_agent: None,
            locale: None,
            timezone_id: None,
            color_scheme: None,
            has_touch: None,
            is_mobile: None,
            permissions: None,
            geolocation: None,
            extra_http_headers: Vec::new(),
        }
    }
}

/// Opções mescladas de `deviceLaunchOptions`.
#[derive(Debug, Clone, PartialEq)]
pub struct LaunchOptionsData {
    pub headless: Option<bool>,
    pub executable_path: Option<String>,
    pub args: Vec<String>,
    pub ignore_default_args: Vec<String>,
    /// `ignoreDefaultArgs: true` do Playwright (ignora todos os padrões).
    pub ignore_all_default_args: bool,
    pub context: ContextOptionsData,
}

impl LaunchOptionsData {
    // Atalhos usados pelos testes/consumidores, espelhando o objeto plano do TS.
    pub fn proxy(&self) -> Option<&ProxyConfig> {
        self.context.proxy.as_ref()
    }
    pub fn viewport(&self) -> &Option<Option<Size>> {
        &self.context.viewport
    }
    pub fn screen(&self) -> Option<&Size> {
        self.context.screen.as_ref()
    }
    pub fn device_scale_factor(&self) -> Option<f64> {
        self.context.device_scale_factor
    }
    pub fn user_agent(&self) -> Option<&String> {
        self.context.user_agent.as_ref()
    }
    pub fn locale(&self) -> Option<&String> {
        self.context.locale.as_ref()
    }
    pub fn timezone_id(&self) -> Option<&String> {
        self.context.timezone_id.as_ref()
    }
    pub fn extra_http_headers(&self) -> &Vec<(String, String)> {
        &self.context.extra_http_headers
    }
}

const PROCESS_ARGS: &[&str] = &[
    "--disable-blink-features=AutomationControlled",
    "--force-webrtc-ip-handling-policy=disable_non_proxied_udp",
    "--webrtc-ip-handling-policy=disable_non_proxied_udp",
];

const SLIM_HEADLESS_ARGS: &[&str] = &[
    "--disable-dev-shm-usage",
    "--disable-background-networking",
    "--disable-sync",
    "--disable-default-apps",
    "--disable-extensions",
    "--metrics-recording-only",
    "--no-first-run",
    "--mute-audio",
    "--js-flags=--max-old-space-size=256",
];

const IGNORED_DEFAULT_ARGS: &[&str] = &["--enable-automation"];

fn union_dedup(groups: &[&[String]]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for g in groups {
        for item in *g {
            if !out.contains(item) {
                out.push(item.clone());
            }
        }
    }
    out
}

/// Opções de processo para o Chromium compartilhado por todas as contas.
pub fn shared_browser_launch_options(
    base: &LaunchBase,
    per_context_proxy: bool,
    is_linux: bool,
    _env: &HashMap<String, String>,
) -> LaunchOptionsData {
    let headless = base.headless;
    let is_headless = headless != Some(false);
    let empty: Vec<String> = Vec::new();
    let mut groups: Vec<&[String]> = vec![&base.args];
    let process: Vec<String> = PROCESS_ARGS.iter().map(|s| s.to_string()).collect();
    groups.push(&process);
    let slim: Vec<String> = if is_headless {
        SLIM_HEADLESS_ARGS.iter().map(|s| s.to_string()).collect()
    } else {
        Vec::new()
    };
    if is_headless {
        groups.push(&slim);
    }
    let _ = &empty;
    let args = union_dedup(&groups);
    let mut ignore_all_default_args = false;
    let ignore_default_args = match &base.ignore_default_args {
        IgnoreDefaultArgs::All(true) => {
            ignore_all_default_args = true;
            Vec::new()
        }
        IgnoreDefaultArgs::All(false) => {
            let extra: Vec<String> = IGNORED_DEFAULT_ARGS.iter().map(|s| s.to_string()).collect();
            union_dedup(&[&extra])
        }
        IgnoreDefaultArgs::List(list) => {
            let extra: Vec<String> = IGNORED_DEFAULT_ARGS.iter().map(|s| s.to_string()).collect();
            union_dedup(&[list, &extra])
        }
    };
    let proxy = if per_context_proxy && !is_linux && base.proxy.is_none() {
        Some(ProxyConfig { server: "http://per-context".to_string(), ..Default::default() })
    } else {
        base.proxy.clone()
    };
    LaunchOptionsData {
        headless,
        executable_path: base.executable_path.clone(),
        args,
        ignore_default_args,
        ignore_all_default_args,
        context: ContextOptionsData { proxy, ..Default::default() },
    }
}

pub fn playwright_proxy(value: &str) -> ProxyConfig {
    match url::Url::parse(value) {
        Ok(parsed) => {
            let protocol = if parsed.scheme() == "socks5" || parsed.scheme() == "socks4" {
                format!("{}:", parsed.scheme())
            } else {
                "http:".to_string()
            };
            let host = parsed.host_str().unwrap_or("");
            let server = match parsed.port() {
                Some(port) => format!("{protocol}//{host}:{port}"),
                None => format!("{protocol}//{host}"),
            };
            let username = parsed.username();
            ProxyConfig {
                server,
                username: if username.is_empty() {
                    None
                } else {
                    Some(decode_uri_component(username))
                },
                password: parsed.password().map(decode_uri_component),
                bypass: None,
            }
        }
        Err(_) => ProxyConfig { server: format!("http://{value}"), ..Default::default() },
    }
}

fn decode_uri_component(s: &str) -> String {
    // decodeURIComponent: %XX -> bytes UTF-8.
    let bytes = s.as_bytes();
    let mut out: Vec<u8> = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or("");
            if let Ok(v) = u8::from_str_radix(hex, 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Opções isoladas por conta para o contexto do navegador.
pub fn device_context_options_env(
    name: &str,
    base: &ContextBase,
    config: &ContextConfig,
    env: &HashMap<String, String>,
) -> ContextOptionsData {
    let identity = identity_for_env(name, env);
    let proxy = proxy_for_env(name, env, identity_variant(name), None);
    let mut options = ContextOptionsData {
        proxy: base.proxy.clone(),
        viewport: base.viewport.clone(),
        extra_http_headers: base.extra_http_headers.clone(),
        ..Default::default()
    };
    if let Some(p) = proxy {
        options.proxy = Some(playwright_proxy(&p));
    } else if config.shared_proxy_placeholder && !cfg!(target_os = "linux") && base.proxy.is_none() {
        options.proxy = Some(ProxyConfig {
            server: "http://per-context".to_string(),
            bypass: Some("*".to_string()),
            ..Default::default()
        });
    }
    if config.native_viewport {
        options.viewport = Some(None);
    }
    let masked = config.device_mask.unwrap_or_else(|| mask_enabled_env(env));
    if !masked {
        return options;
    }
    apply_identity(&mut options, &identity, config.native_viewport);
    options
}

fn apply_identity(options: &mut ContextOptionsData, identity: &DeviceIdentity, native_viewport: bool) {
    if let Some(ua) = &identity.user_agent {
        options.user_agent = Some(ua.clone());
    }
    if !native_viewport {
        options.viewport = Some(Some(identity.viewport.clone()));
        options.screen = Some(identity.screen.clone());
        options.device_scale_factor = Some(identity.device_scale_factor);
    }
    options.locale = Some(identity.locale.clone());
    options.timezone_id = Some(identity.timezone.clone());
    options.color_scheme = Some(identity.color_scheme.to_string());
    options.has_touch = Some(false);
    options.is_mobile = Some(false);
    options.permissions = Some(vec!["geolocation".to_string()]);
    options.geolocation = Some(identity.geolocation.clone());
    let accepted = accept_language(identity);
    if let Some(entry) = options.extra_http_headers.iter_mut().find(|(k, _)| k == "accept-language") {
        entry.1 = accepted;
    } else {
        options.extra_http_headers.push(("accept-language".to_string(), accepted));
    }
}

/**
 * Opções de lançamento com a máscara aplicada. `base` mantém `--headed`,
 * `executablePath` e demais escolhas da CLI.
 */
pub fn device_launch_options_env(
    name: &str,
    base: &LaunchBase,
    device_mask: Option<bool>,
    env: &HashMap<String, String>,
) -> LaunchOptionsData {
    let process_options = shared_browser_launch_options(base, false, cfg!(target_os = "linux"), env);
    let native_viewport = base.headless == Some(false);
    let context_base = ContextBase {
        proxy: base.proxy.clone(),
        viewport: None,
        extra_http_headers: Vec::new(),
    };
    let context_config = ContextConfig {
        native_viewport,
        device_mask,
        ..Default::default()
    };
    let context = device_context_options_env(name, &context_base, &context_config, env);
    LaunchOptionsData {
        headless: base.headless,
        executable_path: base.executable_path.clone(),
        args: process_options.args,
        ignore_default_args: process_options.ignore_default_args,
        ignore_all_default_args: process_options.ignore_all_default_args,
        context,
    }
}
