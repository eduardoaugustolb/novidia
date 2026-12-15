use std::collections::VecDeque;
use std::fs::OpenOptions;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use ivvo_host::{CREDENTIAL_HEADER, HOST_PROTOCOL_VERSION, HostIdentity};
use ivvo_runtime::EndpointFile;
use serde::Serialize;

use crate::api::{BackendInfo, discover_backend_info, discover_origin, is_loopback_http_url};
use crate::daemon::{INTERNAL_HOST_FLAG, READY_LINE_PREFIX, default_ivvo_home};
use crate::host::Endpoint;
use crate::projects::ProjectRegistry;

const MAX_STDERR_LINES: usize = 80;
const HEALTH_TIMEOUT: Duration = Duration::from_millis(1500);
const STARTUP_TIMEOUT: Duration = Duration::from_secs(10);
const UNIFIED_STARTUP_TIMEOUT: Duration = Duration::from_secs(6);

/// Origem da conexão com o backend local.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BackendOwnership {
    /// Conectado a um host/backend pré-existente (ex.: backend unificado `127.0.0.1:8788`, `ivvo serve` ou outra janela).
    Attached,
    /// Host iniciado e supervisionado diretamente por esta janela.
    Managed,
}

/// Estado reativo exibido na UI para o ciclo de vida do backend.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BackendState {
    Starting,
    Attaching,
    Connected {
        endpoint: Endpoint,
        ownership: BackendOwnership,
        identity: HostIdentity,
    },
    Reconnecting {
        attempt: u32,
        error: String,
    },
    Failed {
        error: String,
    },
}

impl BackendState {
    pub fn label(&self) -> String {
        match self {
            BackendState::Starting => "Iniciando host local…".to_string(),
            BackendState::Attaching => "Conectando ao host local…".to_string(),
            BackendState::Connected {
                ownership: BackendOwnership::Managed,
                ..
            } => "Host ativo (gerenciado)".to_string(),
            BackendState::Connected {
                ownership: BackendOwnership::Attached,
                ..
            } => "Host ativo (anexado)".to_string(),
            BackendState::Reconnecting { attempt, .. } => {
                format!("Reconectando host (tentativa {attempt})…")
            }
            BackendState::Failed { .. } => "Host indisponível".to_string(),
        }
    }

    pub fn is_connected(&self) -> bool {
        matches!(self, BackendState::Connected { .. })
    }
}

#[derive(Debug, Clone)]
pub struct BackendConfig {
    pub home: PathBuf,
    pub profile: String,
    pub workspace: PathBuf,
    pub proxy_base_url: String,
    pub model: Option<String>,
    pub host_bin: Option<PathBuf>,
    pub auto_start_unified: bool,
    pub attach_unified: bool,
}

impl Default for BackendConfig {
    fn default() -> Self {
        let workspace = ProjectRegistry::load_default().active_workspace();
        let home = default_ivvo_home(&workspace);
        let profile = ivvo_paths::var("IVVO_PROFILE")
            .ok()
            .filter(|v| !v.trim().is_empty())
            .unwrap_or_else(|| "default".to_string());
        let model = ivvo_paths::var("IVVO_MODEL")
            .ok()
            .filter(|v| !v.trim().is_empty());
        let host_bin = ivvo_paths::var_os("IVVO_HOST_BIN")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from);
        let auto_start_disabled = ivvo_paths::var("IVVO_AUTO_START_BACKEND")
            .ok()
            .is_some_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "0" | "false" | "off" | "no"));
        Self {
            home,
            profile,
            workspace,
            proxy_base_url: discover_origin(),
            model,
            host_bin,
            auto_start_unified: !auto_start_disabled && find_unified_backend_binary().is_some(),
            attach_unified: true,
        }
    }
}

struct ManagedChild {
    child: Child,
    /// Pipe mantido aberto até o encerramento para acionar o watchdog de EOF no filho.
    stdin: Option<ChildStdin>,
    endpoint: Endpoint,
    identity: HostIdentity,
}

/// Supervisor attach-or-spawn do backend do harness (priorizando o backend unificado `127.0.0.1:8788`).
pub struct BackendManager {
    config: BackendConfig,
    workspace: RwLock<PathBuf>,
    unified_origin: RwLock<Option<String>>,
    http: reqwest::blocking::Client,
    managed: Mutex<Option<ManagedChild>>,
    stderr_lines: Arc<Mutex<VecDeque<String>>>,
}

impl BackendManager {
    pub fn new(config: BackendConfig) -> Self {
        let http = reqwest::blocking::Client::builder()
            .connect_timeout(HEALTH_TIMEOUT)
            .timeout(HEALTH_TIMEOUT)
            .pool_max_idle_per_host(4)
            .build()
            .expect("falha ao criar cliente HTTP do supervisor");
        let workspace = RwLock::new(config.workspace.clone());
        Self {
            config,
            workspace,
            unified_origin: RwLock::new(None),
            http,
            managed: Mutex::new(None),
            stderr_lines: Arc::new(Mutex::new(VecDeque::with_capacity(MAX_STDERR_LINES))),
        }
    }

    /// Diretório de trabalho (`workdir`) atualmente configurado no backend.
    pub fn workspace(&self) -> PathBuf {
        self.workspace
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    /// Origem do backend unificado (`http://127.0.0.1:8788`), quando conectado via `/api/*`.
    pub fn unified_origin(&self) -> Option<String> {
        self.unified_origin
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    fn set_unified_origin(&self, origin: Option<String>) {
        let mut guard = self
            .unified_origin
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *guard = origin;
    }

    /// Atualiza o `workdir` do backend sem reiniciar o host.
    /// Registra o novo workspace via `POST /workspaces` no host em execução.
    pub fn switch_workspace(
        &self,
        new_workspace: PathBuf,
    ) -> Result<(Endpoint, BackendOwnership, HostIdentity), String> {
        {
            let mut guard = self
                .workspace
                .write()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            *guard = new_workspace.clone();
        }
        let connected = if self.unified_origin().is_some() {
            if let Some(unified) = self.try_attach_unified_backend() {
                unified
            } else {
                self.ensure_connected()?
            }
        } else if let Some((endpoint, identity)) = self.reuse_managed_if_alive() {
            (endpoint, BackendOwnership::Managed, identity)
        } else {
            self.ensure_connected()?
        };
        self.register_workspace_on_endpoint(&connected.0, &new_workspace)?;
        Ok(connected)
    }

    fn register_workspace_on_endpoint(
        &self,
        endpoint: &Endpoint,
        path: &Path,
    ) -> Result<(), String> {
        let url = format!("{}/workspaces", endpoint.base.trim_end_matches('/'));
        let mut req = self.http.post(&url).json(&serde_json::json!({
            "path": path.to_string_lossy(),
        }));
        if let Some(token) = endpoint.token.as_deref() {
            req = req.bearer_auth(token);
        }
        let resp = req
            .send()
            .map_err(|err| format!("falha ao registrar workspace: {err}"))?;
        if !resp.status().is_success() {
            let status = resp.status();
            let body = resp.text().unwrap_or_default();
            return Err(format!("POST /workspaces falhou ({status}): {body}"));
        }
        Ok(())
    }

    pub fn from_env() -> Self {
        Self::new(BackendConfig::default())
    }

    /// Garante que há um host saudável disponível:
    /// 1. `IVVO_HOST_URL` explícito;
    /// 2. Filho `--internal-host` já gerenciado vivo;
    /// 3. Backend unificado local (`127.0.0.1:8788` / `backend.json` / `supervisor.json`);
    /// 4. Host local em `$IVVO_HOME/host.json`;
    /// 5. Auto-start do binário do backend Rust (`ivvo-backend serve`, quando habilitado e disponível);
    /// 6. Fallback limpo para `--internal-host` gerenciado.
    pub fn ensure_connected(&self) -> Result<(Endpoint, BackendOwnership, HostIdentity), String> {
        if let Ok(url) = ivvo_paths::var("IVVO_HOST_URL")
            && !url.trim().is_empty()
        {
            self.set_unified_origin(None);
            let endpoint = Endpoint {
                base: url.trim().to_string(),
                token: ivvo_paths::var("IVVO_HOST_TOKEN").ok(),
                pid: None,
                instance_id: None,
            };
            let identity = self.probe_identity(&endpoint, None)?;
            return Ok((endpoint, BackendOwnership::Attached, identity));
        }

        // Se já gerenciamos um filho vivo e saudável, reutilizamos imediatamente.
        if let Some((endpoint, identity)) = self.reuse_managed_if_alive() {
            self.set_unified_origin(None);
            return Ok((endpoint, BackendOwnership::Managed, identity));
        }

        // Tenta conectar primeiro ao backend local unificado (`/api/*`).
        if let Some(connected) = self.try_attach_unified_backend() {
            return Ok(connected);
        }

        ensure_private_dir(&self.config.home).map_err(|e| e.to_string())?;
        let lock_file = acquire_host_lock(&self.config.home)?;

        // Re-checa após obter o lock exclusivo para evitar corrida entre duas janelas.
        if let Some(connected) = self.try_attach_unified_backend() {
            drop(lock_file);
            return Ok(connected);
        }
        if let Some((endpoint, identity)) = self.try_attach_endpoint_file() {
            self.set_unified_origin(None);
            drop(lock_file);
            return Ok((endpoint, BackendOwnership::Attached, identity));
        }

        if self.config.auto_start_unified
            && let Some(connected) = self.try_autostart_unified_backend()
        {
            drop(lock_file);
            return Ok(connected);
        }

        // Remove endpoint obsoleto antes de subir uma nova instância `--internal-host`.
        let endpoint_path = self.config.home.join("host.json");
        let _ = std::fs::remove_file(&endpoint_path);

        let result = self.spawn_managed_host();
        if result.is_ok() {
            self.set_unified_origin(None);
        }
        drop(lock_file);
        result
    }

    /// Verifica se o processo gerenciado ainda está vivo (ou retorna `true` se estiver em modo anexado).
    pub fn check_managed_alive(&self) -> bool {
        let mut guard = self
            .managed
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let Some(managed) = guard.as_mut() else {
            return true;
        };
        match managed.child.try_wait() {
            Ok(None) => true,
            Ok(Some(_)) | Err(_) => {
                *guard = None;
                false
            }
        }
    }

    /// Últimas linhas de log emitidas pelo host gerenciado em `stderr`.
    pub fn recent_logs(&self) -> Vec<String> {
        self.stderr_lines
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .iter()
            .cloned()
            .collect()
    }

    /// Encerra o host apenas se ele tiver sido iniciado por esta instância (`Managed`).
    pub fn shutdown(&self) {
        let mut guard = self
            .managed
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let Some(mut managed) = guard.take() else {
            return;
        };

        // 1. Shutdown HTTP gracioso autenticado.
        let _ = self.send_shutdown_request(&managed.endpoint);

        // 2. Fecha stdin para acionar o watchdog de EOF caso a requisição HTTP falhe.
        drop(managed.stdin.take());

        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            match managed.child.try_wait() {
                Ok(Some(_)) => break,
                Ok(None) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(25));
                }
                _ => {
                    let _ = managed.child.kill();
                    let _ = managed.child.wait();
                    break;
                }
            }
        }

        if let Some(instance_id) = managed.endpoint.instance_id.as_deref() {
            let endpoint_path = self.config.home.join("host.json");
            ivvo_runtime::Harness::remove_endpoint_if_owned(&endpoint_path, instance_id);
        }
    }

    /// Força reinício do host gerenciado (útil para botão manual de recuperação).
    pub fn restart(&self) -> Result<(Endpoint, BackendOwnership, HostIdentity), String> {
        self.shutdown();
        self.ensure_connected()
    }

    fn unified_candidates(&self) -> Vec<String> {
        let mut out = Vec::new();
        let mut push_unique = |raw: String| {
            let trimmed = raw.trim().trim_end_matches('/').to_string();
            if !trimmed.is_empty() && is_loopback_http_url(&trimmed) && !out.contains(&trimmed) {
                out.push(trimmed);
            }
        };
        if !self.config.proxy_base_url.trim().is_empty() {
            push_unique(self.config.proxy_base_url.clone());
        }
        if let Some(info) = discover_backend_info() {
            push_unique(info.url);
        }
        push_unique(discover_origin());
        push_unique("http://127.0.0.1:8788".to_string());
        out
    }

    fn try_attach_unified_backend(&self) -> Option<(Endpoint, BackendOwnership, HostIdentity)> {
        if !self.config.attach_unified {
            return None;
        }
        for origin in self.unified_candidates() {
            if let Some(connected) = self.probe_unified_origin(&origin) {
                return Some(connected);
            }
        }
        None
    }

    fn probe_unified_origin(
        &self,
        origin: &str,
    ) -> Option<(Endpoint, BackendOwnership, HostIdentity)> {
        let info_url = format!("{origin}/api/backend/info");
        let info_res = self.http.get(&info_url).send().ok()?;
        if !info_res.status().is_success() {
            return None;
        }
        let info: BackendInfo = info_res.json().ok()?;
        let endpoint = Endpoint {
            base: format!("{origin}/api"),
            token: None,
            pid: info.pid,
            instance_id: None,
        };
        let identity = self.probe_identity(&endpoint, None).ok()?;
        self.set_unified_origin(Some(origin.to_string()));
        Some((
            Endpoint {
                instance_id: Some(identity.instance_id.clone()),
                ..endpoint
            },
            BackendOwnership::Attached,
            identity,
        ))
    }

    fn try_autostart_unified_backend(&self) -> Option<(Endpoint, BackendOwnership, HostIdentity)> {
        let (backend_bin, repo_root) = find_unified_backend_binary()?;
        let log_path = self.config.home.join("unified-backend.log");
        let stdout_file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&log_path)
            .ok();
        let stderr_file = stdout_file.as_ref().and_then(|f| f.try_clone().ok());

        let mut command = Command::new(&backend_bin);
        command.arg("serve");
        // O desktop deve usar todos os perfis locais e chaves de API já
        // configurados, como no backend de desenvolvimento. Pode ser desligado
        // com IVVO_BACKEND_ALL_ACCOUNTS=0 / IVVO_BACKEND_NVIDIA_API=0.
        if env_flag("IVVO_BACKEND_ALL_ACCOUNTS", true) {
            command.arg("--all-accounts");
        }
        if env_flag("IVVO_BACKEND_NVIDIA_API", true) {
            command.arg("--nvidia-api");
        }
        command
            .current_dir(&repo_root)
            .env("IVVO_HOME", &self.config.home)
            .env("IVVO_BACKEND_DIR", &repo_root)
            .stdin(Stdio::null());
        if let Some(out) = stdout_file {
            command.stdout(Stdio::from(out));
        } else {
            command.stdout(Stdio::null());
        }
        if let Some(err) = stderr_file {
            command.stderr(Stdio::from(err));
        } else {
            command.stderr(Stdio::null());
        }

        let mut child = command.spawn().ok()?;
        let deadline = Instant::now() + UNIFIED_STARTUP_TIMEOUT;
        while Instant::now() < deadline {
            if let Some(connected) = self.try_attach_unified_backend() {
                return Some(connected);
            }
            if let Ok(Some(_)) = child.try_wait() {
                break;
            }
            std::thread::sleep(Duration::from_millis(150));
        }
        None
    }

    fn reuse_managed_if_alive(&self) -> Option<(Endpoint, HostIdentity)> {
        let (endpoint, instance_id) = {
            let mut guard = self
                .managed
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let managed = guard.as_mut()?;
            match managed.child.try_wait() {
                Ok(None) => (
                    managed.endpoint.clone(),
                    Some(managed.identity.instance_id.clone()),
                ),
                _ => {
                    *guard = None;
                    return None;
                }
            }
        };
        if let Ok(identity) = self.probe_identity(&endpoint, instance_id.as_deref()) {
            return Some((endpoint, identity));
        }
        None
    }

    fn try_attach_endpoint_file(&self) -> Option<(Endpoint, HostIdentity)> {
        let path = self.config.home.join("host.json");
        let raw = std::fs::read_to_string(&path).ok()?;
        let file = serde_json::from_str::<EndpointFile>(&raw).ok()?;
        if file.url.trim().is_empty() || file.token.trim().is_empty() {
            return None;
        }
        if file.protocol_version != HOST_PROTOCOL_VERSION {
            return None;
        }
        let endpoint = Endpoint {
            base: file.url.clone(),
            token: Some(file.token.clone()),
            pid: Some(file.pid),
            instance_id: (!file.instance_id.is_empty()).then_some(file.instance_id.clone()),
        };
        let expected_instance = (!file.instance_id.is_empty()).then_some(file.instance_id.as_str());
        let identity = self.probe_identity(&endpoint, expected_instance).ok()?;
        Some((endpoint, identity))
    }

    fn probe_identity(
        &self,
        endpoint: &Endpoint,
        expected_instance: Option<&str>,
    ) -> Result<HostIdentity, String> {
        let url = format!("{}/host/identity", endpoint.base.trim_end_matches('/'));
        let mut req = self.http.get(&url);
        if let Some(token) = endpoint.token.as_deref() {
            req = req
                .header(CREDENTIAL_HEADER, token)
                .header("authorization", format!("Bearer {token}"));
        }
        let response = req.send().map_err(|e| e.to_string())?;
        if !response.status().is_success() {
            return Err(format!("HTTP {} em /host/identity", response.status()));
        }
        let identity: HostIdentity = response.json().map_err(|e| e.to_string())?;
        if identity.protocol_version != HOST_PROTOCOL_VERSION {
            return Err(format!(
                "versão incompatível do protocolo do host: {} (esperado {})",
                identity.protocol_version, HOST_PROTOCOL_VERSION
            ));
        }
        if let Some(expected) = expected_instance
            && identity.instance_id != expected
        {
            return Err("instanceId divergente do arquivo host.json".to_string());
        }
        Ok(identity)
    }

    fn send_shutdown_request(&self, endpoint: &Endpoint) -> Result<(), String> {
        let url = format!("{}/host/shutdown", endpoint.base.trim_end_matches('/'));
        let mut req = self.http.post(&url);
        if let Some(token) = endpoint.token.as_deref() {
            req = req
                .header(CREDENTIAL_HEADER, token)
                .header("authorization", format!("Bearer {token}"));
        }
        let response = req.send().map_err(|e| e.to_string())?;
        if !response.status().is_success() {
            return Err(format!("HTTP {} em /host/shutdown", response.status()));
        }
        Ok(())
    }

    fn spawn_managed_host(&self) -> Result<(Endpoint, BackendOwnership, HostIdentity), String> {
        let exe = match &self.config.host_bin {
            Some(path) => path.clone(),
            None => std::env::current_exe()
                .map_err(|e| format!("falha ao localizar executável atual: {e}"))?,
        };

        let workspace = self.workspace();
        let mut command = Command::new(&exe);
        command
            .arg(INTERNAL_HOST_FLAG)
            .arg("--home")
            .arg(&self.config.home)
            .arg("--profile")
            .arg(&self.config.profile)
            .arg("--workspace")
            .arg(&workspace)
            .arg("--base-url")
            .arg(&self.config.proxy_base_url)
            .arg("--port")
            .arg("0")
            .arg("--publish-endpoint")
            .arg("--watch-parent-stdin")
            .arg("--read-bootstrap-stdin")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        if let Some(model) = self.config.model.as_deref() {
            command.arg("--model").arg(model);
        }

        let mut child = command
            .spawn()
            .map_err(|e| format!("falha ao iniciar processo do host ({}): {e}", exe.display()))?;

        let token = generate_token()?;
        let mut stdin = child
            .stdin
            .take()
            .ok_or_else(|| "stdin do host indisponível".to_string())?;
        #[derive(Serialize)]
        struct Bootstrap<'a> {
            token: &'a str,
        }
        let payload =
            serde_json::to_string(&Bootstrap { token: &token }).map_err(|e| e.to_string())?;
        writeln!(stdin, "{payload}").map_err(|e| format!("falha no bootstrap do host: {e}"))?;
        stdin
            .flush()
            .map_err(|e| format!("falha ao enviar bootstrap ao host: {e}"))?;

        if let Some(stderr) = child.stderr.take() {
            spawn_stderr_drain(
                stderr,
                self.config.home.join("host.log"),
                Arc::clone(&self.stderr_lines),
            );
        }

        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| "stdout do host indisponível".to_string())?;

        let ready_file = match wait_for_ready_line(stdout, &mut child) {
            Ok(file) => file,
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(error);
            }
        };

        let endpoint = Endpoint {
            base: ready_file.url.clone(),
            token: Some(ready_file.token.clone()),
            pid: Some(ready_file.pid),
            instance_id: Some(ready_file.instance_id.clone()),
        };

        let identity = match self.probe_identity(&endpoint, Some(&ready_file.instance_id)) {
            Ok(identity) => identity,
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("host iniciou mas falhou na verificação: {error}"));
            }
        };

        let mut guard = self
            .managed
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *guard = Some(ManagedChild {
            child,
            stdin: Some(stdin),
            endpoint: endpoint.clone(),
            identity: identity.clone(),
        });

        Ok((endpoint, BackendOwnership::Managed, identity))
    }
}

impl Drop for BackendManager {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// Lê um interruptor booleano do ambiente, com padrão quando ausente.
fn env_flag(name: &str, default: bool) -> bool {
    match ivvo_paths::var(name) {
        Ok(value) => !matches!(
            value.trim().to_ascii_lowercase().as_str(),
            "0" | "false" | "off" | "no" | "nao" | "não"
        ),
        Err(_) => default,
    }
}

/// Binário do backend unificado (Rust) dentro de uma raiz conhecida:
/// layout instalado (`bin/ivvo-backend`) ou build local do repo
/// (`backend/target/{debug,release}/ivvo-backend`).
fn backend_binary_in(root: &Path) -> Option<PathBuf> {
    for candidate in [
        root.join("bin").join("ivvo-backend"),
        root.join("backend")
            .join("target")
            .join("debug")
            .join("ivvo-backend"),
        root.join("backend")
            .join("target")
            .join("release")
            .join("ivvo-backend"),
    ] {
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

fn find_unified_backend_binary() -> Option<(PathBuf, PathBuf)> {
    if let Some(path) = ivvo_paths::var_os("IVVO_BACKEND_BIN").filter(|v| !v.is_empty()) {
        let candidate = PathBuf::from(path);
        if candidate.is_file() {
            let workdir = backend_workdir_for(&candidate);
            return Some((candidate, workdir));
        }
    }

    let mut roots = Vec::new();
    if let Some(dir) = ivvo_paths::var_os("IVVO_BACKEND_DIR").filter(|v| !v.is_empty()) {
        roots.push(PathBuf::from(dir));
    }
    if let Ok(cwd) = std::env::current_dir() {
        roots.push(cwd.clone());
        if let Some(parent) = cwd.parent() {
            roots.push(parent.to_path_buf());
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        let mut cursor = exe.parent();
        for _ in 0..5 {
            if let Some(dir) = cursor {
                roots.push(dir.to_path_buf());
                cursor = dir.parent();
            }
        }
    }
    if let Some(xdg_data) = std::env::var_os("XDG_DATA_HOME").filter(|v| !v.is_empty()) {
        roots.push(PathBuf::from(xdg_data).join("ivvo").join("backend"));
    } else if let Some(home) = std::env::var_os("HOME").filter(|v| !v.is_empty()) {
        roots.push(
            PathBuf::from(home)
                .join(".local")
                .join("share")
                .join("ivvo")
                .join("backend"),
        );
    }
    for root in roots {
        if let Some(binary) = backend_binary_in(&root) {
            return Some((binary, root));
        }
    }

    if let Some(path_var) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_var) {
            for name in ["ivvo-backend", "ivvo-backend"] {
                let candidate = dir.join(name);
                if candidate.is_file() {
                    let workdir = backend_workdir_for(&candidate);
                    return Some((candidate, workdir));
                }
            }
        }
    }
    None
}

/// Diretório de trabalho do backend a partir do caminho do binário:
/// `…/bin/ivvo-backend` → `…`; `…/backend/target/<perfil>/…` → raiz
/// do repo; demais casos → `IVVO_BACKEND_DIR` ou o cwd atual.
fn backend_workdir_for(binary: &Path) -> PathBuf {
    if let Some(parent) = binary.parent() {
        if let Some(grandparent) = parent.parent() {
            if parent.file_name().is_some_and(|n| n == "bin") {
                return grandparent.to_path_buf();
            }
            // target/debug|release/<bin> → backend/ → raiz do repo
            if grandparent.file_name().is_some_and(|n| n == "target") {
                if let Some(repo) = grandparent.parent().and_then(|p| p.parent()) {
                    return repo.to_path_buf();
                }
            }
        }
    }
    if let Some(dir) = ivvo_paths::var_os("IVVO_BACKEND_DIR").filter(|v| !v.is_empty()) {
        return PathBuf::from(dir);
    }
    std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
}

fn spawn_stderr_drain(
    stderr: std::process::ChildStderr,
    log_path: PathBuf,
    ring: Arc<Mutex<VecDeque<String>>>,
) {
    std::thread::spawn(move || {
        let mut log_file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&log_path)
            .ok();
        let reader = BufReader::new(stderr);
        for line in reader.lines().map_while(Result::ok) {
            if let Some(file) = log_file.as_mut() {
                let _ = writeln!(file, "{line}");
            }
            let mut buffer = ring.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
            if buffer.len() >= MAX_STDERR_LINES {
                buffer.pop_front();
            }
            buffer.push_back(line);
        }
    });
}

fn wait_for_ready_line(
    stdout: std::process::ChildStdout,
    child: &mut Child,
) -> Result<EndpointFile, String> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let reader = BufReader::new(stdout);
        for line in reader.lines().map_while(Result::ok) {
            if let Some(parsed) = parse_ready_line(&line) {
                let _ = tx.send(Ok(parsed));
                return;
            }
        }
        let _ = tx.send(Err(
            "host encerrou antes de emitir handshake de pronto".to_string()
        ));
    });

    let deadline = Instant::now() + STARTUP_TIMEOUT;
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err("timeout aguardando inicialização do host local".to_string());
        }
        match rx.recv_timeout(remaining.min(Duration::from_millis(100))) {
            Ok(result) => return result,
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                if let Ok(Some(status)) = child.try_wait() {
                    return Err(format!("host encerrou prematuramente com status {status}"));
                }
            }
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                return Err("canal de inicialização do host desconectado".to_string());
            }
        }
    }
}

pub fn parse_ready_line(line: &str) -> Option<EndpointFile> {
    let payload = line.trim().strip_prefix(READY_LINE_PREFIX)?;
    serde_json::from_str::<EndpointFile>(payload).ok()
}

fn generate_token() -> Result<String, String> {
    let mut bytes = [0_u8; 32];
    getrandom::fill(&mut bytes).map_err(|e| format!("falha ao gerar token do host: {e}"))?;
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push_str(&format!("{byte:02x}"));
    }
    Ok(out)
}

fn ensure_private_dir(dir: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
    }
    Ok(())
}

struct HostLockGuard {
    path: PathBuf,
}

impl Drop for HostLockGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

fn acquire_host_lock(home: &Path) -> Result<HostLockGuard, String> {
    let lock_path = home.join("host.lock");
    let deadline = Instant::now() + STARTUP_TIMEOUT;
    loop {
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        match options.open(&lock_path) {
            Ok(mut file) => {
                let _ = writeln!(file, "{}", std::process::id());
                return Ok(HostLockGuard { path: lock_path });
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                let stale = std::fs::metadata(&lock_path)
                    .and_then(|meta| meta.modified())
                    .ok()
                    .and_then(|modified| modified.elapsed().ok())
                    .is_some_and(|age| age > Duration::from_secs(30));
                if stale {
                    let _ = std::fs::remove_file(&lock_path);
                    continue;
                }
                if Instant::now() >= deadline {
                    return Err(format!(
                        "timeout aguardando lock do host ({})",
                        lock_path.display()
                    ));
                }
                std::thread::sleep(Duration::from_millis(25));
            }
            Err(error) => {
                return Err(format!(
                    "falha ao adquirir lock do host ({}): {error}",
                    lock_path.display()
                ));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ivvo_host::{Host, HostConfig, HostDependencies};

    #[test]
    fn descobre_binario_rust_no_layout_instalado_e_no_build_local() {
        let dir = std::env::temp_dir().join(format!("ivvo-backend-bin-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("bin")).expect("cria bin");
        std::fs::write(dir.join("bin").join("ivvo-backend"), b"fake").expect("escreve binário");
        assert_eq!(backend_binary_in(&dir), Some(dir.join("bin").join("ivvo-backend")));
        assert_eq!(backend_workdir_for(&dir.join("bin").join("ivvo-backend")), dir);

        let repo = dir.join("repo");
        let debug = repo.join("backend").join("target").join("debug");
        std::fs::create_dir_all(&debug).expect("cria target debug");
        std::fs::write(debug.join("ivvo-backend"), b"fake").expect("escreve binário");
        assert_eq!(
            backend_binary_in(&repo),
            Some(repo.join("backend").join("target").join("debug").join("ivvo-backend"))
        );
        assert_eq!(backend_workdir_for(&debug.join("ivvo-backend")), repo);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn parses_ready_line_with_full_endpoint_file() {
        let raw = r#"IVVO_HOST_READY:{"url":"http://127.0.0.1:8798","token":"abc","pid":1234,"instanceId":"inst-1","protocolVersion":1,"startedAt":"2026-12-07T00:00:00Z"}"#;
        let parsed = parse_ready_line(raw).expect("deveria parsear ready line");
        assert_eq!(parsed.url, "http://127.0.0.1:8798");
        assert_eq!(parsed.token, "abc");
        assert_eq!(parsed.pid, 1234);
        assert_eq!(parsed.instance_id, "inst-1");
        assert_eq!(parsed.protocol_version, 1);
    }

    #[test]
    fn attaches_to_live_host_from_endpoint_file_and_preserves_it_on_shutdown() {
        let rt = tokio::runtime::Runtime::new().expect("tokio runtime");
        let dir = std::env::temp_dir().join(format!("ivvo-backend-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("cria temp dir");

        let (base_url, token, instance_id, handle) = rt.block_on(async {
            let host = Host::bind(HostConfig::default(), HostDependencies::in_memory())
                .await
                .expect("bind host");
            let base_url = host.base_url();
            let token = host.credential().to_string();
            let instance_id = host.instance_id().to_string();
            let handle = host.spawn();
            (base_url, token, instance_id, handle)
        });

        let endpoint = EndpointFile {
            url: base_url.clone(),
            token: token.clone(),
            pid: std::process::id(),
            instance_id: instance_id.clone(),
            protocol_version: HOST_PROTOCOL_VERSION,
            started_at: "2026-12-07T00:00:00Z".to_string(),
        };
        let endpoint_path = dir.join("host.json");
        std::fs::write(
            &endpoint_path,
            serde_json::to_vec(&endpoint).expect("serializa endpoint"),
        )
        .expect("grava endpoint");

        let manager = BackendManager::new(BackendConfig {
            home: dir.clone(),
            profile: "default".to_string(),
            workspace: dir.clone(),
            proxy_base_url: "http://127.0.0.1:1".to_string(),
            model: None,
            host_bin: None,
            auto_start_unified: false,
            attach_unified: false,
        });

        let (connected, ownership, identity) = manager
            .ensure_connected()
            .expect("deve anexar ao host vivo");
        assert_eq!(ownership, BackendOwnership::Attached);
        assert_eq!(connected.base, base_url);
        assert_eq!(identity.instance_id, instance_id);

        // Shutdown de um cliente anexado não derruba nem apaga o host externo.
        manager.shutdown();
        assert!(endpoint_path.exists());
        let still_alive = manager
            .probe_identity(&connected, Some(&instance_id))
            .is_ok();
        assert!(still_alive);

        handle.abort();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rejects_stale_endpoint_file_cleanly() {
        let dir =
            std::env::temp_dir().join(format!("ivvo-backend-stale-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("cria temp dir");

        let stale = EndpointFile {
            url: "http://127.0.0.1:1".to_string(),
            token: "stale".to_string(),
            pid: 999_999,
            instance_id: "dead".to_string(),
            protocol_version: HOST_PROTOCOL_VERSION,
            started_at: String::new(),
        };
        std::fs::write(
            dir.join("host.json"),
            serde_json::to_vec(&stale).expect("serializa stale"),
        )
        .expect("grava stale");

        let manager = BackendManager::new(BackendConfig {
            home: dir.clone(),
            profile: "default".to_string(),
            workspace: dir.clone(),
            proxy_base_url: "http://127.0.0.1:1".to_string(),
            model: None,
            host_bin: None,
            auto_start_unified: false,
            attach_unified: false,
        });
        assert!(manager.try_attach_endpoint_file().is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
