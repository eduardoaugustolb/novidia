use std::fs;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use serde::Deserialize;

pub const DEFAULT_GITHUB_REPO: &str = "eduardoaugustolb/nvidia-playground";

pub fn current_version() -> &'static str {
    option_env!("NOVIDIA_VERSION").unwrap_or(env!("CARGO_PKG_VERSION"))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UpdateStatus {
    pub current: String,
    pub latest: String,
    pub update_available: bool,
    pub tag: String,
    pub url: String,
    pub appimage_url: Option<String>,
    pub sha256_url: Option<String>,
    pub notes: String,
}

#[derive(Deserialize)]
struct GitHubRelease {
    tag_name: String,
    html_url: String,
    #[serde(default)]
    body: String,
    #[serde(default)]
    assets: Vec<GitHubAsset>,
}

#[derive(Deserialize)]
struct GitHubAsset {
    name: String,
    browser_download_url: String,
}

/// Verifica se a tag segue o padrão `^v0\.\d+\.\d+$`.
pub fn is_valid_release_tag(tag: &str) -> bool {
    let Some(rest) = tag.strip_prefix("v0.") else {
        return false;
    };
    let mut parts = rest.split('.');
    let Some(minor) = parts.next() else {
        return false;
    };
    let Some(patch) = parts.next() else {
        return false;
    };
    if parts.next().is_some() {
        return false;
    }
    !minor.is_empty()
        && minor.chars().all(|c| c.is_ascii_digit())
        && !patch.is_empty()
        && patch.chars().all(|c| c.is_ascii_digit())
}

/// Compara duas versões semver `X.Y.Z` (com ou sem prefixo `v`).
/// Retorna `true` se `latest` for estritamente maior que `current`.
pub fn is_newer_version(current: &str, latest: &str) -> bool {
    let parse = |raw: &str| -> Option<(u64, u64, u64)> {
        let trimmed = raw.trim().trim_start_matches('v');
        let core = trimmed.split(['-', '+']).next().unwrap_or(trimmed);
        let mut parts = core.split('.');
        let major = parts.next()?.parse::<u64>().ok()?;
        let minor = parts.next()?.parse::<u64>().ok()?;
        let patch = parts.next()?.parse::<u64>().ok()?;
        if parts.next().is_some() {
            return None;
        }
        Some((major, minor, patch))
    };
    match (parse(current), parse(latest)) {
        (Some(cur), Some(lat)) => lat > cur,
        _ => false,
    }
}

pub fn check_desktop_update(repo: &str) -> Result<UpdateStatus, String> {
    let current = current_version().to_string();
    let url = format!("https://api.github.com/repos/{repo}/releases/latest");
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(12))
        .user_agent("novidia-app-updater")
        .build()
        .map_err(|e| format!("falha ao inicializar cliente HTTP: {e}"))?;

    let resp = client
        .get(&url)
        .header("Accept", "application/vnd.github+json")
        .send()
        .map_err(|e| format!("falha ao consultar GitHub Releases: {e}"))?;

    if !resp.status().is_success() {
        return Err(format!("GitHub API retornou status {}", resp.status()));
    }

    let release: GitHubRelease = resp
        .json()
        .map_err(|e| format!("falha ao interpretar resposta do GitHub: {e}"))?;

    if !is_valid_release_tag(&release.tag_name) {
        return Ok(UpdateStatus {
            current: current.clone(),
            latest: current,
            update_available: false,
            tag: release.tag_name,
            url: release.html_url,
            appimage_url: None,
            sha256_url: None,
            notes: release.body,
        });
    }

    let latest = release.tag_name.trim_start_matches('v').to_string();
    let update_available = is_newer_version(&current, &latest);

    let appimage_url = release
        .assets
        .iter()
        .find(|a| a.name == "novidia-app-x86_64.AppImage")
        .map(|a| a.browser_download_url.clone());

    let sha256_url = release
        .assets
        .iter()
        .find(|a| a.name == "novidia-app-x86_64.AppImage.sha256")
        .map(|a| a.browser_download_url.clone());

    Ok(UpdateStatus {
        current,
        latest,
        update_available,
        tag: release.tag_name,
        url: release.html_url,
        appimage_url,
        sha256_url,
        notes: release.body,
    })
}

pub fn apply_desktop_update(status: &UpdateStatus) -> Result<(), String> {
    let appimage_os = std::env::var_os("APPIMAGE").ok_or_else(|| {
        "Atualização automática disponível apenas para instalação via AppImage; use git pull / cargo build."
            .to_string()
    })?;
    let appimage_path = PathBuf::from(appimage_os);
    if appimage_path.as_os_str().is_empty() {
        return Err(
            "Atualização automática disponível apenas para instalação via AppImage; use git pull / cargo build."
                .to_string(),
        );
    }

    let appimage_url = status
        .appimage_url
        .as_deref()
        .ok_or_else(|| "Asset novidia-app-x86_64.AppImage não encontrado na release.".to_string())?;
    let sha256_url = status.sha256_url.as_deref().ok_or_else(|| {
        "Asset novidia-app-x86_64.AppImage.sha256 não encontrado na release.".to_string()
    })?;

    let parent = appimage_path
        .parent()
        .ok_or_else(|| "Caminho APPIMAGE inválido (sem diretório pai).".to_string())?;
    let tmp_appimage = parent.join(format!(
        ".{}.tmp",
        appimage_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("novidia-app.AppImage")
    ));
    let tmp_sha = parent.join(".novidia-app-update.sha256.tmp");
    let bak_appimage = parent.join(format!(
        "{}.bak",
        appimage_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("novidia-app.AppImage")
    ));

    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(120))
        .user_agent("novidia-app-updater")
        .build()
        .map_err(|e| format!("falha ao inicializar cliente HTTP: {e}"))?;

    download_to_file(&client, appimage_url, &tmp_appimage)?;
    download_to_file(&client, sha256_url, &tmp_sha)?;

    verify_sha256(&tmp_appimage, &tmp_sha)?;
    let _ = fs::remove_file(&tmp_sha);

    let mut perms = fs::metadata(&tmp_appimage)
        .map_err(|e| format!("falha ao ler permissões do AppImage baixado: {e}"))?
        .permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&tmp_appimage, perms)
        .map_err(|e| format!("falha ao aplicar chmod +x no AppImage: {e}"))?;

    if appimage_path.exists() {
        fs::rename(&appimage_path, &bak_appimage)
            .map_err(|e| format!("falha ao criar backup do AppImage atual: {e}"))?;
    }

    if let Err(err) = fs::rename(&tmp_appimage, &appimage_path) {
        if bak_appimage.exists() {
            let _ = fs::rename(&bak_appimage, &appimage_path);
        }
        let _ = fs::remove_file(&tmp_appimage);
        return Err(format!("falha ao substituir AppImage: {err}"));
    }

    let _ = fs::remove_file(&bak_appimage);
    Ok(())
}

fn download_to_file(
    client: &reqwest::blocking::Client,
    url: &str,
    dest: &Path,
) -> Result<(), String> {
    let resp = client
        .get(url)
        .send()
        .map_err(|e| format!("falha ao baixar {url}: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("download de {url} falhou ({})", resp.status()));
    }
    let bytes = resp
        .bytes()
        .map_err(|e| format!("falha ao ler corpo de {url}: {e}"))?;
    let mut file =
        fs::File::create(dest).map_err(|e| format!("falha ao criar {}: {e}", dest.display()))?;
    file.write_all(&bytes)
        .map_err(|e| format!("falha ao gravar {}: {e}", dest.display()))?;
    file.sync_all()
        .map_err(|e| format!("falha ao sincronizar {}: {e}", dest.display()))?;
    Ok(())
}

fn verify_sha256(file_path: &Path, sha_path: &Path) -> Result<(), String> {
    let expected_raw = fs::read_to_string(sha_path)
        .map_err(|e| format!("falha ao ler arquivo sha256: {e}"))?;
    let expected_hash = expected_raw
        .split_whitespace()
        .next()
        .ok_or_else(|| "arquivo .sha256 vazio ou inválido".to_string())?
        .to_ascii_lowercase();

    let output = Command::new("sha256sum")
        .arg(file_path)
        .output()
        .map_err(|e| format!("falha ao executar sha256sum: {e}"))?;
    if !output.status.success() {
        return Err(format!(
            "sha256sum falhou: {}",
            String::from_utf8_lossy(&output.stderr)
        ));
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    let actual_hash = stdout
        .split_whitespace()
        .next()
        .ok_or_else(|| "saída inválida de sha256sum".to_string())?
        .to_ascii_lowercase();

    if actual_hash != expected_hash {
        let _ = fs::remove_file(file_path);
        return Err(format!(
            "checksum SHA-256 inválido (esperado {expected_hash}, obtido {actual_hash})"
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn semver_comparison_works() {
        assert!(is_newer_version("0.1.0", "0.1.1"));
        assert!(is_newer_version("v0.1.0", "v0.2.0"));
        assert!(is_newer_version("0.1.9", "0.1.10"));
        assert!(!is_newer_version("0.1.1", "0.1.1"));
        assert!(!is_newer_version("0.2.0", "0.1.9"));
        assert!(!is_newer_version("0.1.0", "invalid"));
    }

    #[test]
    fn tag_filter_matches_only_v0_x_y() {
        assert!(is_valid_release_tag("v0.1.0"));
        assert!(is_valid_release_tag("v0.12.34"));
        assert!(!is_valid_release_tag("v1.0.0"));
        assert!(!is_valid_release_tag("0.1.0"));
        assert!(!is_valid_release_tag("v0.1.0-beta.1"));
        assert!(!is_valid_release_tag("v0.1"));
        assert!(!is_valid_release_tag("nightly"));
    }

    #[test]
    fn non_appimage_guard_returns_clear_error() {
        // SAFETY: teste unitário isolado sem concorrência nesta variável.
        unsafe {
            std::env::remove_var("APPIMAGE");
        }
        let status = UpdateStatus {
            current: "0.1.0".to_string(),
            latest: "0.1.1".to_string(),
            update_available: true,
            tag: "v0.1.1".to_string(),
            url: "https://example.com".to_string(),
            appimage_url: Some("https://example.com/app.AppImage".to_string()),
            sha256_url: Some("https://example.com/app.AppImage.sha256".to_string()),
            notes: String::new(),
        };
        let err = apply_desktop_update(&status).expect_err("deveria falhar sem APPIMAGE");
        assert!(
            err.contains("AppImage"),
            "mensagem inesperada: {err}"
        );
    }
}
