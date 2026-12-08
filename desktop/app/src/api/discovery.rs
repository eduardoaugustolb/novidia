use std::path::PathBuf;

use serde::Deserialize;

/// Metadados publicados pelo backend local unificado em `~/.novidia/backend.json`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct BackendInfo {
    pub url: String,
    #[serde(default)]
    pub pid: Option<u32>,
    #[serde(default)]
    pub host_url: Option<String>,
    #[serde(default)]
    pub host_connected: bool,
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub started_at: String,
}

/// Retorna a pasta base de estado do usuário (`$NOVIDIA_HOME` ou `~/.novidia`).
pub fn novidia_home_dir() -> PathBuf {
    if let Some(custom) = std::env::var_os("NOVIDIA_HOME").filter(|v| !v.is_empty()) {
        return PathBuf::from(custom);
    }
    if let Some(home) = std::env::var_os("HOME").filter(|v| !v.is_empty()) {
        return PathBuf::from(home).join(".novidia");
    }
    PathBuf::from(".novidia")
}

/// Lê `~/.novidia/backend.json` se existir, for válido e não parecer obsoleto.
pub fn discover_backend_info() -> Option<BackendInfo> {
    let path = novidia_home_dir().join("backend.json");
    let raw = std::fs::read_to_string(path).ok()?;
    let info: BackendInfo = serde_json::from_str(&raw).ok()?;
    let normalized = normalize_origin(&info.url)?;
    if !is_loopback_http_url(&normalized) {
        return None;
    }
    if let Some(pid) = info.pid
        && !is_process_alive(pid)
    {
        return None;
    }
    Some(BackendInfo {
        url: normalized,
        ..info
    })
}

/// Descobre a origem pública do backend local unificado.
///
/// Ordem de prioridade:
/// 1. `NOVIDIA_BACKEND_URL`
/// 2. `PLAYGROUND_ORIGIN`
/// 3. `~/.novidia/backend.json`
/// 4. `.playground/supervisor.json`
/// 5. `PLAYGROUND_PORT`
/// 6. Porta padrão `8788` (`http://127.0.0.1:8788`).
pub fn discover_origin() -> String {
    for var in ["NOVIDIA_BACKEND_URL", "PLAYGROUND_ORIGIN"] {
        if let Ok(origin) = std::env::var(var)
            && let Some(normalized) = normalize_origin(&origin)
        {
            return normalized;
        }
    }
    if let Some(info) = discover_backend_info() {
        return info.url;
    }
    let port = supervisor_port()
        .or_else(|| {
            std::env::var("PLAYGROUND_PORT")
                .ok()
                .and_then(|port| port.trim().parse::<u16>().ok())
        })
        .unwrap_or(8788);
    format!("http://127.0.0.1:{}", port)
}

pub fn normalize_origin(raw: &str) -> Option<String> {
    let trimmed = raw.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return None;
    }
    let normalized = trimmed.strip_suffix("/v1").unwrap_or(trimmed).trim_end_matches('/');
    if normalized.is_empty() {
        None
    } else {
        Some(normalized.to_string())
    }
}

pub fn is_loopback_http_url(raw: &str) -> bool {
    let rest = raw
        .strip_prefix("http://")
        .or_else(|| raw.strip_prefix("https://"));
    let Some(rest) = rest else {
        return false;
    };
    let authority = rest.split('/').next().unwrap_or_default();
    let host = if let Some(bracketed) = authority.strip_prefix('[') {
        bracketed.split(']').next().unwrap_or_default()
    } else {
        authority.split(':').next().unwrap_or_default()
    };
    matches!(host, "127.0.0.1" | "localhost" | "::1")
}

fn is_process_alive(pid: u32) -> bool {
    #[cfg(target_os = "linux")]
    {
        std::path::Path::new("/proc").join(pid.to_string()).exists()
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = pid;
        true
    }
}

fn supervisor_port() -> Option<u16> {
    let state_dir = state_dir();
    let raw = std::fs::read_to_string(state_dir.join("supervisor.json")).ok()?;
    let value: serde_json::Value = serde_json::from_str(&raw).ok()?;
    value.get("port")?.as_u64().map(|port| port as u16)
}

fn state_dir() -> PathBuf {
    if let Ok(dir) = std::env::var("PLAYGROUND_STATE_DIR") {
        return PathBuf::from(dir);
    }
    // O app vive em <repo>/desktop; o estado do proxy fica em <repo>/.playground.
    let repo = std::env::current_exe()
        .ok()
        .and_then(|exe| {
            exe.parent()
                .and_then(|dir| dir.parent())
                .map(|dir| dir.to_path_buf())
        })
        .filter(|dir| dir.join("package.json").exists())
        .or_else(|| {
            std::env::current_dir().ok().map(|dir| {
                if dir.join("package.json").exists() {
                    dir
                } else {
                    dir.join("..")
                }
            })
        })
        .unwrap_or_else(|| PathBuf::from("."));
    repo.join(".playground")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_and_validates_loopback_urls() {
        assert_eq!(
            normalize_origin("http://127.0.0.1:8788/v1/"),
            Some("http://127.0.0.1:8788".to_string())
        );
        assert!(is_loopback_http_url("http://127.0.0.1:8788"));
        assert!(is_loopback_http_url("http://localhost:8788"));
        assert!(is_loopback_http_url("http://[::1]:8788"));
        assert!(!is_loopback_http_url("http://example.com:8788"));
        assert!(!is_loopback_http_url("ftp://127.0.0.1:8788"));
    }
}
