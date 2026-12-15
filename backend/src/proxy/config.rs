//! Configuração pública e consultada em tempo de execução — port de
//! `backend/proxy/config.ts`.

use std::collections::HashMap;
use std::path::PathBuf;

pub const GLM_DEFAULT_MIN_OUTPUT_TOKENS: i64 = 16_384;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransportOrder {
    Api,
    Playground,
    Balanced,
}

impl TransportOrder {
    pub fn label(&self) -> &'static str {
        match self {
            TransportOrder::Api => "API NVIDIA primeiro",
            TransportOrder::Playground => "Playground primeiro",
            TransportOrder::Balanced => "Mesma prioridade",
        }
    }
    pub fn from_id(id: &str) -> Option<TransportOrder> {
        match id {
            "api" => Some(TransportOrder::Api),
            "playground" => Some(TransportOrder::Playground),
            "balanced" => Some(TransportOrder::Balanced),
            _ => None,
        }
    }
    pub fn as_str(&self) -> &'static str {
        match self {
            TransportOrder::Api => "api",
            TransportOrder::Playground => "playground",
            TransportOrder::Balanced => "balanced",
        }
    }
}

pub fn default_transport_order() -> TransportOrder {
    TransportOrder::Playground
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransportMode {
    Both,
    Api,
    Playground,
}

impl TransportMode {
    pub fn label(&self) -> &'static str {
        match self {
            TransportMode::Both => "Chaves da API e perfis do Playground",
            TransportMode::Api => "Somente chaves da API",
            TransportMode::Playground => "Somente perfis do Playground",
        }
    }
    pub fn from_id(id: &str) -> Option<TransportMode> {
        match id {
            "both" => Some(TransportMode::Both),
            "api" => Some(TransportMode::Api),
            "playground" => Some(TransportMode::Playground),
            _ => None,
        }
    }
    pub fn as_str(&self) -> &'static str {
        match self {
            TransportMode::Both => "both",
            TransportMode::Api => "api",
            TransportMode::Playground => "playground",
        }
    }
}

/// Apenas configurações públicas e consultadas durante a execução.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LiveSetting {
    FirstByteTimeout,
    StallTimeout,
    FlightAbandon,
    FlightReuse,
    WarmPages,
    WarmPool,
    WarmTtl,
    ContextIdleTtl,
}

impl LiveSetting {
    pub fn all() -> [LiveSetting; 8] {
        [
            LiveSetting::FirstByteTimeout,
            LiveSetting::StallTimeout,
            LiveSetting::FlightAbandon,
            LiveSetting::FlightReuse,
            LiveSetting::WarmPages,
            LiveSetting::WarmPool,
            LiveSetting::WarmTtl,
            LiveSetting::ContextIdleTtl,
        ]
    }
    pub fn id(&self) -> &'static str {
        match self {
            LiveSetting::FirstByteTimeout => "PLAYGROUND_FIRST_BYTE_TIMEOUT",
            LiveSetting::StallTimeout => "PLAYGROUND_STALL_TIMEOUT",
            LiveSetting::FlightAbandon => "PLAYGROUND_FLIGHT_ABANDON",
            LiveSetting::FlightReuse => "PLAYGROUND_FLIGHT_REUSE",
            LiveSetting::WarmPages => "PLAYGROUND_WARM_PAGES",
            LiveSetting::WarmPool => "PLAYGROUND_WARM_POOL",
            LiveSetting::WarmTtl => "PLAYGROUND_WARM_TTL",
            LiveSetting::ContextIdleTtl => "PLAYGROUND_CONTEXT_IDLE_TTL",
        }
    }
    pub fn label(&self) -> &'static str {
        match self {
            LiveSetting::FirstByteTimeout => "Prazo para iniciar a resposta (ms)",
            LiveSetting::StallTimeout => "Prazo entre eventos da resposta (ms)",
            LiveSetting::FlightAbandon => "Espera após desconexão do cliente (ms)",
            LiveSetting::FlightReuse => "Reuso de respostas concluídas (ms)",
            LiveSetting::WarmPages => "Abas aquecidas por conta",
            LiveSetting::WarmPool => "Teto global de abas aquecidas",
            LiveSetting::WarmTtl => "Validade de aba aquecida (ms)",
            LiveSetting::ContextIdleTtl => "Prazo de contexto ocioso (ms)",
        }
    }
    pub fn default_value(&self) -> i64 {
        match self {
            LiveSetting::FirstByteTimeout => 300_000,
            LiveSetting::StallTimeout => 300_000,
            LiveSetting::FlightAbandon => 120_000,
            LiveSetting::FlightReuse => 30_000,
            LiveSetting::WarmPages => 1,
            LiveSetting::WarmPool => -1,
            LiveSetting::WarmTtl => 120_000,
            LiveSetting::ContextIdleTtl => 300_000,
        }
    }
    pub fn min_value(&self) -> i64 {
        match self {
            LiveSetting::FirstByteTimeout | LiveSetting::StallTimeout | LiveSetting::FlightAbandon => 1,
            LiveSetting::FlightReuse | LiveSetting::WarmTtl | LiveSetting::ContextIdleTtl => 0,
            LiveSetting::WarmPages => 0,
            LiveSetting::WarmPool => -1,
        }
    }
    pub fn max_value(&self) -> Option<i64> {
        match self {
            LiveSetting::WarmPages => Some(6),
            LiveSetting::WarmPool => Some(16),
            _ => None,
        }
    }
    pub fn from_id(id: &str) -> Option<LiveSetting> {
        LiveSetting::all().into_iter().find(|s| s.id() == id)
    }
}

/// Leitor de settings baseado em ambiente (equivalente a `readEnvironmentSetting`).
pub fn read_environment_setting(id: LiveSetting) -> Option<String> {
    std::env::var(id.id()).ok()
}

pub fn read_setting(env: &HashMap<String, String>, id: LiveSetting) -> Option<String> {
    env.get(id.id()).cloned()
}

/// Equivalente a `Number(value)`: inteiro positivo válido ou `fallback`.
pub fn integer(value: Option<&str>, fallback: i64) -> i64 {
    let Some(raw) = value else { return fallback };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return fallback; // Number("") === 0, que não é > 0
    }
    let parsed = if let Some(hex) = trimmed.strip_prefix("0x").or_else(|| trimmed.strip_prefix("0X")) {
        i64::from_str_radix(hex, 16).ok().map(|v| v as f64)
    } else {
        trimmed.parse::<f64>().ok()
    };
    match parsed {
        Some(n) if n.is_finite() && n.fract() == 0.0 && n > 0.0 && n <= i64::MAX as f64 => n as i64,
        _ => fallback,
    }
}

pub fn print_configuration(command: &str, configuration: &[(&str, String)]) {
    let mut lines = vec![format!("Configuração · {command}")];
    for (label, value) in configuration {
        lines.push(format!("  {label}: {value}"));
    }
    eprintln!("{}", lines.join("\n"));
}

pub fn playground_state_dir() -> PathBuf {
    if let Ok(v) = std::env::var("PLAYGROUND_STATE_DIR") {
        let v = v.trim();
        if !v.is_empty() {
            let p = PathBuf::from(v);
            if p.is_absolute() {
                return p;
            }
            if let Ok(cwd) = std::env::current_dir() {
                return cwd.join(p);
            }
            return p;
        }
    }
    // No repo, subimos do CWD até a raiz (marcada por backend/Cargo.toml);
    // no layout instalado, caímos no CWD — o wrapper instala com cwd na
    // pasta do backend, então `.playground` fica ao lado do binário.
    let mut dir = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    loop {
        if dir.join("backend").join("Cargo.toml").exists()
            || dir.join("bin").join("ivvo-backend").exists()
        {
            let data = std::env::var_os("XDG_DATA_HOME")
                .filter(|p| !p.is_empty())
                .map(PathBuf::from)
                .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")));
            return backend_state_dir(&dir, data.as_deref());
        }
        if !dir.pop() {
            break;
        }
    }
    std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")).join(".playground")
}

fn backend_state_dir(root: &std::path::Path, data: Option<&std::path::Path>) -> PathBuf {
    let state = root.join(".playground");
    if let Some(data) = data {
        if root == data.join("ivvo/backend") && !state.exists() {
            let legacy = data.join("novidia/backend/.playground");
            if legacy.is_dir() {
                return legacy;
            }
        }
    }
    state
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn installed_backend_reuses_legacy_accounts_only_for_default_install() -> std::io::Result<()> {
        let data = std::env::temp_dir().join(format!("ivvo-install-{}", std::process::id()));
        std::fs::create_dir(&data)?;
        let root = data.join("ivvo/backend");
        let old = data.join("novidia/backend/.playground");
        std::fs::create_dir_all(&old)?;
        std::fs::write(old.join("storage-state.json"), b"{}")?;
        assert_eq!(backend_state_dir(&root, Some(&data)), old);
        assert_eq!(backend_state_dir(&data, Some(&data)), data.join(".playground"));
        std::fs::create_dir_all(root.join(".playground"))?;
        assert_eq!(backend_state_dir(&root, Some(&data)), root.join(".playground"));
        std::fs::remove_dir_all(data)
    }
}
