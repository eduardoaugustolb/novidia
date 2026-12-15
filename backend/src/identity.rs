//! Identidade de dispositivo por sessão — port de `backend/identity.ts`.
//!
//! Cada conta (contexto do Chromium) e cada chave da API recebe uma
//! identidade estável derivada do próprio nome: reiniciar o proxy não muda a
//! impressão digital, mas contas diferentes parecem máquinas diferentes.

use serde::Serialize;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostOs {
    Windows,
    Macos,
    Linux,
}

impl HostOs {
    pub fn as_str(&self) -> &'static str {
        match self {
            HostOs::Windows => "windows",
            HostOs::Macos => "macos",
            HostOs::Linux => "linux",
        }
    }
}

impl Serialize for HostOs {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(self.as_str())
    }
}

pub fn host_os() -> HostOs {
    if cfg!(target_os = "macos") {
        HostOs::Macos
    } else if cfg!(target_os = "windows") {
        HostOs::Windows
    } else {
        HostOs::Linux
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Preset {
    pub name: &'static str,
    pub os: HostOs,
    pub width: i64,
    pub height: i64,
    pub device_scale_factor: f64,
    pub locale: &'static str,
    pub languages: &'static [&'static str],
    pub timezone: &'static str,
    pub latitude: f64,
    pub longitude: f64,
    pub cores: i64,
    pub memory: i64,
    pub platform_version: &'static str,
    pub webgl_vendor: &'static str,
    pub webgl_renderer: &'static str,
}

pub const PRESETS: &[Preset] = &[
    Preset { name: "windows-1920", os: HostOs::Windows, width: 1920, height: 1080, device_scale_factor: 1.0, locale: "en-US", languages: &["en-US", "en"], timezone: "America/New_York", latitude: 40.7128, longitude: -74.006, cores: 8, memory: 8, platform_version: "15.0.0", webgl_vendor: "Google Inc. (Intel)", webgl_renderer: "ANGLE (Intel, Intel(R) UHD Graphics 630 Direct3D11 vs_5_0 ps_5_0, D3D11)" },
    Preset { name: "windows-2560", os: HostOs::Windows, width: 2560, height: 1440, device_scale_factor: 1.0, locale: "pt-BR", languages: &["pt-BR", "pt", "en"], timezone: "America/Sao_Paulo", latitude: -23.5505, longitude: -46.6333, cores: 12, memory: 8, platform_version: "15.0.0", webgl_vendor: "Google Inc. (NVIDIA)", webgl_renderer: "ANGLE (NVIDIA, NVIDIA GeForce RTX 3060 Direct3D11 vs_5_0 ps_5_0, D3D11)" },
    Preset { name: "macbook-14", os: HostOs::Macos, width: 1512, height: 982, device_scale_factor: 2.0, locale: "en-US", languages: &["en-US", "en"], timezone: "America/Los_Angeles", latitude: 37.7749, longitude: -122.4194, cores: 8, memory: 8, platform_version: "14.5.0", webgl_vendor: "Google Inc. (Apple)", webgl_renderer: "ANGLE (Apple, ANGLE Metal Renderer: Apple M2, Unspecified Version)" },
    Preset { name: "macbook-16", os: HostOs::Macos, width: 1728, height: 1117, device_scale_factor: 2.0, locale: "pt-BR", languages: &["pt-BR", "pt", "en"], timezone: "America/Sao_Paulo", latitude: -23.5505, longitude: -46.6333, cores: 10, memory: 8, platform_version: "14.5.0", webgl_vendor: "Google Inc. (Apple)", webgl_renderer: "ANGLE (Apple, ANGLE Metal Renderer: Apple M1 Pro, Unspecified Version)" },
    Preset { name: "windows-1440", os: HostOs::Windows, width: 1440, height: 900, device_scale_factor: 1.0, locale: "en-GB", languages: &["en-GB", "en"], timezone: "Europe/London", latitude: 51.5074, longitude: -0.1278, cores: 8, memory: 8, platform_version: "15.0.0", webgl_vendor: "Google Inc. (AMD)", webgl_renderer: "ANGLE (AMD, AMD Radeon RX 6600 Direct3D11 vs_5_0 ps_5_0, D3D11)" },
    Preset { name: "macbook-13", os: HostOs::Macos, width: 1280, height: 800, device_scale_factor: 2.0, locale: "en-CA", languages: &["en-CA", "en"], timezone: "America/Toronto", latitude: 43.6532, longitude: -79.3832, cores: 8, memory: 8, platform_version: "14.5.0", webgl_vendor: "Google Inc. (Apple)", webgl_renderer: "ANGLE (Apple, ANGLE Metal Renderer: Apple M3, Unspecified Version)" },
    Preset { name: "linux-1920", os: HostOs::Linux, width: 1920, height: 1080, device_scale_factor: 1.0, locale: "en-GB", languages: &["en-GB", "en"], timezone: "Europe/London", latitude: 51.5074, longitude: -0.1278, cores: 16, memory: 8, platform_version: "6.5.0", webgl_vendor: "Google Inc. (Intel)", webgl_renderer: "ANGLE (Intel, Mesa Intel(R) UHD Graphics 620 (KBL GT2), OpenGL 4.6 (Core Profile) Mesa 23.2.1)" },
    Preset { name: "windows-1366", os: HostOs::Windows, width: 1366, height: 768, device_scale_factor: 1.0, locale: "es-ES", languages: &["es-ES", "es", "en"], timezone: "Europe/Madrid", latitude: 40.4168, longitude: -3.7038, cores: 4, memory: 4, platform_version: "10.0.0", webgl_vendor: "Google Inc. (Intel)", webgl_renderer: "ANGLE (Intel, Intel(R) HD Graphics 620 Direct3D11 vs_5_0 ps_5_0, D3D11)" },
    Preset { name: "mac-1440", os: HostOs::Macos, width: 1440, height: 900, device_scale_factor: 2.0, locale: "pt-PT", languages: &["pt-PT", "pt", "en"], timezone: "Europe/Lisbon", latitude: 38.7223, longitude: -9.1393, cores: 8, memory: 8, platform_version: "14.5.0", webgl_vendor: "Google Inc. (Apple)", webgl_renderer: "ANGLE (Apple, ANGLE Metal Renderer: Apple M1, Unspecified Version)" },
    Preset { name: "linux-2560", os: HostOs::Linux, width: 2560, height: 1440, device_scale_factor: 1.0, locale: "de-DE", languages: &["de-DE", "de", "en"], timezone: "Europe/Berlin", latitude: 52.52, longitude: 13.405, cores: 12, memory: 8, platform_version: "6.5.0", webgl_vendor: "Google Inc. (AMD)", webgl_renderer: "ANGLE (AMD, AMD Radeon RX 6700 XT (RADV NAVI22), OpenGL 4.6 (Core Profile) Mesa 23.2.1)" },
    Preset { name: "linux-1920-nv", os: HostOs::Linux, width: 1920, height: 1080, device_scale_factor: 1.0, locale: "pt-BR", languages: &["pt-BR", "pt", "en"], timezone: "America/Sao_Paulo", latitude: -23.5505, longitude: -46.6333, cores: 12, memory: 8, platform_version: "6.5.0", webgl_vendor: "Google Inc. (NVIDIA)", webgl_renderer: "ANGLE (NVIDIA, NVIDIA GeForce RTX 3060/PCIe/SSE2, OpenGL 4.6.0 NVIDIA 550.54.14)" },
    Preset { name: "linux-1366", os: HostOs::Linux, width: 1366, height: 768, device_scale_factor: 1.0, locale: "en-US", languages: &["en-US", "en"], timezone: "America/New_York", latitude: 40.7128, longitude: -74.006, cores: 8, memory: 8, platform_version: "6.5.0", webgl_vendor: "Google Inc. (Intel)", webgl_renderer: "ANGLE (Intel, Mesa Intel(R) Iris(R) Xe Graphics (TGL GT2), OpenGL 4.6 (Core Profile) Mesa 23.2.1)" },
];

const AGENT_PLATFORM: &[(HostOs, &str)] = &[
    (HostOs::Windows, "Windows NT 10.0; Win64; x64"),
    (HostOs::Macos, "Macintosh; Intel Mac OS X 10_15_7"),
    (HostOs::Linux, "X11; Linux x86_64"),
];

const NAVIGATOR_PLATFORM: &[(HostOs, &str)] = &[
    (HostOs::Windows, "Win32"),
    (HostOs::Macos, "MacIntel"),
    (HostOs::Linux, "Linux x86_64"),
];

const CLIENT_HINT_PLATFORM: &[(HostOs, &str)] = &[
    (HostOs::Windows, "Windows"),
    (HostOs::Macos, "macOS"),
    (HostOs::Linux, "Linux"),
];

fn platform_for(table: &'static [(HostOs, &'static str)], os: HostOs) -> &'static str {
    table.iter().find(|(o, _)| *o == os).unwrap().1
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Size {
    pub width: i64,
    pub height: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Geo {
    pub latitude: f64,
    pub longitude: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceIdentity {
    pub name: &'static str,
    pub os: HostOs,
    pub locale: String,
    pub languages: Vec<String>,
    pub timezone: String,
    pub device_scale_factor: f64,
    pub screen: Size,
    pub viewport: Size,
    pub color_scheme: &'static str,
    pub hardware_concurrency: i64,
    pub device_memory: i64,
    pub geolocation: Geo,
    pub webgl_vendor: &'static str,
    pub webgl_renderer: &'static str,
    /// `null` quando a versão do Chromium não pôde ser detectada.
    pub user_agent: Option<String>,
    pub build: Option<String>,
}

struct IdentityState {
    cache: HashMap<String, DeviceIdentity>,
    rotations: HashMap<String, i64>,
    build_computed: bool,
    build: Option<String>,
}

fn state() -> &'static Mutex<IdentityState> {
    static STATE: OnceLock<Mutex<IdentityState>> = OnceLock::new();
    STATE.get_or_init(|| {
        Mutex::new(IdentityState {
            cache: HashMap::new(),
            rotations: HashMap::new(),
            build_computed: false,
            build: None,
        })
    })
}

pub fn process_env() -> HashMap<String, String> {
    let mut env = HashMap::new();
    for (key, value) in std::env::vars_os() {
        let key = key.to_string_lossy().into_owned();
        let value = value.to_string_lossy().into_owned();
        if let Some(suffix) = key.strip_prefix("NOVIDIA_") {
            env.entry(format!("IVVO_{suffix}")).or_insert_with(|| value.clone());
        }
        env.insert(key, value);
    }
    env
}

fn env_trim(env: &HashMap<String, String>, key: &str) -> String {
    env.get(key).map(|v| v.trim().to_string()).unwrap_or_default()
}

/** Hash FNV-1a: estável entre processos, sem dependência de aleatoriedade. */
pub fn seed_for(name: &str) -> u32 {
    let mut hash: u32 = 2166136261;
    for unit in name.encode_utf16() {
        hash ^= unit as u32;
        hash = hash.wrapping_mul(16777619);
    }
    hash
}

/** Variante atual da máscara de uma conta. Começa em zero e só muda em `rotate_identity`. */
pub fn identity_variant(name: &str) -> i64 {
    state().lock().unwrap().rotations.get(name).copied().unwrap_or(0)
}

/**
 * Avança a máscara da conta para a próxima variante: outro preset de
 * dispositivo (tela, GPU, fuso, idioma) e, quando houver lista de proxies, o
 * próximo IP da lista.
 */
pub fn rotate_identity(name: &str) -> i64 {
    let mut st = state().lock().unwrap();
    let variant = st.rotations.get(name).copied().unwrap_or(0) + 1;
    st.rotations.insert(name.to_string(), variant);
    variant
}

/** Descarta as trocas acumuladas (usado em testes e ao reaproveitar um nome). */
pub fn reset_identity_variant(name: &str) {
    state().lock().unwrap().rotations.remove(name);
}

pub fn mask_enabled_env(env: &HashMap<String, String>) -> bool {
    let value = env_trim(env, "PLAYGROUND_DEVICE_MASK").to_lowercase();
    value != "off" && value != "0" && value != "false"
}

pub fn mask_enabled() -> bool {
    mask_enabled_env(&process_env())
}

/// Resolve o binário do Chromium: `CHROMIUM_PATH`, depois PATH, depois o
/// cache do Playwright (equivalente a `chromium.executablePath()`).
pub fn resolve_chromium_binary(env: &HashMap<String, String>) -> Option<PathBuf> {
    let explicit = env_trim(env, "CHROMIUM_PATH");
    if !explicit.is_empty() {
        return Some(PathBuf::from(explicit));
    }
    let path_var = env.get("PATH").cloned().unwrap_or_default();
    for candidate in ["chromium", "chromium-browser", "google-chrome", "google-chrome-stable"] {
        for dir in path_var.split(':').filter(|d| !d.is_empty()) {
            let p = PathBuf::from(dir).join(candidate);
            if p.exists() && is_executable(&p) {
                return Some(p);
            }
        }
    }
    playwright_chromium_binary(env)
}

fn is_executable(p: &std::path::Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(p).map(|m| m.permissions().mode() & 0o111 != 0).unwrap_or(false)
    }
    #[cfg(not(unix))]
    {
        let _ = p;
        true
    }
}

fn playwright_chromium_binary(env: &HashMap<String, String>) -> Option<PathBuf> {
    let base = env.get("PLAYWRIGHT_BROWSERS_PATH").filter(|v| !v.trim().is_empty()).cloned().unwrap_or_else(|| {
        let home = env.get("HOME").cloned().unwrap_or_default();
        format!("{home}/.cache/ms-playwright")
    });
    let mut candidates: Vec<(PathBuf, bool)> = Vec::new();
    if let Ok(entries) = std::fs::read_dir(&base) {
        for entry in entries.flatten() {
            for rel in ["chrome-linux/chrome", "chrome-linux64/chrome"] {
                let p = entry.path().join(rel);
                if p.exists() {
                    candidates.push((p, false));
                }
            }
            for rel in ["chrome-headless-shell-linux64/chrome-headless-shell", "chrome-linux/headless_shell"] {
                let p = entry.path().join(rel);
                if p.exists() {
                    candidates.push((p, true));
                }
            }
        }
    }
    // Como o chromium.executablePath() do Playwright: prefere o Chromium
    // completo à mesma versão do headless shell (user agent consistente).
    candidates.sort_by(|a, b| {
        version_key(&b.0)
            .cmp(&version_key(&a.0))
            .then(a.1.cmp(&b.1))
            .then(a.0.cmp(&b.0))
    });
    candidates.into_iter().next().map(|(p, _)| p)
}

fn version_key(p: &std::path::Path) -> Vec<i64> {
    let mut key = Vec::new();
    if let Some(parent) = p.parent().and_then(|x| x.parent()) {
        if let Some(name) = parent.file_name().and_then(|n| n.to_str()) {
            for part in name.split(|c: char| !c.is_ascii_digit()) {
                if let Ok(n) = part.parse::<i64>() {
                    key.push(n);
                }
            }
        }
    }
    key
}

/** Versão do Chromium instalado, usada para não contradizer o user agent. */
pub fn chromium_build_with_env(env: &HashMap<String, String>) -> Option<String> {
    {
        let st = state().lock().unwrap();
        if st.build_computed {
            return st.build.clone();
        }
    }
    // A resolução do binário é do processo (HOME/PATH reais); o env injetado
    // só sobrescreve chaves que ele realmente define. Sem isso, um env de
    // teste vazio cachearia build=None para todos.
    let mut effective = process_env();
    for (k, v) in env {
        effective.insert(k.clone(), v.clone());
    }
    let build = detect_chromium_build(&effective);
    let mut st = state().lock().unwrap();
    if st.build_computed {
        return st.build.clone();
    }
    st.build_computed = true;
    st.build = build.clone();
    build
}

pub fn chromium_build() -> Option<String> {
    chromium_build_with_env(&process_env())
}

fn detect_chromium_build(env: &HashMap<String, String>) -> Option<String> {
    let binary = resolve_chromium_binary(env)?;
    let output = std::process::Command::new(&binary).arg("--version").output().ok()?;
    let text = String::from_utf8_lossy(&output.stdout);
    extract_version(&text)
}

pub fn extract_version(text: &str) -> Option<String> {
    // /\b(\d+\.\d+\.\d+\.\d+)\b/
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i].is_ascii_digit() {
            let start = i;
            let mut parts = 0;
            let mut j = i;
            loop {
                let ds = j;
                while j < bytes.len() && bytes[j].is_ascii_digit() {
                    j += 1;
                }
                if j == ds {
                    break;
                }
                parts += 1;
                if j < bytes.len() && bytes[j] == b'.' && parts < 4 {
                    j += 1;
                    continue;
                }
                break;
            }
            if parts == 4 {
                let before_ok = start == 0 || !(bytes[start - 1].is_ascii_alphanumeric() || bytes[start - 1] == b'_');
                let after_ok = j >= bytes.len() || !(bytes[j].is_ascii_alphanumeric() || bytes[j] == b'_');
                if before_ok && after_ok {
                    return Some(text[start..j].to_string());
                }
            }
            i = j.max(start + 1);
        } else {
            i += 1;
        }
    }
    None
}

fn sanitize_key(name: &str) -> String {
    // name.toUpperCase().replace(/[^A-Z0-9]+/g, "_")
    let mut out = String::new();
    let mut in_run = false;
    for ch in name.chars() {
        let up = ch.to_uppercase().collect::<String>();
        if up.len() == 1 && up.as_bytes()[0].is_ascii_alphanumeric() {
            out.push_str(&up);
            in_run = false;
        } else if !in_run {
            out.push('_');
            in_run = true;
        }
    }
    out
}

pub fn identity_for_env(name: &str, env: &HashMap<String, String>) -> DeviceIdentity {
    let variant = identity_variant(name);
    let cache_key = format!("{name}\u{0}{variant}");
    {
        let st = state().lock().unwrap();
        if let Some(cached) = st.cache.get(&cache_key) {
            return cached.clone();
        }
    }
    let os = host_os();
    let os_presets: Vec<&Preset> = PRESETS.iter().filter(|p| p.os == os).collect();
    let preset = os_presets[((seed_for(name) as i64 + variant).rem_euclid(os_presets.len() as i64)) as usize];
    let key = sanitize_key(name);
    let locale = {
        let per = env_trim(env, &format!("PLAYGROUND_LOCALE_{key}"));
        if !per.is_empty() {
            per
        } else {
            let general = env_trim(env, "PLAYGROUND_LOCALE");
            if !general.is_empty() { general } else { preset.locale.to_string() }
        }
    };
    let timezone = {
        let per = env_trim(env, &format!("PLAYGROUND_TIMEZONE_{key}"));
        if !per.is_empty() {
            per
        } else {
            let general = env_trim(env, "PLAYGROUND_TIMEZONE");
            if !general.is_empty() { general } else { preset.timezone.to_string() }
        }
    };
    let languages: Vec<String> = if locale == preset.locale {
        preset.languages.iter().map(|s| s.to_string()).collect()
    } else {
        let mut v: Vec<String> = vec![locale.clone()];
        let prefix = locale.split('-').next().unwrap_or("").to_string();
        if !v.contains(&prefix) {
            v.push(prefix);
        }
        if !v.iter().any(|l| l == "en") {
            v.push("en".to_string());
        }
        v
    };
    let build = chromium_build_with_env(env);
    let user_agent = build.as_ref().map(|b| {
        format!(
            "Mozilla/5.0 ({}) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/{b} Safari/537.36",
            platform_for(AGENT_PLATFORM, preset.os)
        )
    });
    let identity = DeviceIdentity {
        name: preset.name,
        os: preset.os,
        locale,
        languages,
        timezone,
        device_scale_factor: preset.device_scale_factor,
        screen: Size { width: preset.width, height: preset.height },
        // A barra do navegador consome uma faixa fixa da altura útil.
        viewport: Size { width: preset.width, height: (preset.height - 120).max(600) },
        color_scheme: "light",
        hardware_concurrency: preset.cores,
        device_memory: preset.memory,
        geolocation: Geo { latitude: preset.latitude, longitude: preset.longitude },
        webgl_vendor: preset.webgl_vendor,
        webgl_renderer: preset.webgl_renderer,
        user_agent,
        build,
    };
    state().lock().unwrap().cache.insert(cache_key, identity.clone());
    identity
}

pub fn identity_for(name: &str) -> DeviceIdentity {
    identity_for_env(name, &process_env())
}

pub fn accept_language(identity: &DeviceIdentity) -> String {
    identity
        .languages
        .iter()
        .enumerate()
        .map(|(index, language)| {
            if index == 0 {
                language.clone()
            } else {
                format!("{language};q=0.{}", (9i64 - index as i64).max(5))
            }
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// Proxy estável por conta: direto, por nome ou sorteado de uma lista.
pub fn proxy_for_env(name: &str, env: &HashMap<String, String>, variant: i64, index: Option<usize>) -> Option<String> {
    let direct = env_trim(env, &format!("PLAYGROUND_PROXY_{name}"));
    if !direct.is_empty() {
        return Some(direct);
    }
    let key = sanitize_key(name);
    let named = env_trim(env, &format!("PLAYGROUND_PROXY_{key}"));
    if !named.is_empty() {
        return Some(named);
    }
    let pool: Vec<String> = env_trim(env, "PLAYGROUND_PROXIES")
        .split(',')
        .map(|e| e.trim().to_string())
        .filter(|e| !e.is_empty())
        .collect();
    if !pool.is_empty() {
        // A variante da máscara também anda pela lista, senão o IP continuaria
        // o mesmo depois de uma troca.
        let slot = match index {
            Some(i) => (i % pool.len()) as i64,
            None => (seed_for(name) as i64 + variant).rem_euclid(pool.len() as i64),
        };
        return Some(pool[slot as usize].clone());
    }
    let shared = env_trim(env, "PLAYGROUND_PROXY");
    if !shared.is_empty() {
        Some(shared)
    } else {
        None
    }
}

pub fn proxy_for(name: &str) -> Option<String> {
    proxy_for_env(name, &process_env(), identity_variant(name), None)
}

pub fn has_configured_proxy(env: &HashMap<String, String>) -> bool {
    if !env_trim(env, "PLAYGROUND_PROXY").is_empty() || !env_trim(env, "PLAYGROUND_PROXIES").is_empty() {
        return true;
    }
    env.iter().any(|(k, v)| k.starts_with("PLAYGROUND_PROXY_") && !v.trim().is_empty())
}

pub fn has_configured_proxy_default() -> bool {
    has_configured_proxy(&process_env())
}

/// Cabeçalhos que dão à chave de API o mesmo dispositivo que o perfil teria.
pub fn api_headers_env(name: &str, env: &HashMap<String, String>) -> Vec<(String, String)> {
    if !mask_enabled_env(env) {
        return Vec::new();
    }
    let identity = identity_for_env(name, env);
    let Some(ua) = &identity.user_agent else {
        return Vec::new();
    };
    vec![
        ("user-agent".to_string(), ua.clone()),
        ("accept-language".to_string(), accept_language(&identity)),
    ]
}

pub fn api_headers(name: &str) -> Vec<(String, String)> {
    api_headers_env(name, &process_env())
}

pub fn api_proxy_env(name: &str, env: &HashMap<String, String>) -> Option<String> {
    proxy_for_env(name, env, identity_variant(name), None)
}

pub fn api_proxy(name: &str) -> Option<String> {
    proxy_for(name)
}

pub fn navigator_platform(os: HostOs) -> &'static str {
    platform_for(NAVIGATOR_PLATFORM, os)
}

pub fn client_hint_platform(os: HostOs) -> &'static str {
    platform_for(CLIENT_HINT_PLATFORM, os)
}

pub fn agent_platform(os: HostOs) -> &'static str {
    platform_for(AGENT_PLATFORM, os)
}

pub fn sanitize_env_key(name: &str) -> String {
    sanitize_key(name)
}

pub use crate::identity_options::*;
pub use crate::identity_script::device_script_for;
