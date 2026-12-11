//! Bloqueio de ruído de rede — port de `backend/playground/network.ts`.

use std::collections::HashMap;

pub const BLOCKED_NOISE_HOSTS: &[&str] = &[
    "adobedtm.com",
    "omtrdc.net",
    "demdex.net",
    "2o7.net",
    "everesttech.net",
    "amplitude.com",
    "contentsquare.net",
    "contentsquare.com",
    "hotjar.com",
    "hotjar.io",
    "datadoghq.com",
    "browser-intake-datadoghq.com",
    "segment.io",
    "segment.com",
    "googletagmanager.com",
    "google-analytics.com",
    "doubleclick.net",
    "googlesyndication.com",
    "googleadservices.com",
    "licdn.com",
    "linkedin.com",
    "facebook.net",
    "facebook.com",
    "redditstatic.com",
    "reddit.com",
    "bing.com",
    "6sc.co",
    "6sense.com",
    "cookielaw.org",
    "onetrust.com",
];

const PRESERVED_ASSET_HOSTS: &[&str] = &[
    "hcaptcha.com",
    "awswaf.com",
    "nvgs.nvidia.com",
    "buildapi.ngc.nvidia.com",
    "api.ngc.nvidia.com",
];

fn env_flag_disabled(env: &HashMap<String, String>, key: &str) -> bool {
    let value = env.get(key).map(|v| v.trim().to_lowercase()).unwrap_or_default();
    value == "off" || value == "0" || value == "false"
}

pub fn noise_blocking_enabled(env: &HashMap<String, String>) -> bool {
    !env_flag_disabled(env, "PLAYGROUND_BLOCK_NOISE")
}

pub fn slim_assets_enabled(env: &HashMap<String, String>) -> bool {
    !env_flag_disabled(env, "PLAYGROUND_SLIM_ASSETS")
}

pub fn noise_blocking_enabled_default() -> bool {
    noise_blocking_enabled(&crate::identity::process_env())
}

pub fn slim_assets_enabled_default() -> bool {
    slim_assets_enabled(&crate::identity::process_env())
}

fn parsed_http(raw_url: &str) -> Option<(String, String)> {
    // (hostname minusculo, pathname) para http/https validos.
    let url = url::Url::parse(raw_url).ok()?;
    if url.scheme() != "http" && url.scheme() != "https" {
        return None;
    }
    Some((url.host_str().unwrap_or("").to_ascii_lowercase(), url.path().to_string()))
}

fn is_local(hostname: &str) -> bool {
    hostname == "127.0.0.1" || hostname == "localhost" || hostname == "[::1]"
}

pub fn is_blocked_slim_url(raw_url: &str) -> bool {
    let Some((hostname, pathname)) = parsed_http(raw_url) else {
        return false;
    };
    if is_local(&hostname) {
        return false;
    }
    if PRESERVED_ASSET_HOSTS.iter().any(|h| hostname == *h || hostname.ends_with(&format!(".{h}"))) {
        return false;
    }
    // /\.(?:woff2?|ttf|otf|eot|mp4|webm|m4v|mov|mp3|wav|ogg|m4a|png|jpe?g|gif|webp|avif|bmp|ico)$/i
    let lower = pathname.to_ascii_lowercase();
    let Some(dot) = lower.rfind('.') else { return false };
    let ext = &lower[dot + 1..];
    matches!(
        ext,
        "woff" | "woff2" | "ttf" | "otf" | "eot" | "mp4" | "webm" | "m4v" | "mov" | "mp3" | "wav" | "ogg" | "m4a"
            | "png" | "jpg" | "jpeg" | "gif" | "webp" | "avif" | "bmp" | "ico"
    )
}

pub fn is_blocked_noise_url(raw_url: &str) -> bool {
    let Some((hostname, pathname)) = parsed_http(raw_url) else {
        return false;
    };
    if is_local(&hostname) {
        return false;
    }
    if hostname == "images.nvidia.com"
        && pathname.to_ascii_lowercase().starts_with("/aem-dam/solutions/ot-js/")
    {
        return true;
    }
    BLOCKED_NOISE_HOSTS
        .iter()
        .any(|h| hostname == *h || hostname.ends_with(&format!(".{h}")))
}
