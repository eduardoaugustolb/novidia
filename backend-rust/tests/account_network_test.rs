use novidia_backend_rust::playground::account::*;
use novidia_backend_rust::playground::network::*;
use serde_json::json;
use std::collections::HashMap;

fn b64(v: &serde_json::Value) -> String {
    use base64::Engine;
    base64::engine::general_purpose::STANDARD.encode(serde_json::to_string(v).unwrap())
}

#[test]
fn extrai_email_do_cookie_e_do_localstorage() {
    let now = "2026-01-01T00:00:00.000Z";
    let state: StoredStorageState = serde_json::from_value(json!({
        "cookies": [{"name": "__ngc_ui", "value": b64(&json!({"name": "conta@example.com", "orgName": "123"}))}],
        "origins": []
    }))
    .unwrap();
    let id = extract_account_identity(Some(&state), now).unwrap();
    assert_eq!(id.email.as_deref(), Some("conta@example.com"));
    assert_eq!(id.org.as_deref(), Some("123"));
    assert_eq!(id.source, IdentitySource::Cookie);

    let state: StoredStorageState = serde_json::from_value(json!({
        "cookies": [],
        "origins": [{
            "origin": "https://build.nvidia.com",
            "localStorage": [{"name": "123:outra@example.com:help-center:api-key-generated", "value": "true"}]
        }]
    }))
    .unwrap();
    let id = extract_account_identity(Some(&state), now).unwrap();
    assert_eq!(id.email.as_deref(), Some("outra@example.com"));
    assert_eq!(id.source, IdentitySource::Storage);

    let empty: StoredStorageState = serde_json::from_value(json!({"cookies": [], "origins": []})).unwrap();
    assert!(extract_account_identity(Some(&empty), now).is_none());
    assert!(extract_account_identity(None, now).is_none());
}

#[test]
fn persiste_identidade_e_deriva_do_storage_state() {
    let dir = std::env::temp_dir().join(format!("novidia-identity-rs-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let now = "2026-01-01T00:00:00.000Z";
    std::fs::write(
        dir.join("storage-state.json"),
        json!({"cookies": [{"name": "__ngc_ui", "value": b64(&json!({"name": "sessao@example.com", "orgName": "org-1"}))}], "origins": []})
        .to_string(),
    )
    .unwrap();
    let read = read_account_identity(&dir, now).unwrap().unwrap();
    assert_eq!(read.email.as_deref(), Some("sessao@example.com"));
    assert_eq!(read.org.as_deref(), Some("org-1"));
    let captured = capture_account_identity(&dir, now).unwrap().unwrap();
    assert_eq!(captured.email.as_deref(), Some("sessao@example.com"));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(account_identity_path(&dir)).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
    write_account_identity(
        &dir,
        &AccountIdentity { email: Some("nova@example.com".into()), org: None, source: IdentitySource::Manual, updated_at: now.into() },
    )
    .unwrap();
    let saved: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(account_identity_path(&dir)).unwrap()).unwrap();
    assert_eq!(saved["version"], json!(1));
    assert_eq!(saved["email"], json!("nova@example.com"));
    // ordem das chaves como no TS: version, source, updatedAt, email
    let keys: Vec<&str> = saved.as_object().unwrap().keys().map(|s| s.as_str()).collect();
    assert_eq!(keys, vec!["version", "source", "updatedAt", "email"]);
    let read = read_account_identity(&dir, now).unwrap().unwrap();
    assert_eq!(read.email.as_deref(), Some("nova@example.com"));
    assert_eq!(read.source, IdentitySource::Manual);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn bloqueia_trackers_preservando_nvidia_hcaptcha_e_waf() {
    let blocked = [
        "https://assets.adobedtm.com/5d4962a43b79/launch.min.js",
        "https://cdn.cookielaw.org/scripttemplates/otSDKStub.js",
        "https://geolocation.onetrust.com/cookieconsentpub/v1/geo/location",
        "https://images.nvidia.com/aem-dam/Solutions/ot-js/ot-custom.js",
        "https://api2.amplitude.com/2/httpapi",
        "https://t.contentsquare.net/uxa/123.js",
        "https://static.hotjar.com/c/hotjar-123.js",
        "https://browser-intake-datadoghq.com/api/v2/rum",
        "https://googleads.g.doubleclick.net/pagead/viewthroughconversion",
        "https://px.ads.linkedin.com/collect",
        "https://b.6sc.co/v1/ping",
    ];
    for url in blocked {
        assert!(is_blocked_noise_url(url), "deveria bloquear {url}");
    }
    let allowed = [
        "https://build.nvidia.com/minimaxai/minimax-m3.1-flash/playground",
        "https://buildapi.ngc.nvidia.com/v2/predict/models/qc69jvmznzxy/minimax-m3.1-flash",
        "https://api.ngc.nvidia.com/v2/users/me",
        "https://login.nvgs.nvidia.com/authorize",
        "https://js.hcaptcha.com/1/api.js",
        "https://api.hcaptcha.com/checksiteconfig",
        "https://newassets.hcaptcha.com/captcha/v1/static/hcaptcha.html",
        "https://68c954a0bced.058dfa75.us-west-2.token.awswaf.com/68c954a0bced/adcd0eaeede1/challenge.js",
        "http://127.0.0.1:8788/",
        "http://localhost:8788/v1/chat/completions",
    ];
    for url in allowed {
        assert!(!is_blocked_noise_url(url), "nao deveria bloquear {url}");
    }
}

#[test]
fn slim_bloqueia_midias_preservando_assets_criticos() {
    let mut e: HashMap<String, String> = HashMap::new();
    assert!(slim_assets_enabled(&e));
    for url in [
        "https://build.nvidia.com/assets/hero-banner.webp?v=2",
        "https://images.nvidia.com/aem-dam/model-thumb.png",
        "https://build.nvidia.com/fonts/nvidia-sans.woff2",
        "https://assets.nvidia.com/demo/preview.mp4",
    ] {
        assert!(is_blocked_slim_url(url), "deveria bloquear {url}");
    }
    for url in [
        "https://build.nvidia.com/assets/app.js",
        "https://build.nvidia.com/assets/app.css",
        "https://buildapi.ngc.nvidia.com/v2/predict/models/qc69jvmznzxy/minimax-m3.1-flash",
        "https://newassets.hcaptcha.com/captcha/v1/tile.png",
        "https://imgs.hcaptcha.com/challenge/img.jpg",
        "https://68c954a0bced.token.awswaf.com/68c954a0bced/sprite.png",
        "https://login.nvgs.nvidia.com/logo.png",
        "http://127.0.0.1:8788/logo.png",
        "data:image/png;base64,AAAA",
    ] {
        assert!(!is_blocked_slim_url(url), "nao deveria bloquear {url}");
    }
    e.insert("PLAYGROUND_SLIM_ASSETS".into(), "off".into());
    assert!(!slim_assets_enabled(&e));
    e.insert("PLAYGROUND_SLIM_ASSETS".into(), "0".into());
    assert!(!slim_assets_enabled(&e));
    e.insert("PLAYGROUND_SLIM_ASSETS".into(), "false".into());
    assert!(!slim_assets_enabled(&e));
}
