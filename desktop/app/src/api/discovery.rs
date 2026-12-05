use std::path::PathBuf;

/// Descobre a origem pública do proxy local.
///
/// A ordem é: `supervisor.json` (porta real do processo em execução),
/// `PLAYGROUND_PORT` e, por fim, a porta padrão `8788`.
pub fn discover_origin() -> String {
    let port = supervisor_port()
        .or_else(|| {
            std::env::var("PLAYGROUND_PORT")
                .ok()
                .and_then(|port| port.trim().parse::<u16>().ok())
        })
        .unwrap_or(8788);
    format!("http://127.0.0.1:{}", port)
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
