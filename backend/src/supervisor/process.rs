//! Processos do core e utilidades de processo — port das partes de
//! `backend/supervisor.ts` relativas a spawn/validação/build.

use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::{Child, Command};

pub struct CoreProcess {
    pub url: String,
    pub pid: Option<i64>,
    child: Arc<Mutex<Option<Child>>>,
    exit_code: Arc<Mutex<Option<Option<i64>>>>,
    exit_notify: Arc<tokio::sync::Notify>,
    stop_task: Mutex<Option<tokio::task::JoinHandle<()>>>,
}

impl CoreProcess {
    pub fn new(url: String, pid: Option<i64>, mut child: Child) -> Arc<Self> {
        let core = Arc::new(CoreProcess {
            url,
            pid,
            child: Arc::new(Mutex::new(Some(child))),
            exit_code: Arc::new(Mutex::new(None)),
            exit_notify: Arc::new(tokio::sync::Notify::new()),
            stop_task: Mutex::new(None),
        });
        let core2 = core.clone();
        tokio::spawn(async move {
            let mut taken = core2.child.lock().unwrap().take();
            let code = match taken.as_mut() {
                Some(child) => child.wait().await.ok().and_then(|s| s.code()).map(|c| c as i64),
                None => None,
            };
            if let Some(child) = taken.take() {
                *core2.child.lock().unwrap() = Some(child);
            }
            match code {
                Some(c) => *core2.exit_code.lock().unwrap() = Some(Some(c)),
                None => *core2.exit_code.lock().unwrap() = Some(None),
            }
            core2.exit_notify.notify_waiters();
        });
        core
    }

    pub async fn wait_exited(&self) -> Option<i64> {
        loop {
            if let Some(code) = *self.exit_code.lock().unwrap() {
                return code;
            }
            self.exit_notify.notified().await;
        }
    }

    pub fn exited_code_now(&self) -> Option<Option<i64>> {
        *self.exit_code.lock().unwrap()
    }

    pub async fn stop(&self) {
        {
            let mut slot = self.stop_task.lock().unwrap();
            if slot.is_some() {
                return;
            }
            let this_pid = self.pid;
            let exit_code = self.exit_code.clone();
            let exit_notify = self.exit_notify.clone();
            let child_arc = self.child.clone();
            let handle = tokio::spawn(async move {
                if let Some(pid) = this_pid {
                    kill_pid(pid, 15);
                }
                let exited = tokio::time::timeout(std::time::Duration::from_secs(15), async {
                    loop {
                        if exit_code.lock().unwrap().is_some() {
                            break;
                        }
                        exit_notify.notified().await;
                    }
                })
                .await;
                if exited.is_err() {
                    if let Some(pid) = this_pid {
                        kill_pid(pid, 9);
                    }
                    let mut taken = child_arc.lock().unwrap().take();
                    if let Some(child) = taken.as_mut() {
                        let _ = child.kill().await;
                    }
                }
            });
            *slot = Some(handle);
        }
    }
}

fn which_bun() -> Option<PathBuf> {
    if let Ok(v) = std::env::var("BUN_BIN") {
        let p = PathBuf::from(v);
        if p.is_file() {
            return Some(p);
        }
    }
    std::env::var_os("PATH").and_then(|path| {
        std::env::split_paths(&path).map(|d| d.join("bun")).find(|c| c.is_file())
    })
}

fn kill_pid(pid: i64, signal: i32) {
    #[cfg(unix)]
    unsafe {
        libc::kill(pid as libc::pid_t, signal);
    }
    #[cfg(not(unix))]
    {
        let _ = (pid, signal);
    }
}

pub async fn run_dashboard_build(cwd: &Path) -> Result<(), String> {
    // Layout instalado (binário + dist pré-compilado): sem fonte do dashboard
    // ou sem Bun, o dist existente é servido como está — nada a reconstruir.
    let dist = cwd.join("dashboard").join("dist").join("index.html");
    let has_source = cwd.join("dashboard").join("index.html").exists();
    let has_bun = which_bun().is_some();
    if !has_source || !has_bun {
        if dist.exists() {
            return Ok(());
        }
        if !has_source {
            return Err("dashboard/dist ausente e fonte do dashboard não encontrada.".to_string());
        }
        return Err("Bun não encontrado para compilar o dashboard.".to_string());
    }
    let output = Command::new("bun")
        .args(["run", "dashboard:build"])
        .current_dir(cwd)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .await
        .map_err(|e| e.to_string())?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
        let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
        let text = if !stderr.trim().is_empty() { stderr } else { stdout };
        return Err(text.trim().chars().take(400).collect());
    }
    Ok(())
}

/// Validação dos módulos do core. No TS importa os módulos via Bun; no port
/// Rust equivale a executar o binário com `--help` e exigir saída 0.
pub async fn validate_core_modules(cwd: &Path) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let output = Command::new(exe)
        .arg("--help")
        .current_dir(cwd)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .await
        .map_err(|e| e.to_string())?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
        let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
        let text = if !stderr.trim().is_empty() { stderr } else { stdout };
        return Err(text.trim().chars().take(400).collect());
    }
    Ok(())
}

pub struct SpawnCoreOptions {
    pub exe_path: Option<PathBuf>,
    pub args: Vec<String>,
    pub cwd: PathBuf,
    pub env: Vec<(String, String)>,
    pub startup_timeout_ms: i64,
}

/// Sobe o core (binário Rust `serve --core ...`) e aguarda a linha
/// `PLAYGROUND_CORE_READY:{port}` no stdout.
pub async fn spawn_core_process(options: SpawnCoreOptions) -> Result<Arc<CoreProcess>, String> {
    let exe = match &options.exe_path {
        Some(p) => p.clone(),
        None => std::env::current_exe().map_err(|e| e.to_string())?,
    };
    let mut command = Command::new(&exe);
    command
        .args(&options.args)
        .current_dir(&options.cwd)
        .envs(options.env.iter().cloned())
        .envs(crate::identity::process_env().into_iter())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .stdin(Stdio::null())
        .kill_on_drop(true);
    let mut child = command.spawn().map_err(|e| e.to_string())?;
    let pid = child.id().map(|i| i as i64);
    let stdout = child.stdout.take().expect("stdout piped");
    let timeout_ms = if options.startup_timeout_ms > 0 { options.startup_timeout_ms } else { 20_000 };
    let port_result = read_ready_port(stdout, timeout_ms).await;
    match port_result {
        Ok(port) => Ok(CoreProcess::new(format!("http://127.0.0.1:{port}"), pid, child)),
        Err(e) => {
            let _ = child.kill().await;
            Err(e)
        }
    }
}

async fn read_ready_port(stdout: tokio::process::ChildStdout, timeout_ms: i64) -> Result<i64, String> {
    let mut lines = BufReader::new(stdout).lines();
    let read_loop = async {
        while let Ok(Some(line)) = lines.next_line().await {
            let line = line.trim().to_string();
            if let Some(rest) = line.strip_prefix("PLAYGROUND_CORE_READY:") {
                if let Ok(payload) = serde_json::from_str::<Value>(rest) {
                    if let Some(port) = payload.get("port").and_then(|p| p.as_i64()) {
                        if port > 0 {
                            return Ok::<i64, String>(port);
                        }
                    }
                }
            }
        }
        Err("Core encerrou antes de ficar pronto (código desconhecido).".to_string())
    };
    match tokio::time::timeout(std::time::Duration::from_millis(timeout_ms.max(1) as u64), read_loop).await {
        Ok(Ok(port)) => Ok(port),
        Ok(Err(e)) => Err(e),
        Err(_) => Err("Tempo esgotado aguardando a inicialização do core.".to_string()),
    }
}
