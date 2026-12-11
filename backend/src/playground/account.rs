//! Identidade persistida da conta — port de `backend/playground/account.ts`.

use serde::{Deserialize, Serialize};
use std::io;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Deserialize)]
pub struct StoredCookie {
    pub name: String,
    #[serde(default)]
    pub value: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct StoredLocalStorageEntry {
    pub name: String,
    #[serde(default)]
    pub value: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct StoredOrigin {
    pub origin: String,
    #[serde(rename = "localStorage", default)]
    pub local_storage: Vec<StoredLocalStorageEntry>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct StoredStorageState {
    #[serde(default)]
    pub cookies: Vec<StoredCookie>,
    #[serde(default)]
    pub origins: Vec<StoredOrigin>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum IdentitySource {
    Cookie,
    Storage,
    Manual,
}

impl IdentitySource {
    pub fn as_str(&self) -> &'static str {
        match self {
            IdentitySource::Cookie => "cookie",
            IdentitySource::Storage => "storage",
            IdentitySource::Manual => "manual",
        }
    }
    pub fn from_str(s: &str) -> Option<IdentitySource> {
        match s {
            "cookie" => Some(IdentitySource::Cookie),
            "storage" => Some(IdentitySource::Storage),
            "manual" => Some(IdentitySource::Manual),
            _ => None,
        }
    }
}

/// Email exibido na aba Perfis. Nunca é usado como credencial.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct AccountIdentity {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
    /// Organização/ID NGC retornado pelo Playground.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub org: Option<String>,
    pub source: IdentitySource,
    #[serde(rename = "updatedAt")]
    pub updated_at: String,
}

const EMAIL_PATTERN_HINT: &str = r#"[\w.+-]+@[\w-]+(?:\.[\w-]+)+"#;

pub fn email_in(value: &str) -> Option<String> {
    // /[\w.+-]+@[\w-]+(?:\.[\w-]+)+/i — \w = [A-Za-z0-9_]
    let bytes = value.as_bytes();
    let is_word = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
    let mut i = 0;
    while i < bytes.len() {
        let start = i;
        while i < bytes.len() && (is_word(bytes[i]) || bytes[i] == b'.' || bytes[i] == b'+' || bytes[i] == b'-') {
            i += 1;
        }
        if i > start && i < bytes.len() && bytes[i] == b'@' {
            let at = i;
            i += 1;
            let mut groups = 0;
            let mut valid = true;
            loop {
                // -? [\w-]+
                let gstart = i;
                // o hífen inicial faz parte de [\w-]
                while i < bytes.len() && (is_word(bytes[i]) || bytes[i] == b'-') {
                    i += 1;
                }
                if i == gstart {
                    valid = false;
                    break;
                }
                groups += 1;
                if i < bytes.len() && bytes[i] == b'.' {
                    // peek: precisa de [\w-]+ depois do ponto
                    let mut j = i + 1;
                    let ds = j;
                    while j < bytes.len() && (is_word(bytes[j]) || bytes[j] == b'-') {
                        j += 1;
                    }
                    if j > ds {
                        i += 1;
                        continue;
                    }
                }
                break;
            }
            let _ = at;
            if valid && groups >= 2 {
                // precisa de pelo menos um ponto: [\w-]+(\.[\w-]+)+
                let text = &value[start..i];
                if text.split('@').nth(1).map(|d| d.contains('.')).unwrap_or(false) {
                    return Some(text.to_string());
                }
            }
            // continua procurando após o '@'
            continue;
        }
        if i == start {
            i += 1;
        }
    }
    None
}

pub fn has_email_pattern(value: &str) -> bool {
    email_in(value).is_some()
}

/** `__ngc_ui` é um JSON em base64 com `{ name: "email", orgName: "..." }`. */
fn decode_ngc_ui(value: &str) -> Option<(String, String)> {
    use base64::Engine;
    let bytes = base64::engine::general_purpose::STANDARD.decode(value).ok()?;
    let text = String::from_utf8(bytes).ok()?;
    let parsed: serde_json::Value = serde_json::from_str(&text).ok()?;
    let name = parsed.get("name").and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
    let org = parsed.get("orgName").and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
    Some((name, org))
}

/**
 * Deriva a identidade visível da conta a partir do estado persistido.
 *
 * Fontes, em ordem de confiança: cookie `__ngc_ui`; localStorage
 * `build.nvidia.com`; qualquer cookie/localStorage com email.
 *
 * `now_iso` é o carimbo injetado pelo chamador (`new Date().toISOString()`
 * no TS), para os testes serem determinísticos.
 */
pub fn extract_account_identity(state: Option<&StoredStorageState>, now_iso: &str) -> Option<AccountIdentity> {
    let state = state?;
    let ui = state.cookies.iter().find(|c| c.name == "__ngc_ui");
    if let Some(ui) = ui {
        if let Some((name, org)) = decode_ngc_ui(&ui.value) {
            let email = email_in(&name).or_else(|| {
                if name.contains('@') {
                    Some(name.clone())
                } else {
                    None
                }
            });
            if let Some(email) = email {
                return Some(AccountIdentity {
                    email: Some(email),
                    org: if org.is_empty() { None } else { Some(org) },
                    source: IdentitySource::Cookie,
                    updated_at: now_iso.to_string(),
                });
            }
        }
    }

    for origin in &state.origins {
        let host = match url::Url::parse(&origin.origin) {
            Ok(u) => u.host_str().unwrap_or("").to_string(),
            Err(_) => continue,
        };
        if !(host == "nvidia.com" || host.ends_with(".nvidia.com")) {
            continue;
        }
        for entry in &origin.local_storage {
            if let Some(email) = email_in(&entry.name) {
                return Some(AccountIdentity {
                    email: Some(email),
                    org: None,
                    source: IdentitySource::Storage,
                    updated_at: now_iso.to_string(),
                });
            }
            if let Some(email) = email_in(&entry.value) {
                return Some(AccountIdentity {
                    email: Some(email),
                    org: None,
                    source: IdentitySource::Storage,
                    updated_at: now_iso.to_string(),
                });
            }
        }
    }

    for cookie in &state.cookies {
        if let Some(email) = email_in(&cookie.value) {
            return Some(AccountIdentity {
                email: Some(email),
                org: None,
                source: IdentitySource::Storage,
                updated_at: now_iso.to_string(),
            });
        }
    }
    None
}

pub fn account_identity_path(state_dir: &Path) -> PathBuf {
    state_dir.join("account.json")
}

pub fn account_login_flow_path(state_dir: &Path) -> PathBuf {
    state_dir.join("login-flow.json")
}

pub fn account_state_dir_for(root: &Path, account: &str) -> PathBuf {
    if account == "default" {
        root.to_path_buf()
    } else {
        root.join("accounts").join(account)
    }
}

pub fn parent_account_dir(storage_state_path: &Path) -> PathBuf {
    storage_state_path.parent().map(|p| p.to_path_buf()).unwrap_or_default()
}

#[derive(Serialize)]
struct AccountIdentityFile<'a> {
    version: i64,
    source: &'a str,
    #[serde(rename = "updatedAt")]
    updated_at: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    email: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    org: Option<&'a str>,
}

pub fn now_iso() -> String {
    chrono::Utc::now()
        .format("%Y-%m-%dT%H:%M:%S%.3fZ")
        .to_string()
}

/// Lê a identidade persistida; se ainda não existir, deriva de `storage-state.json`.
pub fn read_account_identity(state_dir: &Path, now_iso_value: &str) -> io::Result<Option<AccountIdentity>> {
    if let Ok(raw) = std::fs::read_to_string(account_identity_path(state_dir)) {
        if let Ok(parsed) = serde_json::from_str::<serde_json::Value>(&raw) {
            let email = parsed.get("email").and_then(|v| v.as_str()).unwrap_or("");
            if !email.is_empty() && has_email_pattern(email) {
                let org = parsed.get("org").and_then(|v| v.as_str()).filter(|s| !s.is_empty());
                return Ok(Some(AccountIdentity {
                    email: Some(email.to_string()),
                    org: org.map(|s| s.to_string()),
                    source: IdentitySource::Manual,
                    updated_at: parsed
                        .get("updatedAt")
                        .and_then(|v| v.as_str())
                        .unwrap_or(now_iso_value)
                        .to_string(),
                }));
            }
        }
    }
    Ok(extract_stored_identity(state_dir, now_iso_value))
}

fn extract_stored_identity(state_dir: &Path, now_iso_value: &str) -> Option<AccountIdentity> {
    let raw = std::fs::read_to_string(state_dir.join("storage-state.json")).ok()?;
    let state: StoredStorageState = serde_json::from_str(&raw).ok()?;
    extract_account_identity(Some(&state), now_iso_value)
}

/** Persiste a identidade de forma atômica em `account.json` (modo 0600). */
pub fn write_account_identity(state_dir: &Path, identity: &AccountIdentity) -> io::Result<()> {
    create_dir_7000(state_dir)?;
    let target = account_identity_path(state_dir);
    let payload = AccountIdentityFile {
        version: 1,
        source: identity.source.as_str(),
        updated_at: &identity.updated_at,
        email: identity.email.as_deref(),
        org: identity.org.as_deref(),
    };
    let text = serde_json::to_string_pretty(&payload).unwrap_or_default();
    // TS usa `${target}.${pid}.${Date.now()}.tmp` (o .tmp é a extensão final).
    let tmp = {
        let base = target.to_string_lossy().into_owned();
        PathBuf::from(format!("{base}.{}.{}.tmp", std::process::id(), chrono::Utc::now().timestamp_millis()))
    };
    let write = (|| {
        write_file_600(&tmp, &text)?;
        std::fs::rename(&tmp, &target)
    })();
    if write.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    write
}

fn create_dir_7000(dir: &Path) -> io::Result<()> {
    std::fs::create_dir_all(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
    }
    Ok(())
}

fn write_file_600(path: &Path, text: &str) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(path)?;
        file.write_all(text.as_bytes())
    }
    #[cfg(not(unix))]
    {
        std::fs::write(path, text)
    }
}

/// Captura a identidade do estado salvo e persiste. Devolve `null` se não houver email.
pub fn capture_account_identity(state_dir: &Path, now_iso_value: &str) -> io::Result<Option<AccountIdentity>> {
    let identity = extract_stored_identity(state_dir, now_iso_value);
    let Some(identity) = identity.filter(|i| i.email.is_some()) else {
        return Ok(None);
    };
    write_account_identity(state_dir, &identity)?;
    Ok(Some(identity))
}

#[allow(dead_code)]
const _HINT: &str = EMAIL_PATTERN_HINT;
