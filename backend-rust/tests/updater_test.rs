use novidia_backend_rust::updater::*;
use std::collections::HashMap;
use std::sync::Mutex;

struct FakeFetch {
    status: i64,
    body: Vec<u8>,
    seen_auth: Mutex<Option<String>>,
    seen_url: Mutex<Option<String>>,
}

#[async_trait::async_trait]
impl FetchLike for FakeFetch {
    async fn get(&self, url: &str, headers: &[(String, String)]) -> Result<(i64, Vec<u8>), String> {
        *self.seen_url.lock().unwrap() = Some(url.to_string());
        *self.seen_auth.lock().unwrap() = headers
            .iter()
            .find(|(k, _)| k == "Authorization")
            .map(|(_, v)| v.clone());
        Ok((self.status, self.body.clone()))
    }
}

fn env(pairs: &[(&str, &str)]) -> HashMap<String, String> {
    pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
}

#[test]
fn parse_e_compara_versoes() {
    assert_eq!(parse_version("v0.3.1"), Some(SemverParts { major: 0, minor: 3, patch: 1 }));
    assert_eq!(parse_version("0.3.1-beta.2"), Some(SemverParts { major: 0, minor: 3, patch: 1 }));
    assert_eq!(parse_version("invalid"), None);
    assert_eq!(compare_versions("0.1.0", "0.2.0"), -1);
    assert_eq!(compare_versions("0.2.0", "0.2.0-rc.1"), 0);
    assert_eq!(compare_versions("0.3.1", "0.3.0"), 1);
}

#[test]
fn tags_validas_so_v0() {
    assert!(is_valid_release_tag("v0.1.0"));
    assert!(is_valid_release_tag("v0.12.34"));
    assert!(!is_valid_release_tag("v1.0.0"));
    assert!(!is_valid_release_tag("0.1.0"));
    assert!(!is_valid_release_tag("v0.1.0-beta.1"));
}

#[tokio::test]
async fn fetch_honra_token_e_filtra_tag_invalida() {
    let body = serde_json::json!({
        "tag_name": "v0.3.1",
        "html_url": "https://example.com/release",
        "body": "notas",
        "published_at": "2026-01-01T00:00:00Z",
        "assets": [{"name": "novidia-app-x86_64.AppImage", "browser_download_url": "https://example.com/app"}]
    })
    .to_string()
    .into_bytes();
    let fetch = FakeFetch { status: 200, body, seen_auth: Mutex::new(None), seen_url: Mutex::new(None) };
    let release = fetch_latest_release(
        &fetch,
        &FetchOptions { repo: None, token: Some("test-token"), timeout_ms: 10_000 },
        &env(&[]),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(fetch.seen_auth.lock().unwrap().as_deref(), Some("Bearer test-token"));
    assert_eq!(release.tag, "v0.3.1");
    assert_eq!(release.version, "0.3.1");
    assert_eq!(release.asset_urls["novidia-app-x86_64.AppImage"], "https://example.com/app");
    assert_eq!(release.tarball_url, "https://github.com/eduardoaugustolb/novidia/archive/refs/tags/v0.3.1.tar.gz");

    let bad = FakeFetch {
        status: 200,
        body: serde_json::json!({"tag_name": "v1.0.0"}).to_string().into_bytes(),
        seen_auth: Mutex::new(None),
        seen_url: Mutex::new(None),
    };
    let ignored = fetch_latest_release(&bad, &FetchOptions { repo: None, token: None, timeout_ms: 10_000 }, &env(&[]))
        .await
        .unwrap();
    assert!(ignored.is_none());

    let not_found = FakeFetch { status: 404, body: vec![], seen_auth: Mutex::new(None), seen_url: Mutex::new(None) };
    let err = fetch_latest_release(&not_found, &FetchOptions { repo: None, token: None, timeout_ms: 10_000 }, &env(&[]))
        .await
        .unwrap_err();
    assert_eq!(err, "GitHub API returned 404");
}

#[tokio::test]
async fn check_usa_cache_por_6h() {
    let dir = std::env::temp_dir().join(format!("novidia-update-rs-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let body = serde_json::json!({"tag_name": "v0.2.1", "html_url": "https://x", "body": "", "assets": []})
        .to_string()
        .into_bytes();
    let fetch = FakeFetch { status: 200, body, seen_auth: Mutex::new(None), seen_url: Mutex::new(None) };
    let home = dir.to_string_lossy().into_owned();
    let now = 1_767_225_600_000i64; // 2026-01-01T00:00:00Z
    let opts = CheckOptions {
        repo: None,
        force: false,
        novidia_home: Some(&home),
        current_version: Some("0.1.0"),
        token: None,
        now_ms: Some(now),
    };
    let first = check_for_update(&fetch, &opts, &env(&[])).await;
    assert!(first.update_available);
    assert_eq!(first.latest.as_deref(), Some("0.2.1"));
    assert_eq!(first.cached, None);
    let opts2 = CheckOptions { now_ms: Some(now + 3_600_000), ..opts };
    // force=false em opts2 compartilha campos refs; reconstruir:
    let opts2 = CheckOptions {
        repo: None,
        force: false,
        novidia_home: Some(&home),
        current_version: Some("0.1.0"),
        token: None,
        now_ms: Some(now + 3_600_000),
    };
    let _ = opts2.now_ms;
    let second = check_for_update(&fetch, &opts2, &env(&[])).await;
    assert_eq!(second.cached, Some(true));
    assert!(second.update_available);
    // cache expirado: busca de novo (fetch 404 aqui -> error, latest null)
    let not_found = FakeFetch { status: 404, body: vec![], seen_auth: Mutex::new(None), seen_url: Mutex::new(None) };
    let opts3 = CheckOptions {
        repo: None,
        force: false,
        novidia_home: Some(&home),
        current_version: Some("0.1.0"),
        token: None,
        now_ms: Some(now + UPDATE_CACHE_TTL_MS + 1),
    };
    let third = check_for_update(&not_found, &opts3, &env(&[])).await;
    assert_eq!(third.error.as_deref(), Some("GitHub API returned 404"));
    let _ = std::fs::remove_dir_all(&dir);
}

struct NoSpawn;
impl SpawnLike for NoSpawn {
    fn spawn(&self, _cmd: &[&str], _cwd: &std::path::Path, _env: &[(String, String)]) -> SpawnResult {
        SpawnResult { exit_code: 0, stdout: String::new(), stderr: String::new() }
    }
}

#[tokio::test]
async fn apply_recusa_tag_invalida_e_checkout_git() {
    let fetch = FakeFetch { status: 200, body: vec![], seen_auth: Mutex::new(None), seen_url: Mutex::new(None) };
    let bad = apply_backend_update(
        &fetch,
        &NoSpawn,
        &ApplyOptions { tag: "v1.0.0", repo: None, backend_dir: Some("/tmp/qualquer"), novidia_home: None, current_version: Some("0.1.0"), token: None, now_ms: None },
        &env(&[]),
    )
    .await;
    assert!(!bad.ok);
    assert_eq!(bad.error.as_deref(), Some("Tag inválida: v1.0.0. Esperado formato v0.MINOR.PATCH."));

    let dir = std::env::temp_dir().join(format!("novidia-apply-rs-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join(".git")).unwrap();
    std::fs::write(dir.join("package.json"), r#"{"version":"0.1.0"}"#).unwrap();
    let refused = apply_backend_update(
        &fetch,
        &NoSpawn,
        &ApplyOptions {
            tag: "v0.2.0",
            repo: None,
            backend_dir: Some(dir.to_str().unwrap()),
            novidia_home: None,
            current_version: None,
            token: None,
            now_ms: None,
        },
        &env(&[]),
    )
    .await;
    assert!(!refused.ok);
    assert_eq!(refused.error.as_deref(), Some("Auto-update recusado: executando a partir de um checkout git (.git detectado)."));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn versao_atual_le_arquivos_e_env() {
    let dir = std::env::temp_dir().join(format!("novidia-ver-rs-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    assert_eq!(read_current_version(&dir, &env(&[])), "0.1.0");
    std::fs::write(dir.join("version.json"), r#"{"version":" 0.9.9 "}"#).unwrap();
    assert_eq!(read_current_version(&dir, &env(&[])), "0.9.9");
    std::fs::write(dir.join("package.json"), r#"{"version":"0.2.0"}"#).unwrap();
    assert_eq!(read_current_version(&dir, &env(&[("NOVIDIA_VERSION", "3.0.0")])), "0.2.0");
    let _ = std::fs::remove_dir_all(&dir);
}
