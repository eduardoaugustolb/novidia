use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};

use novidia_runtime::{EndpointFile, Harness, HarnessBuilder};
use serde::{Deserialize, Serialize};

/// Flag passada ao próprio binário `novidia-app` para executar o host isolado.
pub const INTERNAL_HOST_FLAG: &str = "--internal-host";

/// Prefixo emitido em uma linha de stdout quando o host está pronto para conexões.
pub const READY_LINE_PREFIX: &str = "NOVIDIA_HOST_READY:";

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct BootstrapPayload {
    token: Option<String>,
}

#[derive(Debug, Clone)]
struct DaemonArgs {
    home: PathBuf,
    profile: String,
    workspace: PathBuf,
    base_url: Option<String>,
    model: Option<String>,
    port: u16,
    publish_endpoint: bool,
    watch_parent_stdin: bool,
    read_bootstrap_stdin: bool,
}

impl Default for DaemonArgs {
    fn default() -> Self {
        let workspace = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        let home = default_novidia_home(&workspace);
        Self {
            home,
            profile: "default".to_string(),
            workspace,
            base_url: None,
            model: None,
            port: 0,
            publish_endpoint: false,
            watch_parent_stdin: false,
            read_bootstrap_stdin: false,
        }
    }
}

/// Diretório de estado padrão do NOVIDIA (`$NOVIDIA_HOME`, `$XDG_STATE_HOME/novidia` ou `~/.local/state/novidia`).
pub fn default_novidia_home(workspace_fallback: &Path) -> PathBuf {
    if let Some(home) = std::env::var_os("NOVIDIA_HOME").filter(|v| !v.is_empty()) {
        return PathBuf::from(home);
    }
    if let Some(state) = std::env::var_os("XDG_STATE_HOME").filter(|v| !v.is_empty()) {
        return PathBuf::from(state).join("novidia");
    }
    if let Some(home) = std::env::var_os("HOME").filter(|v| !v.is_empty()) {
        return PathBuf::from(home).join(".local/state").join("novidia");
    }
    workspace_fallback.join(".novidia")
}

fn parse_args(args: &[String]) -> Result<DaemonArgs, String> {
    let mut parsed = DaemonArgs::default();
    let mut idx = 0;
    while idx < args.len() {
        match args[idx].as_str() {
            "--home" => {
                idx += 1;
                let value = args.get(idx).ok_or("falta valor para --home")?;
                parsed.home = PathBuf::from(value);
            }
            "--profile" => {
                idx += 1;
                let value = args.get(idx).ok_or("falta valor para --profile")?;
                parsed.profile = value.clone();
            }
            "--workspace" => {
                idx += 1;
                let value = args.get(idx).ok_or("falta valor para --workspace")?;
                parsed.workspace = PathBuf::from(value);
            }
            "--base-url" => {
                idx += 1;
                let value = args.get(idx).ok_or("falta valor para --base-url")?;
                parsed.base_url = Some(value.clone());
            }
            "--model" => {
                idx += 1;
                let value = args.get(idx).ok_or("falta valor para --model")?;
                parsed.model = Some(value.clone());
            }
            "--port" => {
                idx += 1;
                let value = args.get(idx).ok_or("falta valor para --port")?;
                parsed.port = value
                    .parse::<u16>()
                    .map_err(|e| format!("porta inválida em --port: {e}"))?;
            }
            "--publish-endpoint" => parsed.publish_endpoint = true,
            "--watch-parent-stdin" => parsed.watch_parent_stdin = true,
            "--read-bootstrap-stdin" => parsed.read_bootstrap_stdin = true,
            other => return Err(format!("flag desconhecida no modo host: {other}")),
        }
        idx += 1;
    }
    Ok(parsed)
}

/// Ponto de entrada do modo `--internal-host` dentro do binário único `novidia-app`.
pub fn run_internal_host(args: &[String]) -> i32 {
    let parsed = match parse_args(args) {
        Ok(parsed) => parsed,
        Err(error) => {
            eprintln!("novidia-app --internal-host: {error}");
            return 2;
        }
    };

    let mut stdin_handle = std::io::stdin().lock();
    let bootstrap_token = if parsed.read_bootstrap_stdin {
        let mut line = String::new();
        match stdin_handle.read_line(&mut line) {
            Ok(0) | Err(_) => None,
            Ok(_) => serde_json::from_str::<BootstrapPayload>(line.trim())
                .ok()
                .and_then(|payload| payload.token)
                .filter(|token| !token.is_empty()),
        }
    } else {
        None
    };
    drop(stdin_handle);

    let (shutdown_tx, shutdown_rx) = tokio::sync::oneshot::channel::<()>();
    let shutdown_tx = std::sync::Arc::new(std::sync::Mutex::new(Some(shutdown_tx)));

    if parsed.watch_parent_stdin {
        let tx = std::sync::Arc::clone(&shutdown_tx);
        std::thread::spawn(move || {
            let mut stdin = std::io::stdin().lock();
            let mut buf = [0_u8; 64];
            loop {
                match std::io::Read::read(&mut stdin, &mut buf) {
                    Ok(0) | Err(_) => {
                        if let Ok(mut guard) = tx.lock()
                            && let Some(sender) = guard.take()
                        {
                            let _ = sender.send(());
                        }
                        break;
                    }
                    Ok(_) => {}
                }
            }
        });
    }

    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(error) => {
            eprintln!("falha ao iniciar runtime do host: {error}");
            return 1;
        }
    };

    runtime.block_on(async move {
        let mut builder = HarnessBuilder::new()
            .home(parsed.home.clone())
            .profile(parsed.profile.clone())
            .workspace(parsed.workspace.clone())
            .port(parsed.port);
        if let Some(base_url) = parsed.base_url.as_deref() {
            builder = builder.nvidia_base(base_url);
        }
        if let Some(model) = parsed.model.as_deref() {
            builder = builder.model(model);
        }
        if let Some(token) = bootstrap_token {
            builder = builder.credential(token);
        }

        let mut harness = match builder.build().await {
            Ok(harness) => harness,
            Err(error) => {
                eprintln!("falha ao construir harness: {error}");
                return 1;
            }
        };
        if let Err(error) = harness.start().await {
            eprintln!("falha ao iniciar host local: {error}");
            return 1;
        }

        let endpoint_path = parsed.home.join("host.json");
        let endpoint = if parsed.publish_endpoint {
            match harness.write_endpoint(&endpoint_path) {
                Ok(endpoint) => endpoint,
                Err(error) => {
                    eprintln!("falha ao gravar host.json: {error}");
                    return 1;
                }
            }
        } else {
            EndpointFile {
                url: harness.base_url().unwrap_or_default().to_owned(),
                token: harness.credential().unwrap_or_default().to_owned(),
                pid: std::process::id(),
                instance_id: harness.instance_id().unwrap_or_default().to_owned(),
                protocol_version: novidia_host::HOST_PROTOCOL_VERSION,
                started_at: harness.started_at().unwrap_or_default().to_owned(),
            }
        };

        let instance_id = endpoint.instance_id.clone();
        match serde_json::to_string(&endpoint) {
            Ok(json_line) => {
                let mut stdout = std::io::stdout().lock();
                let _ = writeln!(stdout, "{READY_LINE_PREFIX}{json_line}");
                let _ = stdout.flush();
            }
            Err(error) => {
                eprintln!("falha ao serializar handshake de pronto: {error}");
                return 1;
            }
        }

        let signal_tx = std::sync::Arc::clone(&shutdown_tx);
        tokio::spawn(async move {
            wait_for_termination_signal().await;
            if let Ok(mut guard) = signal_tx.lock()
                && let Some(sender) = guard.take()
            {
                let _ = sender.send(());
            }
        });

        let result = harness
            .serve_with_shutdown(async move {
                let _ = shutdown_rx.await;
            })
            .await;

        if parsed.publish_endpoint {
            Harness::remove_endpoint_if_owned(&endpoint_path, &instance_id);
        }

        if let Err(error) = result {
            eprintln!("erro ao servir host local: {error}");
            return 1;
        }
        0
    })
}

async fn wait_for_termination_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        let mut sigterm = signal(SignalKind::terminate()).ok();
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = async {
                if let Some(ref mut stream) = sigterm {
                    let _ = stream.recv().await;
                } else {
                    std::future::pending::<()>().await;
                }
            } => {}
        }
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_internal_host_flags() {
        let args = vec![
            "--home".into(),
            "/tmp/h".into(),
            "--profile".into(),
            "work".into(),
            "--workspace".into(),
            "/tmp/ws".into(),
            "--base-url".into(),
            "http://127.0.0.1:8788".into(),
            "--model".into(),
            "moonshotai/kimi-k3.1-pro".into(),
            "--port".into(),
            "8798".into(),
            "--publish-endpoint".into(),
            "--watch-parent-stdin".into(),
            "--read-bootstrap-stdin".into(),
        ];
        let parsed = parse_args(&args).expect("parseia flags válidas");
        assert_eq!(parsed.home, PathBuf::from("/tmp/h"));
        assert_eq!(parsed.profile, "work");
        assert_eq!(parsed.workspace, PathBuf::from("/tmp/ws"));
        assert_eq!(parsed.base_url.as_deref(), Some("http://127.0.0.1:8788"));
        assert_eq!(parsed.model.as_deref(), Some("moonshotai/kimi-k3.1-pro"));
        assert_eq!(parsed.port, 8798);
        assert!(parsed.publish_endpoint);
        assert!(parsed.watch_parent_stdin);
        assert!(parsed.read_bootstrap_stdin);
    }
}
