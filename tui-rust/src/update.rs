//! Port de `tui/src/update.ts`.
//!
//! Backend: endpoints idênticos. GitHub: check idêntico; o apply do TS copia
//! a árvore-fonte TS — o equivalente Rust baixa o tarball da release,
//! compila `tui-rust` em release e substitui o executável atual.

use serde_json::Value;
use std::path::{Path, PathBuf};
use std::time::Duration;

pub const DEFAULT_GITHUB_REPO: &str = "eduardoaugustolb/novidia";

#[derive(Debug, Clone, Default)]
pub struct CliUpdateStatus {
    pub current: String,
    pub latest: Option<String>,
    pub update_available: bool,
    pub tag: Option<String>,
    pub url: Option<String>,
    pub error: Option<String>,
}

#[derive(Debug, Clone)]
pub struct BackendUpdateStatus {
    pub update_available: bool,
    pub current: Option<String>,
    pub latest: Option<String>,
    pub tag: Option<String>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct BackendApplyResult {
    pub ok: bool,
    pub from: Option<String>,
    pub to: Option<String>,
    pub restart_required: bool,
    pub error: Option<String>,
}

#[derive(Debug, Clone)]
pub struct CliApplyResult {
    pub ok: bool,
    pub from: String,
    pub to: String,
    pub error: Option<String>,
}

pub fn valid_tag(tag: &str) -> bool {
    // ^v0\.\d+\.\d+$
    let Some(rest) = tag.strip_prefix("v0.") else {
        return false;
    };
    let parts: Vec<&str> = rest.split('.').collect();
    parts.len() == 2
        && parts
            .iter()
            .all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()))
}

pub fn parse_version(v: &str) -> Option<(u64, u64, u64)> {
    let stripped = v.trim().strip_prefix('v').unwrap_or(v.trim());
    let core = stripped.split(['-', '+']).next().unwrap_or(stripped);
    let parts: Vec<&str> = core.split('.').collect();
    if parts.len() != 3 {
        return None;
    }
    Some((
        parts[0].parse().ok()?,
        parts[1].parse().ok()?,
        parts[2].parse().ok()?,
    ))
}

pub fn compare_versions(a: &str, b: &str) -> i32 {
    match (parse_version(a), parse_version(b)) {
        (Some(x), Some(y)) => {
            if x < y {
                -1
            } else if x > y {
                1
            } else {
                0
            }
        }
        _ => 0,
    }
}

fn github_token() -> Option<String> {
    std::env::var("GITHUB_TOKEN")
        .ok()
        .filter(|s| !s.trim().is_empty())
}

pub fn check_cli_update(current_version: &str, repo: Option<&str>) -> CliUpdateStatus {
    let repo = repo.unwrap_or(DEFAULT_GITHUB_REPO);
    let mut status = CliUpdateStatus {
        current: current_version.to_string(),
        ..Default::default()
    };
    let agent = crate::backend_client_test_agent(Duration::from_secs(10));
    let url = format!("https://api.github.com/repos/{}/releases/latest", repo);
    let mut req = agent
        .get(&url)
        .header("Accept", "application/vnd.github+json")
        .header("User-Agent", "novidia-cli-updater");
    if let Some(token) = github_token() {
        req = req.header("Authorization", format!("Bearer {}", token));
    }
    match req.call() {
        Ok(mut resp) => {
            let code = resp.status().as_u16();
            if !(200..300).contains(&code) {
                status.error = Some(format!("GitHub API returned {}", code));
                return status;
            }
            let text = resp.body_mut().read_to_string().unwrap_or_default();
            let Ok(value) = serde_json::from_str::<Value>(&text) else {
                status.error = Some("GitHub API returned invalid JSON".to_string());
                return status;
            };
            let tag = value
                .get("tag_name")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_string();
            if !valid_tag(&tag) {
                return status;
            }
            let latest = tag[1..].to_string();
            status.update_available = compare_versions(current_version, &latest) < 0;
            status.latest = Some(latest);
            status.tag = Some(tag.clone());
            status.url = Some(
                value
                    .get("html_url")
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string())
                    .unwrap_or_else(|| format!("https://github.com/{}/releases/tag/{}", repo, tag)),
            );
            status
        }
        Err(e) => {
            status.error = Some(e.to_string());
            status
        }
    }
}

pub fn resolve_cli_dir(override_dir: Option<&Path>) -> PathBuf {
    if let Some(p) = override_dir {
        return p.to_path_buf();
    }
    if let Ok(v) = std::env::var("NOVIDIA_CLI_DIR") {
        if !v.trim().is_empty() {
            return PathBuf::from(v.trim());
        }
    }
    std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|p| p.to_path_buf()))
        .unwrap_or_else(|| PathBuf::from("."))
}

pub fn apply_cli_update(
    tag: &str,
    current_version: &str,
    repo: Option<&str>,
    cli_dir: Option<&Path>,
) -> CliApplyResult {
    let repo = repo.unwrap_or(DEFAULT_GITHUB_REPO);
    let cli_dir = resolve_cli_dir(cli_dir);
    let fail = |error: String| CliApplyResult {
        ok: false,
        from: current_version.to_string(),
        to: tag.to_string(),
        error: Some(error),
    };
    if !valid_tag(tag) {
        return fail(format!("Invalid tag: {}", tag));
    }
    if cli_dir.join(".git").exists() || cli_dir.parent().is_some_and(|p| p.join(".git").exists()) {
        return fail("Refusing to self-update CLI inside a git checkout.".to_string());
    }
    let agent = crate::backend_client_test_agent(Duration::from_secs(60));
    let url = format!(
        "https://github.com/{}/archive/refs/tags/{}.tar.gz",
        repo, tag
    );
    let mut req = agent.get(&url).header("User-Agent", "novidia-cli-updater");
    if let Some(token) = github_token() {
        req = req.header("Authorization", format!("Bearer {}", token));
    }
    let mut resp = match req.call() {
        Ok(r) => r,
        Err(e) => return fail(e.to_string()),
    };
    let code = resp.status().as_u16();
    if !(200..300).contains(&code) {
        return fail(format!("Failed to download tarball ({})", code));
    }
    let bytes = match resp.body_mut().read_to_vec() {
        Ok(b) => b,
        Err(e) => return fail(e.to_string()),
    };

    let tmp_root =
        std::env::temp_dir().join(format!("novidia-cli-update-{}-{}", std::process::id(), {
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_millis())
                .unwrap_or(0)
        }));
    let cleanup = |tmp_root: &Path| {
        let _ = std::fs::remove_dir_all(tmp_root);
    };
    if let Err(e) = std::fs::create_dir_all(&tmp_root) {
        return fail(e.to_string());
    }
    let tarball = tmp_root.join("src.tar.gz");
    if let Err(e) = std::fs::write(&tarball, &bytes) {
        cleanup(&tmp_root);
        return fail(e.to_string());
    }
    let extract_dir = tmp_root.join("extract");
    if let Err(e) = std::fs::create_dir_all(&extract_dir) {
        cleanup(&tmp_root);
        return fail(e.to_string());
    }
    let tar_status = std::process::Command::new("tar")
        .arg("-xzf")
        .arg(&tarball)
        .arg("-C")
        .arg(&extract_dir)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .output();
    let tar_output = match tar_status {
        Ok(o) => o,
        Err(e) => {
            cleanup(&tmp_root);
            return fail(e.to_string());
        }
    };
    if !tar_output.status.success() {
        let stderr = String::from_utf8_lossy(&tar_output.stderr).into_owned();
        let stdout = String::from_utf8_lossy(&tar_output.stdout).into_owned();
        cleanup(&tmp_root);
        return fail(format!(
            "Failed to extract tarball: {}",
            if stderr.is_empty() { stdout } else { stderr }
        ));
    }
    let Some(crate_dir) = find_extracted_crate(&extract_dir) else {
        cleanup(&tmp_root);
        return fail("Invalid archive: tui-rust/Cargo.toml not found.".to_string());
    };
    // Compila release e substitui o executável.
    let manifest = crate_dir.join("Cargo.toml");
    let build = std::process::Command::new("cargo")
        .arg("build")
        .arg("--release")
        .arg("--manifest-path")
        .arg(&manifest)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .output();
    let build_output = match build {
        Ok(o) => o,
        Err(e) => {
            cleanup(&tmp_root);
            return fail(format!("Failed to run cargo: {}", e));
        }
    };
    if !build_output.status.success() {
        let stderr = String::from_utf8_lossy(&build_output.stderr).into_owned();
        cleanup(&tmp_root);
        return fail(format!("Build failed: {}", truncate_tail(&stderr, 4000)));
    }
    let built = crate_dir.join("target/release/novidia-tui-rust");
    let exe = match std::env::current_exe() {
        Ok(e) => e,
        Err(e) => {
            cleanup(&tmp_root);
            return fail(e.to_string());
        }
    };
    let staged = exe.with_extension("new");
    if let Err(e) = std::fs::copy(&built, &staged) {
        cleanup(&tmp_root);
        return fail(e.to_string());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&staged, std::fs::Permissions::from_mode(0o755));
    }
    if let Err(e) = std::fs::rename(&staged, &exe) {
        let _ = std::fs::remove_file(&staged);
        cleanup(&tmp_root);
        return fail(e.to_string());
    }
    let version_body = serde_json::json!({
        "version": tag.trim_start_matches('v'),
        "tag": tag,
        "updatedAt": iso_now(),
    });
    let _ = std::fs::write(
        cli_dir.join("version.json"),
        format!(
            "{}\n",
            serde_json::to_string_pretty(&version_body).unwrap_or_default()
        ),
    );
    cleanup(&tmp_root);
    CliApplyResult {
        ok: true,
        from: current_version.to_string(),
        to: tag.to_string(),
        error: None,
    }
}

fn find_extracted_crate(extract_dir: &Path) -> Option<PathBuf> {
    let is_crate = |dir: &Path| -> bool {
        let manifest = dir.join("Cargo.toml");
        let Ok(text) = std::fs::read_to_string(&manifest) else {
            return false;
        };
        text.contains("novidia-tui-rust") || text.contains("novidia_tui_rust")
    };
    if is_crate(&extract_dir.join("tui-rust")) {
        return Some(extract_dir.join("tui-rust"));
    }
    if is_crate(extract_dir) {
        return Some(extract_dir.to_path_buf());
    }
    if let Ok(entries) = std::fs::read_dir(extract_dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                if is_crate(&path.join("tui-rust")) {
                    return Some(path.join("tui-rust"));
                }
                if is_crate(&path) {
                    return Some(path);
                }
            }
        }
    }
    None
}

fn truncate_tail(s: &str, max: usize) -> String {
    if s.len() <= max {
        return s.to_string();
    }
    s[s.len() - max..].to_string()
}

fn iso_now() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    format_rfc3339(secs)
}

pub fn format_rfc3339(epoch_secs: i64) -> String {
    let days = epoch_secs.div_euclid(86400);
    let tod = epoch_secs.rem_euclid(86400);
    let (y, m, d) = civil_from_days(days);
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z",
        y,
        m,
        d,
        tod / 3600,
        (tod % 3600) / 60,
        tod % 60
    )
}

fn civil_from_days(z_in: i64) -> (i64, u32, u32) {
    let z = z_in + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

// ---------------------------------------------------------------------------
// Backend update endpoints
// ---------------------------------------------------------------------------

pub fn fetch_backend_update_status(backend_url: &str, force: bool) -> Option<BackendUpdateStatus> {
    let clean = crate::backend_client::normalize_base_url(backend_url);
    let path = if force {
        "/api/update/status?force=1"
    } else {
        "/api/update/status"
    };
    let agent = crate::backend_client_test_agent(Duration::from_secs(3));
    let mut resp = agent.get(&format!("{}{}", clean, path)).call().ok()?;
    if !(200..300).contains(&resp.status().as_u16()) {
        return None;
    }
    let text = resp.body_mut().read_to_string().ok()?;
    let value: Value = serde_json::from_str(&text).ok()?;
    Some(BackendUpdateStatus {
        update_available: value
            .get("updateAvailable")
            .and_then(|v| v.as_bool())
            .unwrap_or(false),
        current: value
            .get("current")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string()),
        latest: value
            .get("latest")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string()),
        tag: value
            .get("tag")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string()),
        error: value
            .get("error")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string()),
    })
}

pub fn apply_backend_update_via_api(backend_url: &str, tag: Option<&str>) -> BackendApplyResult {
    let clean = crate::backend_client::normalize_base_url(backend_url);
    let agent = crate::backend_client_test_agent(Duration::from_secs(120));
    let body = match tag {
        Some(t) => serde_json::json!({ "tag": t }),
        None => serde_json::json!({}),
    };
    let req = agent
        .post(&format!("{}/api/update/apply", clean))
        .header("content-type", "application/json");
    match req.send(body.to_string()) {
        Ok(mut resp) => {
            let text = resp.body_mut().read_to_string().unwrap_or_default();
            match serde_json::from_str::<Value>(&text) {
                Ok(value) => BackendApplyResult {
                    ok: value.get("ok").and_then(|v| v.as_bool()).unwrap_or(false),
                    from: value
                        .get("from")
                        .and_then(|v| v.as_str())
                        .map(|s| s.to_string()),
                    to: value
                        .get("to")
                        .or_else(|| value.get("latest"))
                        .and_then(|v| v.as_str())
                        .map(|s| s.to_string()),
                    restart_required: value
                        .get("restartRequired")
                        .or_else(|| value.get("restart_required"))
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false),
                    error: value
                        .get("error")
                        .and_then(|v| v.as_str())
                        .map(|s| s.to_string()),
                },
                Err(e) => BackendApplyResult {
                    ok: false,
                    error: Some(e.to_string()),
                    ..Default::default()
                },
            }
        }
        Err(e) => BackendApplyResult {
            ok: false,
            error: Some(e.to_string()),
            ..Default::default()
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions() {
        assert!(valid_tag("v0.12.45"));
        assert!(!valid_tag("v1.0.0"));
        assert!(!valid_tag("0.12.45"));
        assert_eq!(compare_versions("0.1.0", "0.2.0"), -1);
        assert_eq!(compare_versions("banana", "0.2.0"), 0);
        assert_eq!(parse_version("v0.3.1-beta"), Some((0, 3, 1)));
    }
}
