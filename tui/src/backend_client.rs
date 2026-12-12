//! Port de `tui/src/backend-client.ts`: cliente HTTP+SSE do backend Novidia
//! (loopback), discovery/auto-spawn, parser de frames SSE e modelo de tipos.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::HashMap;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::time::Duration;

pub const DEFAULT_BACKEND_URL: &str = "http://127.0.0.1:8788";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[derive(Default)]
pub enum ApprovalMode {
    #[serde(rename = "normal")]
    #[default]
    Normal,
    #[serde(rename = "accept_edits")]
    AcceptEdits,
    #[serde(rename = "yolo")]
    Yolo,
}

impl ApprovalMode {
    pub fn as_str(&self) -> &'static str {
        match self {
            ApprovalMode::Normal => "normal",
            ApprovalMode::AcceptEdits => "accept_edits",
            ApprovalMode::Yolo => "yolo",
        }
    }
}

pub const APPROVAL_MODE_ORDER: [ApprovalMode; 3] = [
    ApprovalMode::Normal,
    ApprovalMode::AcceptEdits,
    ApprovalMode::Yolo,
];

pub fn next_approval_mode(current: ApprovalMode) -> ApprovalMode {
    match current {
        ApprovalMode::Normal => ApprovalMode::AcceptEdits,
        ApprovalMode::AcceptEdits => ApprovalMode::Yolo,
        ApprovalMode::Yolo => ApprovalMode::Normal,
    }
}

pub fn normalize_approval_mode(value: &str) -> Option<ApprovalMode> {
    let v = value.trim().to_lowercase().replace('-', "_");
    match v.as_str() {
        "normal" | "manual" => Some(ApprovalMode::Normal),
        "accept_edits" | "acceptedits" => Some(ApprovalMode::AcceptEdits),
        "yolo" | "auto" => Some(ApprovalMode::Yolo),
        _ => None,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApprovalDecision {
    Approve,
    AllowSession,
    Deny,
}

impl ApprovalDecision {
    pub fn as_str(&self) -> &'static str {
        match self {
            ApprovalDecision::Approve => "approve",
            ApprovalDecision::AllowSession => "allow_session",
            ApprovalDecision::Deny => "deny",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BackendInfo {
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub pid: i64,
    #[serde(default)]
    pub host_url: Option<String>,
    #[serde(default, alias = "host_connected")]
    pub host_connected: bool,
    #[serde(default = "default_version")]
    pub version: String,
    #[serde(default, alias = "started_at")]
    pub started_at: String,
}

fn default_version() -> String {
    "0.1.0".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProjectRecord {
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub path: String,
    #[serde(default, alias = "last_opened_at")]
    pub last_opened_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SkillCommandInfo {
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default, alias = "user_invocable")]
    pub user_invocable: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct MessageBlock {
    #[serde(rename = "type", default)]
    pub block_type: String,
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default, alias = "callId")]
    pub call_id: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub arguments: Option<Value>,
    #[serde(default)]
    pub summary: Option<Value>,
    #[serde(default)]
    pub content: Option<String>,
    #[serde(default, alias = "isError")]
    pub is_error: Option<bool>,
}

impl MessageBlock {
    pub fn is_error(&self) -> bool {
        self.is_error.unwrap_or(false)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct SessionMessage {
    #[serde(default)]
    pub id: String,
    pub role: String,
    #[serde(default)]
    pub text: String,
    #[serde(default, alias = "createdAt")]
    pub created_at: Option<String>,
    #[serde(default)]
    pub blocks: Option<Vec<MessageBlock>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct PendingApproval {
    pub id: String,
    #[serde(default)]
    pub tool: String,
    #[serde(default)]
    pub arguments: Value,
    #[serde(default, alias = "createdAt")]
    pub created_at: Option<String>,
    #[serde(default, alias = "sessionId")]
    pub session_id: Option<String>,
    #[serde(default, alias = "callId")]
    pub call_id: Option<String>,
    #[serde(default, alias = "humanTitle")]
    pub human_title: Option<String>,
    #[serde(default, alias = "humanDescription")]
    pub human_description: Option<String>,
    #[serde(default)]
    pub target: Option<String>,
    #[serde(default, alias = "riskLevel")]
    pub risk_level: Option<String>,
    #[serde(default, alias = "diffStats")]
    pub diff_stats: Option<(i64, i64)>,
}

/// O host emite `null` em campos de texto opcionais (ex.: `model` sem
/// modelo definido). `#[serde(default)]` só cobre campo ausente, não null:
/// um único item assim derrubava o parse da lista inteira de sessões.
fn de_string_or_empty<'de, D>(deserializer: D) -> Result<String, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Ok(Option::<String>::deserialize(deserializer)?.unwrap_or_default())
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct SessionSummary {
    pub id: String,
    #[serde(default, deserialize_with = "de_string_or_empty")]
    pub title: String,
    #[serde(default, deserialize_with = "de_string_or_empty")]
    pub model: String,
    #[serde(default, deserialize_with = "de_string_or_empty")]
    pub workspace: String,
    #[serde(default, deserialize_with = "de_string_or_empty")]
    pub state: String,
    #[serde(default)]
    pub pinned: Option<bool>,
    #[serde(default)]
    pub archived: Option<bool>,
    #[serde(default, alias = "createdAt")]
    pub created_at: Option<String>,
    #[serde(default, alias = "updatedAt")]
    pub updated_at: Option<String>,
    #[serde(default, alias = "messageCount")]
    pub message_count: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionDetail {
    #[serde(flatten)]
    pub summary: SessionSummary,
    #[serde(default)]
    pub messages: Vec<SessionMessage>,
    #[serde(default, alias = "pendingApproval")]
    pub pending_approval: Option<PendingApproval>,
}

impl std::ops::Deref for SessionDetail {
    type Target = SessionSummary;
    fn deref(&self) -> &Self::Target {
        &self.summary
    }
}
impl std::ops::DerefMut for SessionDetail {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.summary
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct FileDiffEntry {
    pub path: String,
    #[serde(default = "default_operation")]
    pub operation: String,
    #[serde(default)]
    pub added: f64,
    #[serde(default)]
    pub removed: f64,
    #[serde(default)]
    pub patch: String,
    #[serde(default, alias = "callId")]
    pub call_id: Option<String>,
    #[serde(default, alias = "createdAt")]
    pub created_at: Option<String>,
}

fn default_operation() -> String {
    "edit".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct SessionDiffsResponse {
    #[serde(default, alias = "sessionId")]
    pub session_id: Option<String>,
    #[serde(default)]
    pub diffs: Vec<FileDiffEntry>,
    #[serde(default, alias = "totalAdded")]
    pub total_added: Option<f64>,
    #[serde(default, alias = "totalRemoved")]
    pub total_removed: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BtwResponse {
    pub answer: String,
    #[serde(default)]
    pub model: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ApprovalOutcome {
    #[serde(default)]
    pub tool: String,
    #[serde(default, alias = "approvalId")]
    pub approval_id: Option<String>,
    #[serde(default, alias = "sessionId")]
    pub session_id: Option<String>,
    #[serde(default)]
    pub approved: bool,
    #[serde(default)]
    pub decision: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModelCatalogItem {
    pub id: String,
    pub name: String,
    pub provider: String,
    #[serde(default, alias = "defaultModel")]
    pub default_model: Option<bool>,
}

#[derive(Debug, Clone)]
pub struct RealtimeEvent {
    pub id: Option<i64>,
    pub event_type: String,
    pub session_id: Option<String>,
    pub data: Map<String, Value>,
    pub raw: String,
    pub at: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SseConnectionStatus {
    Connecting,
    Connected,
    Reconnecting,
    Disconnected,
}

pub fn default_models() -> Vec<ModelCatalogItem> {
    vec![
        ModelCatalogItem {
            id: "orchestrator".into(),
            name: "Orchestrator".into(),
            provider: "novidia".into(),
            default_model: Some(true),
        },
        ModelCatalogItem {
            id: "z-ai/glm-5.3-flash".into(),
            name: "GLM 5.3 Flash".into(),
            provider: "z-ai".into(),
            default_model: None,
        },
        ModelCatalogItem {
            id: "minimaxai/minimax-m3.1-flash".into(),
            name: "MiniMax M3.1 Flash".into(),
            provider: "minimaxai".into(),
            default_model: None,
        },
        ModelCatalogItem {
            id: "thinkingmachines/inkling-2-mini".into(),
            name: "Inkling 2 Mini".into(),
            provider: "thinkingmachines".into(),
            default_model: None,
        },
        ModelCatalogItem {
            id: "moonshotai/kimi-k3.1-pro".into(),
            name: "Kimi K3.1 Pro".into(),
            provider: "moonshotai".into(),
            default_model: None,
        },
    ]
}

pub fn resolve_model_alias(input: &str) -> String {
    let trimmed = input.trim();
    match trimmed.to_lowercase().as_str() {
        "orch" | "orchestrator" | "auto" => "orchestrator".to_string(),
        "glm" | "glm-5.3" => "z-ai/glm-5.3-flash".to_string(),
        "minimax" | "minimax-m3.1" => "minimaxai/minimax-m3.1-flash".to_string(),
        "inkling" | "inkling-2" => "thinkingmachines/inkling-2-mini".to_string(),
        "kimi" | "kimi-k3.1" => "moonshotai/kimi-k3.1-pro".to_string(),
        _ => trimmed.to_string(),
    }
}

// ---------------------------------------------------------------------------
// Resolução de home/backend file
// ---------------------------------------------------------------------------

pub fn resolve_novidia_home(override_path: Option<&str>) -> PathBuf {
    if let Some(v) = override_path.filter(|s| !s.trim().is_empty()) {
        return PathBuf::from(v.trim());
    }
    if let Ok(v) = std::env::var("NOVIDIA_HOME") {
        if !v.trim().is_empty() {
            return PathBuf::from(v.trim());
        }
    }
    home_dir().join(".novidia")
}

pub fn home_dir() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

pub fn resolve_backend_file_path(novidia_home: Option<&Path>) -> PathBuf {
    let home = novidia_home
        .map(|p| p.to_path_buf())
        .unwrap_or_else(|| resolve_novidia_home(None));
    home.join("backend.json")
}

pub fn is_loopback_http_url(raw: &str) -> bool {
    let Some(rest) = raw.split_once("://") else {
        return false;
    };
    let (scheme, after) = rest;
    if scheme != "http" && scheme != "https" {
        return false;
    }
    let hostport = after.split('/').next().unwrap_or("");
    let host = if let Some(bracketed) = hostport.strip_prefix('[') {
        bracketed
            .split(']')
            .next()
            .unwrap_or("")
            .trim_start_matches('[')
    } else {
        hostport.split(':').next().unwrap_or("")
    };
    matches!(host, "127.0.0.1" | "localhost" | "::1" | "[::1]")
}

pub fn normalize_base_url(raw: &str) -> String {
    raw.trim().trim_end_matches('/').to_string()
}

#[derive(Debug, Clone)]
pub struct BackendFile {
    pub url: String,
    pub pid: Option<i64>,
}

pub fn read_backend_file(path: &Path) -> Option<BackendFile> {
    let text = std::fs::read_to_string(path).ok()?;
    let value: Value = serde_json::from_str(&text).ok()?;
    let url = value.get("url")?.as_str()?.to_string();
    if !is_loopback_http_url(&url) {
        return None;
    }
    let pid = value.get("pid").and_then(|v| v.as_i64());
    Some(BackendFile { url, pid })
}

pub fn encode_uri_component(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        let c = b as char;
        if c.is_ascii_alphanumeric()
            || matches!(c, '-' | '_' | '.' | '!' | '~' | '*' | '\'' | '(' | ')')
        {
            out.push(c);
        } else {
            out.push_str(&format!("%{:02X}", b));
        }
    }
    out
}

pub fn resolve_path(p: &str) -> String {
    // Equivalente lexical a resolve() do Node: absolutiza sem tocar o FS.
    let path = Path::new(p);
    let abs = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("."))
            .join(path)
    };
    normalize_lexical(&abs).to_string_lossy().into_owned()
}

fn normalize_lexical(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in p.components() {
        match comp {
            std::path::Component::ParentDir => {
                out.pop();
            }
            std::path::Component::CurDir => {}
            other => out.push(other.as_os_str()),
        }
    }
    if out.as_os_str().is_empty() {
        out.push("/");
    }
    out
}

// ---------------------------------------------------------------------------
// HTTP helpers (ureq)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct BackendError {
    pub message: String,
    pub status: Option<u16>,
    pub code: Option<String>,
}

impl std::fmt::Display for BackendError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.message)
    }
}
impl std::error::Error for BackendError {}

impl BackendError {
    fn new(message: String) -> Self {
        Self {
            message,
            status: None,
            code: None,
        }
    }
}

fn make_agent(timeout: Option<Duration>) -> ureq::Agent {
    let mut builder = ureq::Agent::config_builder().http_status_as_error(false);
    if let Some(t) = timeout {
        builder = builder.timeout_global(Some(t));
    }
    ureq::Agent::new_with_config(builder.build())
}

/// Agente da assinatura SSE: timeout de leitura maior que o heartbeat do hub
/// (15s). Sem isso, um socket mudo (ex.: aceito durante o boot do backend)
/// trava o `read_line` para sempre e o loop de reconexão nunca dispara.
fn make_agent_sse() -> ureq::Agent {
    ureq::Agent::new_with_config(
        ureq::Agent::config_builder()
            .http_status_as_error(false)
            .timeout_connect(Some(Duration::from_secs(5)))
            .timeout_per_read(Some(Duration::from_secs(45)))
            .build(),
    )
}

fn error_from_response(path: &str, status: u16, text: &str) -> BackendError {
    let parsed: Option<Value> = serde_json::from_str(text).ok();
    let (message, code) = match &parsed {
        Some(v) => {
            let err_obj = v.get("error");
            let code = err_obj
                .and_then(|e| e.get("code"))
                .and_then(|c| c.as_str())
                .map(|s| s.to_string());
            let msg = err_obj
                .and_then(|e| e.get("message"))
                .and_then(|m| m.as_str())
                .or_else(|| v.get("message").and_then(|m| m.as_str()))
                .map(|s| s.to_string());
            (msg, code)
        }
        None => (None, None),
    };
    let message = message.filter(|m| !m.is_empty()).unwrap_or_else(|| {
        if !text.is_empty() {
            text.to_string()
        } else {
            format!("HTTP {} on {}", status, path)
        }
    });
    BackendError {
        message,
        status: Some(status),
        code,
    }
}

// ---------------------------------------------------------------------------
// Discovery / spawn
// ---------------------------------------------------------------------------

pub fn probe_backend(base_url: &str, timeout_ms: u64) -> Option<BackendInfo> {
    let clean = normalize_base_url(base_url);
    let agent = make_agent(Some(Duration::from_millis(timeout_ms)));
    // /api/backend/info
    if let Ok(mut resp) = agent.get(&format!("{}/api/backend/info", clean)).call() {
        let status = resp.status().as_u16();
        if (200..300).contains(&status) {
            if let Ok(text) = resp.body_mut().read_to_string() {
                if let Ok(value) = serde_json::from_str::<Value>(&text) {
                    return Some(normalize_backend_info(&value, &clean));
                }
            }
        }
    }
    // /v1/models fallback
    if let Ok(resp) = agent.get(&format!("{}/v1/models", clean)).call() {
        if (200..300).contains(&resp.status().as_u16()) {
            return Some(BackendInfo {
                url: clean.clone(),
                pid: 0,
                host_url: None,
                host_connected: false,
                version: "0.1.0".to_string(),
                started_at: String::new(),
            });
        }
    }
    None
}

fn normalize_backend_info(value: &Value, clean: &str) -> BackendInfo {
    let url = value
        .get("url")
        .and_then(|v| v.as_str())
        .map(normalize_base_url)
        .filter(|u| !u.is_empty())
        .unwrap_or_else(|| clean.to_string());
    BackendInfo {
        url,
        pid: value.get("pid").and_then(|v| v.as_i64()).unwrap_or(0),
        host_url: value
            .get("host_url")
            .or_else(|| value.get("hostUrl"))
            .and_then(|v| v.as_str())
            .map(|s| s.to_string()),
        host_connected: value
            .get("host_connected")
            .or_else(|| value.get("hostConnected"))
            .and_then(|v| v.as_bool())
            .unwrap_or(false),
        version: value
            .get("version")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string())
            .unwrap_or_else(|| "0.1.0".to_string()),
        started_at: value
            .get("started_at")
            .or_else(|| value.get("startedAt"))
            .and_then(|v| v.as_str())
            .map(|s| s.to_string())
            .unwrap_or_default(),
    }
}

pub type SpawnBackendFn = Box<dyn Fn(&Path) + Send + Sync>;

pub struct DiscoverBackendOptions {
    pub backend_url: Option<String>,
    pub default_url: Option<String>,
    pub novidia_home: Option<PathBuf>,
    pub backend_file_path: Option<PathBuf>,
    pub auto_spawn: bool,
    pub spawn_timeout_ms: u64,
    pub poll_interval_ms: u64,
    pub repo_root: Option<PathBuf>,
    pub spawn_backend: Option<SpawnBackendFn>,
}

impl Default for DiscoverBackendOptions {
    fn default() -> Self {
        Self {
            backend_url: None,
            default_url: None,
            novidia_home: None,
            backend_file_path: None,
            auto_spawn: true,
            spawn_timeout_ms: 20_000,
            poll_interval_ms: 250,
            repo_root: None,
            spawn_backend: None,
        }
    }
}

pub struct DiscoveredBackend {
    pub url: String,
    pub info: BackendInfo,
    pub spawned: bool,
}

/// Binário do backend Rust numa raiz conhecida: layout instalado
/// (`bin/novidia-backend`) ou build local (`backend/target/<perfil>/…`).
fn backend_binary_in(root: &Path) -> Option<PathBuf> {
    for candidate in [
        root.join("bin").join("novidia-backend"),
        root.join("backend")
            .join("target")
            .join("debug")
            .join("novidia-backend"),
        root.join("backend")
            .join("target")
            .join("release")
            .join("novidia-backend"),
    ] {
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

fn is_backend_root(dir: &Path) -> bool {
    backend_binary_in(dir).is_some() || dir.join("backend").join("Cargo.toml").exists()
}

fn default_spawn_backend(repo_root: &Path) {
    let binary = std::env::var_os("NOVIDIA_BACKEND_BIN")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .filter(|p| p.is_file())
        .or_else(|| backend_binary_in(repo_root))
        .or_else(|| {
            std::env::var_os("PATH").and_then(|path| {
                std::env::split_paths(&path)
                    .map(|d| d.join("novidia-backend"))
                    .find(|c| c.is_file())
            })
        });
    let Some(binary) = binary else {
        return;
    };
    let mut cmd = std::process::Command::new(binary);
    cmd.arg("serve")
        .current_dir(repo_root)
        .env("NOVIDIA_BACKEND_DIR", repo_root);
    cmd.stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    if let Ok(_child) = cmd.spawn() {}
}

pub fn resolve_backend_repo_root(override_root: Option<&Path>) -> PathBuf {
    if let Some(p) = override_root {
        return p.to_path_buf();
    }
    if let Ok(env_dir) = std::env::var("NOVIDIA_BACKEND_DIR") {
        if !env_dir.trim().is_empty() {
            let dir = PathBuf::from(env_dir.trim());
            if is_backend_root(&dir) {
                return dir;
            }
        }
    }
    // Ancestrais do cwd e do executável procurando o layout do backend.
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Ok(cwd) = std::env::current_dir() {
        candidates.push(cwd);
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(parent) = exe.parent() {
            candidates.push(parent.to_path_buf());
        }
    }
    for start in &candidates {
        let mut dir: Option<&Path> = Some(start.as_path());
        for _ in 0..6 {
            let Some(d) = dir else { break };
            if is_backend_root(d) {
                return d.to_path_buf();
            }
            dir = d.parent();
        }
    }
    let xdg = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home_dir().join(".local/share"));
    let xdg_backend = xdg.join("novidia/backend");
    if is_backend_root(&xdg_backend) {
        return xdg_backend;
    }
    candidates
        .into_iter()
        .next()
        .unwrap_or_else(|| PathBuf::from("."))
}

pub fn discover_or_spawn_backend(
    options: &DiscoverBackendOptions,
) -> Result<DiscoveredBackend, String> {
    let env_url = options
        .backend_url
        .clone()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| {
            std::env::var("NOVIDIA_BACKEND_URL")
                .ok()
                .filter(|s| !s.trim().is_empty())
        })
        .or_else(|| {
            std::env::var("PLAYGROUND_ORIGIN")
                .ok()
                .filter(|s| !s.trim().is_empty())
        });

    let backend_file_path = options
        .backend_file_path
        .clone()
        .unwrap_or_else(|| resolve_backend_file_path(options.novidia_home.as_deref()));

    let mut candidates: Vec<String> = Vec::new();
    let push_candidate = |url: &str, candidates: &mut Vec<String>| {
        let normalized = normalize_base_url(url);
        if !normalized.is_empty() && !candidates.contains(&normalized) {
            candidates.push(normalized);
        }
    };
    if let Some(u) = &env_url {
        push_candidate(u, &mut candidates);
    }
    if let Some(file) = read_backend_file(&backend_file_path) {
        push_candidate(&file.url, &mut candidates);
    }
    push_candidate(
        options
            .default_url
            .as_deref()
            .unwrap_or(DEFAULT_BACKEND_URL),
        &mut candidates,
    );

    for candidate in &candidates {
        if let Some(info) = probe_backend(candidate, 1500) {
            return Ok(DiscoveredBackend {
                url: candidate.clone(),
                info,
                spawned: false,
            });
        }
    }

    let spawn_allowed =
        options.auto_spawn && env_url.as_ref().is_none_or(|u| is_loopback_http_url(u));
    if !spawn_allowed {
        let first = candidates
            .first()
            .cloned()
            .unwrap_or_else(|| DEFAULT_BACKEND_URL.to_string());
        return Err(format!("Novidia backend is not reachable at {}.", first));
    }

    let repo_root = resolve_backend_repo_root(options.repo_root.as_deref());
    match &options.spawn_backend {
        Some(f) => f(&repo_root),
        None => default_spawn_backend(&repo_root),
    }

    let deadline = std::time::Instant::now() + Duration::from_millis(options.spawn_timeout_ms);
    loop {
        let mut targets = candidates.clone();
        if let Some(file) = read_backend_file(&backend_file_path) {
            let normalized = normalize_base_url(&file.url);
            if !targets.contains(&normalized) {
                targets.push(normalized);
            }
        }
        for target in &targets {
            if let Some(info) = probe_backend(target, 1000) {
                return Ok(DiscoveredBackend {
                    url: target.clone(),
                    info,
                    spawned: true,
                });
            }
        }
        if std::time::Instant::now() >= deadline {
            return Err(format!(
                "Timed out waiting {}s for Novidia backend to start.",
                (options.spawn_timeout_ms as f64 / 1000.0).round() as u64
            ));
        }
        std::thread::sleep(Duration::from_millis(options.poll_interval_ms.max(10)));
    }
}

// ---------------------------------------------------------------------------
// SSE frame parser
// ---------------------------------------------------------------------------

pub struct SseFrameParser {
    buffer: String,
    event_type: Option<String>,
    event_id: Option<String>,
    data_lines: Vec<String>,
}

impl Default for SseFrameParser {
    fn default() -> Self {
        Self::new()
    }
}

impl SseFrameParser {
    pub fn new() -> Self {
        Self {
            buffer: String::new(),
            event_type: None,
            event_id: None,
            data_lines: Vec::new(),
        }
    }

    pub fn feed(&mut self, chunk: &str) -> Vec<RealtimeEvent> {
        self.buffer.push_str(chunk);
        let mut events = Vec::new();
        while let Some(nl) = self.buffer.find('\n') {
            let mut line: String = self.buffer.drain(..=nl).collect();
            if line.ends_with('\n') {
                line.pop();
            }
            if line.ends_with('\r') {
                line.pop();
            }
            if let Some(event) = self.process_line(&line) {
                events.push(event);
            }
        }
        events
    }

    pub fn feed_eof(&mut self) -> Vec<RealtimeEvent> {
        let mut events = Vec::new();
        if !self.buffer.is_empty() {
            let line = std::mem::take(&mut self.buffer);
            let line = line.trim_end_matches(['\r', '\n']).to_string();
            if let Some(event) = self.process_line(&line) {
                events.push(event);
            }
        }
        if let Some(event) = self.flush() {
            events.push(event);
        }
        events
    }

    fn process_line(&mut self, line: &str) -> Option<RealtimeEvent> {
        if line.is_empty() {
            return self.flush();
        }
        if line.starts_with(':') {
            return None;
        }
        if let Some(v) = line.strip_prefix("event:") {
            self.event_type = Some(v.trim().to_string());
        } else if let Some(v) = line.strip_prefix("id:") {
            self.event_id = Some(v.trim().to_string());
        } else if let Some(v) = line.strip_prefix("data:") {
            self.data_lines.push(v.trim_start().to_string());
        }
        None
    }

    fn flush(&mut self) -> Option<RealtimeEvent> {
        if self.data_lines.is_empty() && self.event_type.is_none() {
            self.event_type = None;
            self.event_id = None;
            self.data_lines.clear();
            return None;
        }
        let data_str = self.data_lines.join("\n");
        let parsed: Result<Value, _> = serde_json::from_str(&data_str);
        let obj: Map<String, Value> = match &parsed {
            Ok(Value::Object(m)) => m.clone(),
            _ => Map::new(),
        };
        let resolved_type = self
            .event_type
            .clone()
            .filter(|t| !t.is_empty())
            .or_else(|| {
                obj.get("type")
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string())
            })
            .unwrap_or_else(|| "message".to_string());
        let frame_id_num = self
            .event_id
            .as_ref()
            .filter(|s| !s.is_empty() && s.chars().all(|c| c.is_ascii_digit()))
            .and_then(|s| s.parse::<i64>().ok());
        let obj_id = obj.get("id").and_then(|v| v.as_i64());
        let numeric_id = frame_id_num.or(obj_id);

        let payload: Map<String, Value> = match obj.get("data") {
            Some(Value::Object(m)) => m.clone(),
            _ => {
                if !obj.is_empty() {
                    obj.clone()
                } else if let Ok(Value::String(s)) = &parsed {
                    if !s.is_empty() {
                        let mut m = Map::new();
                        m.insert("text".to_string(), Value::String(s.clone()));
                        m
                    } else {
                        Map::new()
                    }
                } else {
                    Map::new()
                }
            }
        };
        let session_id = obj
            .get("sessionId")
            .or_else(|| obj.get("session_id"))
            .and_then(|v| v.as_str())
            .map(|s| s.to_string())
            .or_else(|| {
                payload
                    .get("sessionId")
                    .or_else(|| payload.get("session_id"))
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string())
            });
        let at = obj
            .get("at")
            .or_else(|| obj.get("createdAt"))
            .and_then(|v| v.as_str())
            .map(|s| s.to_string());

        self.event_type = None;
        self.event_id = None;
        self.data_lines.clear();
        Some(RealtimeEvent {
            id: numeric_id,
            event_type: resolved_type,
            session_id,
            data: payload,
            raw: data_str,
            at,
        })
    }
}

// ---------------------------------------------------------------------------
// Cliente
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct Attachment {
    pub name: String,
    pub encoding: String,
    pub content: String,
}

#[derive(Debug, Clone)]
pub enum SseOut {
    Event(RealtimeEvent),
    Status(SseConnectionStatus),
    Connected,
    Error(String),
}

pub struct EventSubscription {
    closed: Arc<AtomicBool>,
    pub last_event_id: Arc<std::sync::Mutex<Option<i64>>>,
}

impl EventSubscription {
    pub fn close(&self) {
        self.closed.store(true, Ordering::Relaxed);
    }
    pub fn is_closed(&self) -> bool {
        self.closed.load(Ordering::Relaxed)
    }
}

pub struct NovidiaBackendClient {
    pub base_url: String,
    reconnect_base_ms: u64,
    reconnect_max_ms: u64,
}

impl NovidiaBackendClient {
    pub fn new(base_url: &str) -> Self {
        Self {
            base_url: normalize_base_url(base_url),
            reconnect_base_ms: 300,
            reconnect_max_ms: 5000,
        }
    }

    pub fn with_reconnect(base_url: &str, base_ms: u64, max_ms: u64) -> Self {
        Self {
            base_url: normalize_base_url(base_url),
            reconnect_base_ms: base_ms.max(1),
            reconnect_max_ms: max_ms.max(base_ms),
        }
    }

    pub fn connect(options: &DiscoverBackendOptions) -> Result<(Self, DiscoveredBackend), String> {
        let discovered = discover_or_spawn_backend(options)?;
        Ok((Self::new(&discovered.url), discovered))
    }

    fn request_json<T>(
        &self,
        method: &str,
        path: &str,
        body: Option<&Value>,
    ) -> Result<T, BackendError>
    where
        T: serde::de::DeserializeOwned,
    {
        let agent = make_agent(None);
        let url = format!("{}{}", self.base_url, path);
        let mut resp = match method {
            "POST" => {
                let r = agent.post(&url);
                match body {
                    Some(b) => r
                        .header("content-type", "application/json")
                        .send(b.to_string()),
                    None => r.send(""),
                }
            }
            "PUT" => {
                let r = agent.put(&url);
                match body {
                    Some(b) => r
                        .header("content-type", "application/json")
                        .send(b.to_string()),
                    None => r.send(""),
                }
            }
            "PATCH" => {
                let r = agent.patch(&url);
                match body {
                    Some(b) => r
                        .header("content-type", "application/json")
                        .send(b.to_string()),
                    None => r.send(""),
                }
            }
            "DELETE" => agent.delete(&url).call(),
            _ => agent.get(&url).call(),
        }
        .map_err(|e| BackendError::new(e.to_string()))?;
        let status = resp.status().as_u16();
        let text = resp.body_mut().read_to_string().unwrap_or_default();
        if !(200..300).contains(&status) {
            return Err(error_from_response(path, status, &text));
        }
        if text.trim().is_empty() {
            // Objetos vazios: tenta T a partir de "null"/"{}".
            return serde_json::from_str::<T>("null")
                .or_else(|_| serde_json::from_str::<T>("{}"))
                .map_err(|e| BackendError::new(e.to_string()));
        }
        serde_json::from_str::<T>(&text).map_err(|e| BackendError::new(e.to_string()))
    }

    fn request_raw(
        &self,
        method: &str,
        path: &str,
        body: Option<&Value>,
    ) -> Result<Value, BackendError> {
        self.request_json::<Value>(method, path, body)
    }

    pub fn get_backend_info(&self) -> Result<BackendInfo, BackendError> {
        self.request_json("GET", "/api/backend/info", None)
    }

    pub fn get_backend_state(&self) -> Result<Value, BackendError> {
        match self.request_raw("GET", "/api/backend/state", None) {
            Ok(v) => Ok(v),
            Err(_) => self.request_raw("GET", "/dashboard/state", None),
        }
    }

    pub fn register_project(
        &self,
        path: &str,
        name: Option<&str>,
    ) -> Result<Option<Value>, BackendError> {
        let display_name = name.map(|s| s.to_string()).unwrap_or_else(|| {
            Path::new(path)
                .file_name()
                .map(|s| s.to_string_lossy().into_owned())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| path.to_string())
        });
        let body = serde_json::json!({ "path": path, "name": display_name });
        match self.request_raw("POST", "/api/projects", Some(&body)) {
            Ok(v) => Ok(Some(v)),
            Err(e) if e.status == Some(503) || e.status == Some(404) => Ok(None),
            Err(e) => Err(e),
        }
    }

    pub fn list_projects(&self) -> Result<Vec<ProjectRecord>, BackendError> {
        let v = self.request_raw("GET", "/api/projects", None)?;
        Ok(
            serde_json::from_value(v.get("projects").cloned().unwrap_or(Value::Null))
                .unwrap_or_default(),
        )
    }

    pub fn list_skills(
        &self,
        workspace: Option<&str>,
    ) -> Result<Vec<SkillCommandInfo>, BackendError> {
        let path = match workspace {
            Some(ws) => format!("/api/skills?root={}", encode_uri_component(ws)),
            None => "/api/skills".to_string(),
        };
        let v = self.request_raw("GET", &path, None)?;
        let items = v
            .get("skills")
            .and_then(|s| s.as_array())
            .cloned()
            .unwrap_or_default();
        let mut out = Vec::new();
        for item in items {
            let name = item.get("name").and_then(|x| x.as_str()).unwrap_or("");
            let desc_ok = item.get("description").is_some_and(|d| d.is_string());
            let invocable = item
                .get("user_invocable")
                .and_then(|x| x.as_bool())
                .unwrap_or(false);
            if valid_skill_name(name) && desc_ok && invocable {
                if let Ok(skill) = serde_json::from_value::<SkillCommandInfo>(item) {
                    out.push(skill);
                }
            }
        }
        Ok(out)
    }

    pub fn list_sessions(
        &self,
        workspace: Option<&str>,
    ) -> Result<Vec<SessionSummary>, BackendError> {
        let v = self.request_raw("GET", "/api/sessions", None)?;
        // Parse por item: um item malformado não pode derrubar a lista toda.
        let mut sessions: Vec<SessionSummary> = v
            .get("sessions")
            .and_then(|s| s.as_array())
            .map(|items| {
                items
                    .iter()
                    .filter_map(|item| serde_json::from_value::<SessionSummary>(item.clone()).ok())
                    .collect()
            })
            .unwrap_or_default();
        if let Some(ws) = workspace {
            let target = resolve_path(ws);
            sessions.retain(|s| !s.workspace.is_empty() && resolve_path(&s.workspace) == target);
        }
        Ok(sessions)
    }

    pub fn create_session(
        &self,
        title: Option<&str>,
        model: Option<&str>,
        workspace: Option<&str>,
    ) -> Result<SessionDetail, BackendError> {
        let mut body = Map::new();
        if let Some(t) = title {
            body.insert("title".into(), Value::String(t.to_string()));
        }
        if let Some(m) = model {
            body.insert("model".into(), Value::String(m.to_string()));
        }
        if let Some(w) = workspace {
            body.insert("workspace".into(), Value::String(w.to_string()));
        }
        self.request_json("POST", "/api/sessions", Some(&Value::Object(body)))
    }

    pub fn get_session(&self, id: &str) -> Result<SessionDetail, BackendError> {
        self.request_json(
            "GET",
            &format!("/api/sessions/{}", encode_uri_component(id)),
            None,
        )
    }

    pub fn update_session(&self, id: &str, patch: &Value) -> Result<SessionSummary, BackendError> {
        self.request_json(
            "PATCH",
            &format!("/api/sessions/{}", encode_uri_component(id)),
            Some(patch),
        )
    }

    pub fn name_session_from_prompt(
        &self,
        summary: &SessionSummary,
        detail: Option<&SessionDetail>,
    ) -> Result<SessionSummary, BackendError> {
        if is_meaningful_title(&summary.title, &summary.workspace) {
            return Ok(summary.clone());
        }
        let owned_detail;
        let detail = match detail {
            Some(d) => d,
            None => {
                owned_detail = self.get_session(&summary.id)?;
                &owned_detail
            }
        };
        if detail.title != summary.title {
            return Ok(detail.summary.clone());
        }
        let first_user = detail.messages.iter().find(|m| m.role == "user");
        let Some(first_user) = first_user else {
            return Ok(summary.clone());
        };
        let normalized: String = first_user
            .text
            .chars()
            .map(|c| {
                let cp = c as u32;
                if cp < 0x20 || (0x7f..=0x9f).contains(&cp) {
                    ' '
                } else {
                    c
                }
            })
            .collect::<String>()
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        // Colapsa espaços múltiplos (equivale ao replace \s+ do TS).
        let collapsed: String = normalized.split_whitespace().collect::<Vec<_>>().join(" ");
        let generated: String = collapsed.chars().take(150).collect();
        if generated == summary.title || generated.is_empty() {
            return Ok(summary.clone());
        }
        let patch = serde_json::json!({ "title": generated });
        self.update_session(&summary.id, &patch)
    }

    pub fn find_or_create_workspace_session(
        &self,
        workspace: &str,
        session_id: Option<&str>,
        resume: bool,
        model: Option<&str>,
        title: Option<&str>,
    ) -> Result<(SessionDetail, bool), BackendError> {
        if let Some(id) = session_id {
            return Ok((self.get_session(id)?, true));
        }
        if resume {
            let mut sessions = self.list_sessions(Some(workspace))?;
            sessions.retain(|s| !s.archived.unwrap_or(false));
            sessions.sort_by_key(|s| std::cmp::Reverse(session_time(s)));
            if let Some(first) = sessions.first() {
                let detail = self.get_session(&first.id)?;
                return Ok((detail, true));
            }
        }
        let default_title = Path::new(workspace)
            .file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "Novidia CLI".to_string());
        let create_title = title.map(|s| s.to_string()).unwrap_or(default_title);
        let detail = self.create_session(Some(&create_title), model, Some(workspace))?;
        Ok((detail, false))
    }

    pub fn send_message(
        &self,
        session_id: &str,
        text: &str,
        model: Option<&str>,
        plan_mode: Option<bool>,
        attachments: &[Attachment],
    ) -> Result<Value, BackendError> {
        let atts: Vec<Value> = attachments
            .iter()
            .map(|a| serde_json::json!({ "name": a.name, "encoding": a.encoding, "content": a.content }))
            .collect();
        let mut body = Map::new();
        body.insert("text".into(), Value::String(text.to_string()));
        if let Some(m) = model {
            body.insert("model".into(), Value::String(m.to_string()));
        }
        if let Some(p) = plan_mode {
            body.insert("planMode".into(), Value::Bool(p));
        }
        body.insert("attachments".into(), Value::Array(atts));
        self.request_raw(
            "POST",
            &format!(
                "/api/sessions/{}/messages",
                encode_uri_component(session_id)
            ),
            Some(&Value::Object(body)),
        )
    }

    /// Reenvia o turno interrompido a partir do histórico, sem anexar mensagem nova.
    pub fn continue_session(
        &self,
        session_id: &str,
        model: Option<&str>,
        plan_mode: bool,
    ) -> Result<Value, BackendError> {
        let mut body = Map::new();
        if let Some(m) = model {
            body.insert("model".into(), Value::String(m.to_string()));
        }
        body.insert("planMode".into(), Value::Bool(plan_mode));
        self.request_raw(
            "POST",
            &format!(
                "/api/sessions/{}/continue",
                encode_uri_component(session_id)
            ),
            Some(&Value::Object(body)),
        )
    }

    pub(crate) fn list_subagents(
        &self,
        session_id: &str,
    ) -> Result<Vec<crate::subagents::Child>, BackendError> {
        let session = encode_uri_component(session_id);
        self.request_json("GET", &format!("/api/sessions/{session}/subagents"), None)
    }

    pub(crate) fn subagent_activity(
        &self,
        session_id: &str,
        child_id: &str,
    ) -> Result<crate::subagents::Activity, BackendError> {
        let session = encode_uri_component(session_id);
        let child = encode_uri_component(child_id);
        self.request_json(
            "GET",
            &format!("/api/sessions/{session}/subagents/{child}"),
            None,
        )
    }

    pub(crate) fn interrupt_subagent(
        &self,
        session_id: &str,
        child_id: &str,
    ) -> Result<(), BackendError> {
        let session = encode_uri_component(session_id);
        let child = encode_uri_component(child_id);
        self.request_raw(
            "POST",
            &format!("/api/sessions/{session}/subagents/{child}/interrupt"),
            None,
        )?;
        Ok(())
    }

    pub fn cancel_session(&self, session_id: &str) -> Result<Value, BackendError> {
        self.request_raw(
            "POST",
            &format!("/api/sessions/{}/cancel", encode_uri_component(session_id)),
            None,
        )
    }

    pub fn get_session_diffs(
        &self,
        session_id: &str,
    ) -> Result<SessionDiffsResponse, BackendError> {
        self.request_json(
            "GET",
            &format!("/api/sessions/{}/diffs", encode_uri_component(session_id)),
            None,
        )
    }

    pub fn ask_btw(
        &self,
        session_id: &str,
        question: &str,
        model: Option<&str>,
    ) -> Result<BtwResponse, BackendError> {
        let mut body = Map::new();
        body.insert("question".into(), Value::String(question.to_string()));
        if let Some(m) = model {
            body.insert("model".into(), Value::String(m.to_string()));
        }
        self.request_json(
            "POST",
            &format!("/api/sessions/{}/btw", encode_uri_component(session_id)),
            Some(&Value::Object(body)),
        )
    }

    pub fn get_approval_mode(&self) -> Result<ApprovalMode, BackendError> {
        let v = self.request_raw("GET", "/api/approval-mode", None)?;
        Ok(v.get("mode")
            .and_then(|m| m.as_str())
            .and_then(normalize_approval_mode)
            .unwrap_or_default())
    }

    pub fn set_approval_mode(&self, mode: ApprovalMode) -> Result<ApprovalMode, BackendError> {
        let body = serde_json::json!({ "mode": mode.as_str() });
        let v = self.request_raw("POST", "/api/approval-mode", Some(&body))?;
        Ok(v.get("mode")
            .and_then(|m| m.as_str())
            .and_then(normalize_approval_mode)
            .unwrap_or(mode))
    }

    pub fn cycle_approval_mode(
        &self,
        current: Option<ApprovalMode>,
    ) -> Result<ApprovalMode, BackendError> {
        let base = match current {
            Some(m) => m,
            None => self.get_approval_mode()?,
        };
        self.set_approval_mode(next_approval_mode(base))
    }

    pub fn list_approvals(&self) -> Result<Vec<PendingApproval>, BackendError> {
        let v = self.request_raw("GET", "/api/approvals", None)?;
        Ok(
            serde_json::from_value(v.get("approvals").cloned().unwrap_or(Value::Null))
                .unwrap_or_default(),
        )
    }

    pub fn resolve_approval(
        &self,
        id: &str,
        decision: ApprovalDecision,
        session_id: Option<&str>,
    ) -> Result<ApprovalOutcome, BackendError> {
        let mut body = Map::new();
        body.insert("approvalId".into(), Value::String(id.to_string()));
        if let Some(s) = session_id {
            body.insert("sessionId".into(), Value::String(s.to_string()));
        }
        body.insert(
            "approved".into(),
            Value::Bool(decision != ApprovalDecision::Deny),
        );
        body.insert(
            "decision".into(),
            Value::String(decision.as_str().to_string()),
        );
        self.request_json(
            "POST",
            &format!("/api/approvals/{}", encode_uri_component(id)),
            Some(&Value::Object(body)),
        )
    }

    pub fn list_models(&self) -> Vec<ModelCatalogItem> {
        let mut map: HashMap<String, ModelCatalogItem> = HashMap::new();
        let mut order: Vec<String> = Vec::new();
        for m in default_models() {
            order.push(m.id.clone());
            map.insert(m.id.clone(), m);
        }
        let agent = make_agent(None);
        // /api/models
        if let Ok(mut resp) = agent.get(&format!("{}/api/models", self.base_url)).call() {
            if (200..300).contains(&resp.status().as_u16()) {
                if let Ok(text) = resp.body_mut().read_to_string() {
                    if let Ok(v) = serde_json::from_str::<Value>(&text) {
                        if let Some(models) = v.get("models").and_then(|m| m.as_array()) {
                            for item in models {
                                if let Ok(model) =
                                    serde_json::from_value::<ModelCatalogItem>(item.clone())
                                {
                                    if !map.contains_key(&model.id) {
                                        order.push(model.id.clone());
                                    }
                                    map.insert(model.id.clone(), model);
                                }
                            }
                        }
                    }
                }
            }
        }
        // /v1/models
        if let Ok(mut resp) = agent.get(&format!("{}/v1/models", self.base_url)).call() {
            if (200..300).contains(&resp.status().as_u16()) {
                if let Ok(text) = resp.body_mut().read_to_string() {
                    if let Ok(v) = serde_json::from_str::<Value>(&text) {
                        if let Some(data) = v.get("data").and_then(|d| d.as_array()) {
                            for item in data {
                                let Some(id) = item.get("id").and_then(|x| x.as_str()) else {
                                    continue;
                                };
                                if map.contains_key(id) {
                                    continue;
                                }
                                let provider = item
                                    .get("owned_by")
                                    .and_then(|x| x.as_str())
                                    .map(|s| s.to_string())
                                    .unwrap_or_else(|| {
                                        id.split('/')
                                            .next()
                                            .filter(|s| !s.is_empty())
                                            .map(|s| s.to_string())
                                            .unwrap_or_else(|| "nvidia".to_string())
                                    });
                                order.push(id.to_string());
                                map.insert(
                                    id.to_string(),
                                    ModelCatalogItem {
                                        id: id.to_string(),
                                        name: id.to_string(),
                                        provider,
                                        default_model: None,
                                    },
                                );
                            }
                        }
                    }
                }
            }
        }
        order.iter().filter_map(|id| map.get(id).cloned()).collect()
    }

    pub fn subscribe_events(&self, tx: mpsc::Sender<SseOut>) -> EventSubscription {
        let closed = Arc::new(AtomicBool::new(false));
        let last_id = Arc::new(std::sync::Mutex::new(None::<i64>));
        let base_url = self.base_url.clone();
        let base_ms = self.reconnect_base_ms;
        let max_ms = self.reconnect_max_ms;
        let thread_last = last_id.clone();
        let thread_closed = closed.clone();
        std::thread::spawn(move || {
            let mut backoff = base_ms;
            'outer: loop {
                if thread_closed.load(Ordering::Relaxed) {
                    break;
                }
                let status = if thread_last.lock().unwrap().is_some() {
                    SseConnectionStatus::Reconnecting
                } else {
                    SseConnectionStatus::Connecting
                };
                if tx.send(SseOut::Status(status)).is_err() {
                    break;
                }
                let agent = make_agent_sse();
                let last_snapshot = *thread_last.lock().unwrap();
                let mut req = agent
                    .get(&format!("{}/api/events", base_url))
                    .header("accept", "text/event-stream");
                if let Some(id) = last_snapshot {
                    req = req.header("last-event-id", id.to_string());
                }
                match req.call() {
                    Ok(mut resp) => {
                        let status_code = resp.status().as_u16();
                        if !(200..300).contains(&status_code) {
                            let _ = tx.send(SseOut::Error(format!(
                                "SSE /api/events returned HTTP {}",
                                status_code
                            )));
                        } else {
                            backoff = base_ms;
                            let _ = tx.send(SseOut::Status(SseConnectionStatus::Connected));
                            let _ = tx.send(SseOut::Connected);
                            let mut parser = SseFrameParser::new();
                            let reader = resp.body_mut().as_reader();
                            let mut buffered = BufReader::new(reader);
                            let mut line = String::new();
                            loop {
                                if thread_closed.load(Ordering::Relaxed) {
                                    break 'outer;
                                }
                                line.clear();
                                match buffered.read_line(&mut line) {
                                    Ok(0) => break,
                                    Ok(_) => {
                                        let events = parser.feed(&line);
                                        for event in events {
                                            if let Some(id) = event.id {
                                                *thread_last.lock().unwrap() = Some(id);
                                            }
                                            if tx.send(SseOut::Event(event)).is_err() {
                                                break 'outer;
                                            }
                                        }
                                    }
                                    Err(e) => {
                                        let _ = tx.send(SseOut::Error(e.to_string()));
                                        break;
                                    }
                                }
                            }
                        }
                    }
                    Err(e) => {
                        if !thread_closed.load(Ordering::Relaxed) {
                            let _ = tx.send(SseOut::Error(e.to_string()));
                        }
                    }
                }
                if thread_closed.load(Ordering::Relaxed) {
                    break;
                }
                let _ = tx.send(SseOut::Status(SseConnectionStatus::Reconnecting));
                sleep_interruptible(Duration::from_millis(backoff), &thread_closed);
                backoff = (backoff * 2).min(max_ms);
            }
            let _ = tx.send(SseOut::Status(SseConnectionStatus::Disconnected));
        });
        EventSubscription {
            closed,
            last_event_id: last_id,
        }
    }
}

fn sleep_interruptible(dur: Duration, closed: &AtomicBool) {
    let start = std::time::Instant::now();
    while start.elapsed() < dur {
        if closed.load(Ordering::Relaxed) {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn valid_skill_name(name: &str) -> bool {
    let mut chars = name.chars();
    match chars.next() {
        Some(c) if c.is_ascii_alphanumeric() && !c.is_ascii_uppercase() => {}
        _ => return false,
    }
    name.chars()
        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

fn session_time(s: &SessionSummary) -> i64 {
    let raw = s
        .updated_at
        .as_deref()
        .or(s.created_at.as_deref())
        .unwrap_or("");
    parse_rfc3339_to_epoch(raw)
}

pub fn parse_rfc3339_to_epoch(s: &str) -> i64 {
    // Parser mínimo para ISO-8601 UTC ("2024-01-01T12:00:00Z" e frações/offsets simples).
    let bytes = s.as_bytes();
    if bytes.len() < 19 {
        return 0;
    }
    let num = |a: usize, b: usize| -> Option<i64> { s.get(a..b)?.parse().ok() };
    let (Some(y), Some(mo), Some(d), Some(h), Some(mi), Some(sec)) = (
        num(0, 4),
        num(5, 7),
        num(8, 10),
        num(11, 13),
        num(14, 16),
        num(17, 19),
    ) else {
        return 0;
    };
    let days = days_from_civil(y, mo as u32, d as u32);
    let mut epoch = days * 86400 + h * 3600 + mi * 60 + sec;
    // Offset +hh:mm / -hh:mm após os segundos (ignora fração).
    if let Some(rel) = s[19..].find(['+', '-']) {
        let tpos = 19 + rel;
        if tpos >= 19 {
            let sign = if s.as_bytes()[tpos] == b'+' { 1 } else { -1 };
            let off = &s[tpos + 1..];
            let oh: i64 = off.get(0..2).and_then(|x| x.parse().ok()).unwrap_or(0);
            let om: i64 = off.get(3..5).and_then(|x| x.parse().ok()).unwrap_or(0);
            epoch -= sign * (oh * 3600 + om * 60);
        }
    }
    epoch
}

fn days_from_civil(y_in: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y_in - 1 } else { y_in };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = ((m + 9) % 12) as i64;
    let doy = (153 * mp + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

fn is_meaningful_title(title: &str, workspace: &str) -> bool {
    if title.trim().is_empty() || title == "Nova sessão" {
        return false;
    }
    let base = Path::new(workspace)
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    if !base.is_empty() && title == base {
        return false;
    }
    // "{basename} ({h:mm:ss AM|PM})"
    if !base.is_empty() {
        if let Some(rest) = title
            .strip_prefix(&base)
            .and_then(|r| r.strip_prefix(" ("))
            .and_then(|r| r.strip_suffix(')'))
        {
            if is_time_pattern(rest) {
                return false;
            }
        }
    }
    true
}

fn is_time_pattern(s: &str) -> bool {
    // h:mm:ss AM/PM  (1-2 dígitos : 2 : 2 espaço AM|PM)
    let Some((time, ampm)) = s.split_once(' ') else {
        return false;
    };
    if ampm != "AM" && ampm != "PM" {
        return false;
    }
    let parts: Vec<&str> = time.split(':').collect();
    if parts.len() != 3 {
        return false;
    }
    !parts[0].is_empty()
        && parts[0].len() <= 2
        && parts[1].len() == 2
        && parts[2].len() == 2
        && parts.iter().all(|p| p.chars().all(|c| c.is_ascii_digit()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interrupted_sse_frame_does_not_advance_replay_cursor() {
        use std::io::Write;
        use std::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let client = NovidiaBackendClient::with_reconnect(
            &format!("http://{}", listener.local_addr().unwrap()),
            1,
            1,
        );
        let server = std::thread::spawn(move || {
            let reply = |body: &str| {
                let (mut socket, _) = listener.accept().unwrap();
                socket
                    .set_read_timeout(Some(Duration::from_secs(2)))
                    .unwrap();
                let mut headers = String::new();
                let mut reader = BufReader::new(&socket);
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap() == 0 || line == "\r\n" {
                        break;
                    }
                    headers.push_str(&line);
                }
                write!(
                    socket,
                    "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n{body}"
                )
                .unwrap();
                headers.to_ascii_lowercase()
            };
            reply(concat!(
                "id: 1\nevent: assistant.delta\ndata: {\"text\":\"hello\"}\n\n",
                "id: 2\nevent: assistant.delta\ndata: {\"text\":\"wor"
            ));
            assert!(
                reply("id: 2\nevent: assistant.delta\ndata: {\"text\":\"world\"}\n\n")
                    .contains("last-event-id: 1\r\n")
            );
        });

        let (tx, rx) = mpsc::channel();
        let subscription = client.subscribe_events(tx);
        let mut events = Vec::new();
        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        while events.len() < 2 {
            if let SseOut::Event(event) = rx
                .recv_timeout(deadline.saturating_duration_since(std::time::Instant::now()))
                .unwrap()
            {
                events.push(event);
            }
        }
        subscription.close();
        server.join().unwrap();
        assert_eq!(events[0].id, Some(1));
        assert_eq!(events[1].id, Some(2));
        assert_eq!(events[1].data["text"], "world");
    }

    #[test]
    fn summary_aliases_camelcase_do_host() {
        // O host responde em camelCase; o picker filtra por messageCount > 0.
        let v: SessionSummary = serde_json::from_value(serde_json::json!({
            "id": "s1",
            "title": "t",
            "workspace": "/w",
            "messageCount": 323,
            "createdAt": "2026-01-01T00:00:00Z",
            "updatedAt": "2026-01-02T00:00:00Z",
        }))
        .expect("deserialize camelCase");
        assert_eq!(v.message_count, Some(323));
        assert_eq!(v.created_at.as_deref(), Some("2026-01-01T00:00:00Z"));
        assert_eq!(v.updated_at.as_deref(), Some("2026-01-02T00:00:00Z"));

        // O host emite model:null em sessões sem modelo; isso derrubava a
        // lista inteira (picker vazio) porque default só cobre ausência.
        let null_model: SessionSummary = serde_json::from_value(serde_json::json!({
            "id": "s2",
            "title": null,
            "model": null,
            "workspace": "/w",
            "messageCount": 5,
        }))
        .expect("deserialize com nulls");
        assert_eq!(null_model.model, "");
        assert_eq!(null_model.title, "");
        assert_eq!(null_model.message_count, Some(5));
    }

    #[test]
    fn aliases_and_modes() {
        assert_eq!(resolve_model_alias("GLM"), "z-ai/glm-5.3-flash");
        assert_eq!(resolve_model_alias("  custom/model "), "custom/model");
        assert_eq!(
            normalize_approval_mode("Accept-Edits"),
            Some(ApprovalMode::AcceptEdits)
        );
        assert_eq!(normalize_approval_mode("auto"), Some(ApprovalMode::Yolo));
        assert_eq!(normalize_approval_mode("nope"), None);
        assert_eq!(next_approval_mode(ApprovalMode::Yolo), ApprovalMode::Normal);
    }

    #[test]
    fn loopback_checks() {
        assert!(is_loopback_http_url("http://127.0.0.1:8788"));
        assert!(is_loopback_http_url("https://localhost"));
        assert!(is_loopback_http_url("http://[::1]:8788/x"));
        assert!(!is_loopback_http_url("http://example.com"));
        assert!(!is_loopback_http_url("ftp://127.0.0.1"));
    }

    #[test]
    fn sse_parser_frames() {
        let mut parser = SseFrameParser::new();
        let events = parser.feed("id: 7\nevent: assistant.delta\ndata: {\"type\":\"assistant.delta\",\"data\":{\"text\":\"hi\"}}\n\n");
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].id, Some(7));
        assert_eq!(events[0].event_type, "assistant.delta");
        assert_eq!(
            events[0].data.get("text").and_then(|v| v.as_str()),
            Some("hi")
        );
        // Comentário e dados parciais.
        let mut p2 = SseFrameParser::new();
        assert!(p2.feed(": ping\n").is_empty());
        assert!(p2.feed("data: {\"a\":1").is_empty());
        let evs = p2.feed("}\n\n");
        assert_eq!(evs.len(), 1);
        assert_eq!(evs[0].event_type, "message");
    }

    #[test]
    fn rfc3339_parse() {
        assert_eq!(parse_rfc3339_to_epoch("1970-01-01T00:00:00Z"), 0);
        assert_eq!(parse_rfc3339_to_epoch("1970-01-01T01:00:00+01:00"), 0);
        assert!(parse_rfc3339_to_epoch("2024-06-15T12:30:45.123Z") > 0);
        assert_eq!(parse_rfc3339_to_epoch("garbage"), 0);
    }
}
