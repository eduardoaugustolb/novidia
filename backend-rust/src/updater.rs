//! Atualizações do backend a partir das releases do GitHub — port de
//! `backend/updater.ts`.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub const DEFAULT_GITHUB_REPO: &str = "eduardoaugustolb/novidia";
pub const UPDATE_CACHE_TTL_MS: i64 = 6 * 60 * 60 * 1000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SemverParts {
    pub major: i64,
    pub minor: i64,
    pub patch: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReleaseInfo {
    pub tag: String,
    pub version: String,
    pub url: String,
    #[serde(rename = "tarballUrl")]
    pub tarball_url: String,
    #[serde(rename = "assetUrls")]
    pub asset_urls: BTreeMap<String, String>,
    pub notes: String,
    #[serde(rename = "publishedAt")]
    pub published_at: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UpdateStatus {
    pub current: String,
    pub latest: Option<String>,
    #[serde(rename = "updateAvailable")]
    pub update_available: bool,
    pub tag: Option<String>,
    pub url: Option<String>,
    #[serde(rename = "assetUrls")]
    pub asset_urls: BTreeMap<String, String>,
    pub notes: Option<String>,
    #[serde(rename = "checkedAt")]
    pub checked_at: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cached: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ApplyUpdateResult {
    pub ok: bool,
    pub from: String,
    pub to: String,
    #[serde(rename = "restartRequired")]
    pub restart_required: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SpawnResult {
    pub exit_code: i64,
    pub stdout: String,
    pub stderr: String,
}

/// Transporte HTTP injetável (equivalente a `FetchLike`).
#[async_trait::async_trait]
pub trait FetchLike: Send + Sync {
    async fn get(&self, url: &str, headers: &[(String, String)]) -> Result<(i64, Vec<u8>), String>;
}

pub struct ReqwestFetch {
    pub client: reqwest::Client,
    pub timeout: std::time::Duration,
}

#[async_trait::async_trait]
impl FetchLike for ReqwestFetch {
    async fn get(&self, url: &str, headers: &[(String, String)]) -> Result<(i64, Vec<u8>), String> {
        let mut req = self.client.get(url).timeout(self.timeout);
        for (k, v) in headers {
            req = req.header(k.as_str(), v.as_str());
        }
        let resp = req.send().await.map_err(|e| e.to_string())?;
        let status = resp.status().as_u16() as i64;
        let bytes = resp.bytes().await.map_err(|e| e.to_string())?.to_vec();
        Ok((status, bytes))
    }
}

/// Processo externo injetável (equivalente a `SpawnLike`).
pub trait SpawnLike: Send + Sync {
    fn spawn(&self, cmd: &[&str], cwd: &Path, env: &[(String, String)]) -> SpawnResult;
}

pub struct ProcessSpawn;

impl SpawnLike for ProcessSpawn {
    fn spawn(&self, cmd: &[&str], cwd: &Path, env: &[(String, String)]) -> SpawnResult {
        let mut command = std::process::Command::new(cmd[0]);
        command.args(&cmd[1..]).current_dir(cwd);
        for (k, v) in env {
            command.env(k, v);
        }
        match command.output() {
            Ok(out) => SpawnResult {
                exit_code: out.status.code().unwrap_or(-1) as i64,
                stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
                stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
            },
            Err(e) => SpawnResult { exit_code: -1, stdout: String::new(), stderr: e.to_string() },
        }
    }
}

pub fn home_dir(env: &std::collections::HashMap<String, String>) -> PathBuf {
    if let Some(h) = env.get("HOME").filter(|v| !v.is_empty()) {
        return PathBuf::from(h);
    }
    PathBuf::from(std::env::var_os("HOME").unwrap_or_default())
}

pub fn resolve_novidia_home(override_: Option<&str>, env: &std::collections::HashMap<String, String>) -> PathBuf {
    let custom = override_.map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
        .or_else(|| env.get("NOVIDIA_HOME").map(|s| s.trim().to_string()).filter(|s| !s.is_empty()));
    match custom {
        Some(c) => {
            let p = PathBuf::from(&c);
            if p.is_absolute() {
                p
            } else {
                std::env::current_dir().unwrap_or_default().join(p)
            }
        }
        None => home_dir(env).join(".novidia"),
    }
}

/// Raiz do repo: o TS usa dois níveis acima de `backend/updater.ts`. Aqui
/// subimos a partir do CWD até achar `backend/cli.ts` (fallback: CWD).
pub fn repo_root_from_cwd() -> PathBuf {
    let mut dir = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    loop {
        if dir.join("backend").join("cli.ts").exists() {
            return dir;
        }
        if !dir.pop() {
            break;
        }
    }
    std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
}

pub fn resolve_backend_dir(override_: Option<&str>, env: &std::collections::HashMap<String, String>) -> PathBuf {
    let custom = override_.map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
        .or_else(|| env.get("NOVIDIA_BACKEND_DIR").map(|s| s.trim().to_string()).filter(|s| !s.is_empty()));
    match custom {
        Some(c) => {
            let p = PathBuf::from(&c);
            if p.is_absolute() {
                p
            } else {
                std::env::current_dir().unwrap_or_default().join(p)
            }
        }
        None => repo_root_from_cwd(),
    }
}

pub fn read_current_version(base_dir: &Path, env: &std::collections::HashMap<String, String>) -> String {
    for name in ["package.json", "version.json"] {
        if let Ok(raw) = std::fs::read_to_string(base_dir.join(name)) {
            if let Ok(parsed) = serde_json::from_str::<serde_json::Value>(&raw) {
                if let Some(v) = parsed.get("version").and_then(|v| v.as_str()) {
                    if !v.trim().is_empty() {
                        return v.trim().to_string();
                    }
                }
            }
        }
    }
    if let Some(v) = env.get("NOVIDIA_VERSION").map(|s| s.trim().to_string()).filter(|s| !s.is_empty()) {
        return v;
    }
    "0.1.0".to_string()
}

pub fn parse_version(raw: &str) -> Option<SemverParts> {
    let cleaned = raw.trim();
    let cleaned = strip_leading_v(cleaned);
    let cleaned = cleaned.split('-').next().unwrap_or("");
    let cleaned = cleaned.split('+').next().unwrap_or("");
    let parts: Vec<&str> = cleaned.split('.').collect();
    if parts.len() != 3 {
        return None;
    }
    let num = |s: &str| -> Option<i64> {
        if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        s.parse::<i64>().ok()
    };
    Some(SemverParts { major: num(parts[0])?, minor: num(parts[1])?, patch: num(parts[2])? })
}

fn strip_leading_v(s: &str) -> &str {
    if s.len() >= 2 && (s.as_bytes()[0] == b'v' || s.as_bytes()[0] == b'V') {
        &s[1..]
    } else {
        s
    }
}

pub fn compare_versions(a: &str, b: &str) -> i64 {
    let (Some(pa), Some(pb)) = (parse_version(a), parse_version(b)) else {
        return 0;
    };
    if pa.major != pb.major {
        return if pa.major < pb.major { -1 } else { 1 };
    }
    if pa.minor != pb.minor {
        return if pa.minor < pb.minor { -1 } else { 1 };
    }
    if pa.patch != pb.patch {
        return if pa.patch < pb.patch { -1 } else { 1 };
    }
    0
}

pub fn is_valid_release_tag(tag: &str) -> bool {
    // /^v0\.\d+\.\d+$/
    let t = tag.trim();
    let Some(rest) = t.strip_prefix("v0.") else { return false };
    let parts: Vec<&str> = rest.split('.').collect();
    parts.len() == 2
        && parts.iter().all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
}

pub struct FetchOptions<'a> {
    pub repo: Option<&'a str>,
    pub token: Option<&'a str>,
    pub timeout_ms: i64,
}

pub async fn fetch_latest_release<F: FetchLike>(
    fetch_impl: &F,
    options: &FetchOptions<'_>,
    env: &std::collections::HashMap<String, String>,
) -> Result<Option<ReleaseInfo>, String> {
    let repo = options.repo.map(|s| s.trim()).filter(|s| !s.is_empty()).unwrap_or(DEFAULT_GITHUB_REPO);
    let token = options
        .token
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .or_else(|| env.get("GITHUB_TOKEN").map(|s| s.trim().to_string()).filter(|s| !s.is_empty()));
    let _ = options.timeout_ms;
    let mut headers: Vec<(String, String)> = vec![
        ("Accept".to_string(), "application/vnd.github+json".to_string()),
        ("User-Agent".to_string(), "novidia-updater".to_string()),
    ];
    if let Some(t) = &token {
        headers.push(("Authorization".to_string(), format!("Bearer {t}")));
    }
    let url = format!("https://api.github.com/repos/{repo}/releases/latest");
    let (status, bytes) = fetch_impl.get(&url, &headers).await?;
    if !(200..300).contains(&status) {
        return Err(format!("GitHub API returned {status}"));
    }
    let data: serde_json::Value = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
    let tag = data.get("tag_name").and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
    if !is_valid_release_tag(&tag) {
        return Ok(None);
    }
    let mut asset_urls: BTreeMap<String, String> = BTreeMap::new();
    if let Some(assets) = data.get("assets").and_then(|a| a.as_array()) {
        for asset in assets {
            if let (Some(name), Some(download)) = (
                asset.get("name").and_then(|v| v.as_str()),
                asset.get("browser_download_url").and_then(|v| v.as_str()),
            ) {
                asset_urls.insert(name.to_string(), download.to_string());
            }
        }
    }
    Ok(Some(ReleaseInfo {
        tag: tag.clone(),
        version: tag[1..].to_string(),
        url: data
            .get("html_url")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string())
            .unwrap_or_else(|| format!("https://github.com/{repo}/releases/tag/{tag}")),
        tarball_url: format!("https://github.com/{repo}/archive/refs/tags/{tag}.tar.gz"),
        asset_urls,
        notes: data.get("body").and_then(|v| v.as_str()).unwrap_or("").to_string(),
        published_at: data.get("published_at").and_then(|v| v.as_str()).map(|s| s.to_string()),
    }))
}

pub struct CheckOptions<'a> {
    pub repo: Option<&'a str>,
    pub force: bool,
    pub novidia_home: Option<&'a str>,
    pub current_version: Option<&'a str>,
    pub token: Option<&'a str>,
    pub now_ms: Option<i64>,
}

fn iso_from_ms(ms: i64) -> String {
    chrono::DateTime::from_timestamp_millis(ms)
        .map(|dt| dt.format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string())
        .unwrap_or_else(|| "1970-01-01T00:00:00.000Z".to_string())
}

fn parse_iso_ms(s: &str) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(s).ok().map(|dt| dt.timestamp_millis())
}

pub async fn check_for_update<F: FetchLike>(
    fetch_impl: &F,
    options: &CheckOptions<'_>,
    env: &std::collections::HashMap<String, String>,
) -> UpdateStatus {
    let novidia_home = resolve_novidia_home(options.novidia_home, env);
    let cache_path = novidia_home.join("update-state.json");
    let current = options
        .current_version
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| read_current_version(&repo_root_from_cwd(), env));
    let now_ms = options.now_ms.unwrap_or_else(|| chrono::Utc::now().timestamp_millis());

    if !options.force {
        if let Ok(raw) = std::fs::read_to_string(&cache_path) {
            if let Ok(mut cached) = serde_json::from_str::<UpdateStatus>(&raw) {
                if let Some(checked_ms) = parse_iso_ms(&cached.checked_at) {
                    if now_ms - checked_ms < UPDATE_CACHE_TTL_MS {
                        cached.update_available = cached
                            .latest
                            .as_ref()
                            .map(|latest| compare_versions(&current, latest) < 0)
                            .unwrap_or(false);
                        cached.current = current;
                        cached.cached = Some(true);
                        return cached;
                    }
                }
            }
        }
    }

    let checked_at = iso_from_ms(now_ms);
    let fetch_options = FetchOptions { repo: options.repo, token: options.token, timeout_ms: 10_000 };
    match fetch_latest_release(fetch_impl, &fetch_options, env).await {
        Ok(release) => {
            let status = match release {
                Some(r) => UpdateStatus {
                    current: current.clone(),
                    latest: Some(r.version.clone()),
                    update_available: compare_versions(&current, &r.version) < 0,
                    tag: Some(r.tag.clone()),
                    url: Some(r.url.clone()),
                    asset_urls: r.asset_urls.clone(),
                    notes: Some(r.notes.clone()),
                    checked_at: checked_at.clone(),
                    cached: None,
                    error: None,
                },
                None => UpdateStatus {
                    current: current.clone(),
                    latest: None,
                    update_available: false,
                    tag: None,
                    url: None,
                    asset_urls: BTreeMap::new(),
                    notes: None,
                    checked_at: checked_at.clone(),
                    cached: None,
                    error: None,
                },
            };
            let _ = std::fs::create_dir_all(&novidia_home);
            let text = serde_json::to_string_pretty(&status).unwrap_or_default();
            let _ = std::fs::write(&cache_path, format!("{text}\n"));
            status
        }
        Err(error) => UpdateStatus {
            current,
            latest: None,
            update_available: false,
            tag: None,
            url: None,
            asset_urls: BTreeMap::new(),
            notes: None,
            checked_at,
            cached: None,
            error: Some(error),
        },
    }
}

fn looks_like_repo_root(dir: &Path) -> bool {
    dir.join("backend").join("cli.ts").exists() && dir.join("package.json").exists()
}

fn looks_like_rust_root(dir: &Path) -> bool {
    dir.join("backend-rust").join("Cargo.toml").exists() && dir.join("package.json").exists()
}

fn find_extracted_root(extract_dir: &Path) -> Option<PathBuf> {
    // Novo layout (backend/) com fallback para o layout legado (src/).
    let candidates = [extract_dir.to_path_buf()];
    for cand in candidates {
        if looks_like_repo_root(&cand)
            || (cand.join("src").join("cli.ts").exists() && cand.join("package.json").exists())
            || looks_like_rust_root(&cand)
        {
            return Some(cand);
        }
    }
    if let Ok(entries) = std::fs::read_dir(extract_dir) {
        for entry in entries.flatten() {
            if !entry.file_type().map(|t| t.is_dir()).unwrap_or(false) {
                continue;
            }
            let cand = entry.path();
            if looks_like_repo_root(&cand)
                || (cand.join("src").join("cli.ts").exists() && cand.join("package.json").exists())
                || looks_like_rust_root(&cand)
            {
                return Some(cand);
            }
        }
    }
    None
}

fn copy_dir_all(src: &Path, dst: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dst)?;
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        let target = dst.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_dir_all(&entry.path(), &target)?;
        } else {
            std::fs::copy(entry.path(), &target)?;
        }
    }
    Ok(())
}

fn make_temp_dir(prefix: &str) -> std::io::Result<PathBuf> {
    use rand::Rng;
    let base = std::env::var_os("TMPDIR").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/tmp"));
    for _ in 0..100 {
        let suffix: u64 = rand::rng().random();
        let dir = base.join(format!("{prefix}{suffix}"));
        if std::fs::create_dir(&dir).is_ok() {
            return Ok(dir);
        }
    }
    Err(std::io::Error::new(std::io::ErrorKind::AlreadyExists, "sem diretorio temporario livre"))
}

pub struct ApplyOptions<'a> {
    pub tag: &'a str,
    pub repo: Option<&'a str>,
    pub backend_dir: Option<&'a str>,
    pub novidia_home: Option<&'a str>,
    pub current_version: Option<&'a str>,
    pub token: Option<&'a str>,
    pub now_ms: Option<i64>,
}

pub async fn apply_backend_update<F: FetchLike, S: SpawnLike>(
    fetch_impl: &F,
    spawn_impl: &S,
    options: &ApplyOptions<'_>,
    env: &std::collections::HashMap<String, String>,
) -> ApplyUpdateResult {
    let tag = options.tag.trim().to_string();
    let target_version = tag.strip_prefix('v').unwrap_or(&tag).to_string();
    let backend_dir = resolve_backend_dir(options.backend_dir, env);
    let from = options
        .current_version
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| read_current_version(&backend_dir, env));
    let fail = |error: String| ApplyUpdateResult {
        ok: false,
        from: from.clone(),
        to: target_version.clone(),
        restart_required: false,
        error: Some(error),
    };

    if !is_valid_release_tag(&tag) {
        return fail(format!("Tag inválida: {tag}. Esperado formato v0.MINOR.PATCH."));
    }
    if backend_dir.join(".git").exists() {
        return fail("Auto-update recusado: executando a partir de um checkout git (.git detectado).".to_string());
    }

    let repo = options.repo.map(|s| s.trim()).filter(|s| !s.is_empty()).unwrap_or(DEFAULT_GITHUB_REPO);
    let token = options
        .token
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .or_else(|| env.get("GITHUB_TOKEN").map(|s| s.trim().to_string()).filter(|s| !s.is_empty()));
    let now_ms = options.now_ms.unwrap_or_else(|| chrono::Utc::now().timestamp_millis());

    let parent_dir = backend_dir.parent().map(|p| p.to_path_buf()).unwrap_or_else(|| PathBuf::from("."));
    let _ = std::fs::create_dir_all(&parent_dir);
    let temp_work_dir = match make_temp_dir("novidia-update-") {
        Ok(d) => d,
        Err(e) => return fail(e.to_string()),
    };
    let staging_dir = PathBuf::from(format!("{}.staging.{}", backend_dir.display(), now_ms));
    let backup_dir = PathBuf::from(format!("{}.backup.{}", backend_dir.display(), now_ms));

    let result: Result<(), String> = (async {
        let tarball_url = format!("https://github.com/{repo}/archive/refs/tags/{tag}.tar.gz");
        let mut headers = vec![("User-Agent".to_string(), "novidia-updater".to_string())];
        if let Some(t) = &token {
            headers.push(("Authorization".to_string(), format!("Bearer {t}")));
        }
        let (status, bytes) = fetch_impl.get(&tarball_url, &headers).await.map_err(|e| e)?;
        if !(200..300).contains(&status) {
            return Err(format!("Falha ao baixar tarball ({status}) de {tarball_url}"));
        }
        let tarball_path = temp_work_dir.join(format!("{tag}.tar.gz"));
        std::fs::write(&tarball_path, &bytes).map_err(|e| e.to_string())?;

        let extract_dir = temp_work_dir.join("extracted");
        std::fs::create_dir_all(&extract_dir).map_err(|e| e.to_string())?;
        let tar_res = spawn_impl.spawn(&["tar", "-xzf", tarball_path.to_str().unwrap_or(""), "-C", extract_dir.to_str().unwrap_or("")], &temp_work_dir, &[]);
        if tar_res.exit_code != 0 {
            return Err(format!("Falha ao extrair tarball: {}", if !tar_res.stderr.is_empty() { tar_res.stderr } else { tar_res.stdout }));
        }
        let extracted_root = find_extracted_root(&extract_dir)
            .ok_or_else(|| "Tarball inválido: src/cli.ts ou package.json ausente.".to_string())?;

        copy_dir_all(&extracted_root, &staging_dir).map_err(|e| e.to_string())?;

        let env_pairs: Vec<(String, String)> = Vec::new();
        let mut install_res = spawn_impl.spawn(&["bun", "install", "--frozen-lockfile"], &staging_dir, &env_pairs);
        if install_res.exit_code != 0 {
            install_res = spawn_impl.spawn(&["bun", "install"], &staging_dir, &env_pairs);
            if install_res.exit_code != 0 {
                return Err(format!("Falha no bun install: {}", if !install_res.stderr.is_empty() { install_res.stderr } else { install_res.stdout }));
            }
        }
        let build_res = spawn_impl.spawn(&["bun", "run", "dashboard:build"], &staging_dir, &env_pairs);
        if build_res.exit_code != 0 {
            return Err(format!("Falha no dashboard:build: {}", if !build_res.stderr.is_empty() { build_res.stderr } else { build_res.stdout }));
        }

        let playground_dir = backend_dir.join(".playground");
        if playground_dir.exists() {
            copy_dir_all(&playground_dir, &staging_dir.join(".playground")).map_err(|e| e.to_string())?;
        }

        let version_payload = serde_json::json!({
            "version": target_version, "tag": tag, "updatedAt": iso_from_ms(now_ms)
        });
        std::fs::write(
            staging_dir.join("version.json"),
            format!("{}\n", serde_json::to_string_pretty(&version_payload).unwrap_or_default()),
        )
        .map_err(|e| e.to_string())?;

        let had_backend_dir = backend_dir.exists();
        if had_backend_dir {
            std::fs::rename(&backend_dir, &backup_dir).map_err(|e| e.to_string())?;
        }
        if let Err(e) = std::fs::rename(&staging_dir, &backend_dir) {
            if had_backend_dir && backup_dir.exists() && !backend_dir.exists() {
                let _ = std::fs::rename(&backup_dir, &backend_dir);
            }
            return Err(e.to_string());
        }
        if had_backend_dir && backup_dir.exists() {
            let _ = std::fs::remove_dir_all(&backup_dir);
        }
        Ok(())
    })
    .await;

    match result {
        Ok(()) => {
            let _ = std::fs::remove_dir_all(&temp_work_dir);
            ApplyUpdateResult { ok: true, from, to: target_version, restart_required: true, error: None }
        }
        Err(error) => {
            let _ = std::fs::remove_dir_all(&staging_dir);
            let _ = std::fs::remove_dir_all(&temp_work_dir);
            ApplyUpdateResult { ok: false, from, to: target_version, restart_required: false, error: Some(error) }
        }
    }
}
