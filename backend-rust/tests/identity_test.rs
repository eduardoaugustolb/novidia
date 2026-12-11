use novidia_backend_rust::identity::*;
use std::collections::HashMap;

fn env(pairs: &[(&str, &str)]) -> HashMap<String, String> {
    pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
}

#[test]
fn identidade_estavel_por_conta_e_diferente_entre_contas() {
    let e = env(&[]);
    let first = identity_for_env("equipe-a", &e);
    let again = identity_for_env("equipe-a", &e);
    assert_eq!(again.name, first.name);
    assert_ne!(identity_for_env("equipe-b", &e).name, first.name);
    assert_ne!(identity_for_env("equipe-c", &e).name, identity_for_env("equipe-a", &e).name);
    for account in ["default", "equipe-a", "equipe-b"] {
        let identity = identity_for_env(account, &e);
        assert_eq!(identity.languages[0], identity.locale);
        assert!(identity.screen.width > identity.viewport.width - 1);
        assert!(identity.viewport.height < identity.screen.height);
    }
    // goldens do TS (host linux): preset por seed FNV-1a
    assert_eq!(identity_for_env("default", &e).name, "linux-1920-nv");
    assert_eq!(identity_for_env("equipe-a", &e).name, "linux-1920");
    assert_eq!(identity_for_env("equipe-b", &e).name, "linux-2560");
    assert_eq!(identity_for_env("equipe-c", &e).name, "linux-1920-nv");
}

#[test]
fn fuso_e_idioma_podem_ser_fixados() {
    let e = env(&[("PLAYGROUND_TIMEZONE_NOVA2", "Asia/Tokyo"), ("PLAYGROUND_LOCALE_NOVA2", "ja-JP")]);
    let identity = identity_for_env("nova2", &e);
    assert_eq!(identity.timezone, "Asia/Tokyo");
    assert_eq!(identity.locale, "ja-JP");
    assert_eq!(identity.languages, vec!["ja-JP", "ja", "en"]);
}

#[test]
fn user_agent_acompanha_chromium_sem_headless() {
    if chromium_build().is_none() {
        return;
    }
    let identity = identity_for_env("default", &env(&[]));
    let ua = identity.user_agent.as_deref().unwrap();
    assert!(ua.contains(&format!("Chrome/{}", chromium_build().unwrap())));
    assert!(!ua.contains("Headless"));
    assert!(!ua.contains("Electron"));
}

#[test]
fn opcoes_de_lancamento_mascaram_tela_fuso_gpu_e_webrtc() {
    let e = env(&[]);
    let base = LaunchBase { headless: Some(true), ..Default::default() };
    let options = device_launch_options_env("equipe-a", &base, None, &e);
    let identity = identity_for_env("equipe-a", &e);
    assert_eq!(options.headless, Some(true));
    assert_eq!(options.viewport(), &Some(Some(identity.viewport.clone())));
    assert_eq!(options.screen(), Some(&identity.screen));
    assert_eq!(options.timezone_id().map(|s| s.as_str()), Some(identity.timezone.as_str()));
    assert_eq!(options.locale().map(|s| s.as_str()), Some(identity.locale.as_str()));
    assert_eq!(options.user_agent().cloned(), identity.user_agent.clone());
    assert!(options.args.iter().any(|a| a == "--force-webrtc-ip-handling-policy=disable_non_proxied_udp"));
    assert!(options.args.iter().any(|a| a == "--disable-blink-features=AutomationControlled"));
    assert!(options.ignore_default_args.contains(&"--enable-automation".to_string()));
    assert!(!options.ignore_default_args.contains(&"--disable-background-timer-throttling".to_string()));
    let accept = options.extra_http_headers().iter().find(|(k, _)| k == "accept-language").map(|(_, v)| v.clone()).unwrap_or_default();
    assert!(accept.contains(&identity.languages[0]));
}

#[test]
fn script_cobre_webgl_plataforma_e_webdriver() {
    let e = env(&[]);
    let identity = identity_for_env("equipe-b", &e);
    let script = device_script_for(&identity, false);
    assert!(script.contains("webdriver"));
    assert!(script.contains("37445"));
    assert!(script.contains(&identity.webgl_renderer));
    assert!(script.contains(&serde_json::to_string(&identity.languages).unwrap()));
    // headed (viewport nativo)
    let headed = device_launch_options_env("equipe-a", &LaunchBase { headless: Some(false), ..Default::default() }, None, &e);
    assert_eq!(headed.viewport(), &Some(None));
    assert_eq!(headed.screen(), None);
    assert_eq!(headed.device_scale_factor(), None);
    assert!(device_script_for(&identity_for_env("equipe-a", &e), true).contains("\"nativeViewport\":true"));
}

#[test]
fn mascara_off_mantem_apenas_proxy_e_webrtc() {
    let e = env(&[("PLAYGROUND_DEVICE_MASK", "off")]);
    assert!(mask_enabled_env(&env(&[])));
    assert!(!mask_enabled_env(&e));
    let options = device_launch_options_env("default", &LaunchBase { headless: Some(true), ..Default::default() }, None, &e);
    assert_eq!(options.user_agent(), None);
    assert_eq!(options.viewport(), &None);
    assert!(options.args.iter().any(|a| a == "--force-webrtc-ip-handling-policy=disable_non_proxied_udp"));
    assert!(api_headers_env("default", &e).is_empty());
}

#[test]
fn proxy_direto_por_conta_ou_lista() {
    let mut e = env(&[("PLAYGROUND_PROXY", "http://shared.example:8080")]);
    assert_eq!(proxy_for_env("default", &e, 0, None).as_deref(), Some("http://shared.example:8080"));

    e.insert("PLAYGROUND_PROXY_EQUIPE_B".into(), "socks5://user:pass@127.0.0.1:9050".into());
    assert_eq!(proxy_for_env("equipe-b", &e, 0, None).as_deref(), Some("socks5://user:pass@127.0.0.1:9050"));

    e.remove("PLAYGROUND_PROXY");
    e.insert("PLAYGROUND_PROXIES".into(), "http://a.example:1,http://b.example:2".into());
    assert_eq!(proxy_for_env("equipe-b", &e, 0, None).as_deref(), Some("socks5://user:pass@127.0.0.1:9050"));
    let first = proxy_for_env("conta-1", &e, 0, None).unwrap();
    assert!(first == "http://a.example:1" || first == "http://b.example:2");
    assert_eq!(proxy_for_env("conta-1", &e, 0, None).unwrap(), first);

    let options = device_launch_options_env("conta-1", &LaunchBase::default(), None, &e);
    assert_eq!(options.proxy().map(|p| p.server.clone()), Some(first));
}

#[test]
fn rotacionar_troca_preset_e_proxy_da_lista() {
    reset_identity_variant("rotacao-rs");
    let e = env(&[("PLAYGROUND_PROXIES", "http://a.example:1,http://b.example:2,http://c.example:3")]);
    let before = identity_for_env("rotacao-rs", &e);
    let proxy_before = proxy_for_env("rotacao-rs", &e, identity_variant("rotacao-rs"), None);
    assert_eq!(identity_variant("rotacao-rs"), 0);
    rotate_identity("rotacao-rs");
    let after = identity_for_env("rotacao-rs", &e);
    assert_eq!(identity_variant("rotacao-rs"), 1);
    assert_ne!(after.name, before.name);
    assert_ne!(proxy_for_env("rotacao-rs", &e, identity_variant("rotacao-rs"), None), proxy_before);
    reset_identity_variant("rotacao-rs");
    assert_eq!(identity_for_env("rotacao-rs", &e).name, before.name);
}

#[test]
fn device_script_bate_com_o_golden_do_ts() {
    use sha2::Digest;
    // Golden capturado do TS com Chromium 156.0.8078.4 neste ambiente;
    // em outra máquina a build detectada pode diferir do user agent.
    if chromium_build().as_deref() != Some("156.0.8078.4") {
        return;
    }
    let script = device_script_for(&identity_for_env("equipe-b", &env(&[])), false);
    let hash = sha2::Sha256::digest(script.as_bytes());
    let hex: String = hash.iter().map(|b| format!("{b:02x}")).collect();
    assert_eq!(
        hex, "0a985dd401ca21b78dbcabdb21918f22542efbfa06ddb48c3b3264ed7aa78e65",
        "identity={} script_start={}",
        serde_json::to_string(&identity_for_env("equipe-b", &env(&[]))).unwrap_or_default(),
        &script[..script.len().min(300)]
    );
    assert_eq!(script.len(), 4067);
}

#[test]
fn separa_opcoes_de_processo_e_de_contexto() {
    let e = env(&[("PLAYGROUND_PROXY_EQUIPE_B", "http://proxy.example:8080")]);
    assert!(has_configured_proxy(&e));
    let browser_opts = shared_browser_launch_options(
        &LaunchBase { headless: Some(true), ..Default::default() },
        true,
        false,
        &e,
    );
    assert_eq!(browser_opts.headless, Some(true));
    assert!(browser_opts.args.iter().any(|a| a == "--disable-dev-shm-usage"));
    assert!(browser_opts.args.iter().any(|a| a == "--js-flags=--max-old-space-size=256"));
    assert!(browser_opts.ignore_default_args.contains(&"--enable-automation".to_string()));
    let headed = shared_browser_launch_options(&LaunchBase { headless: Some(false), ..Default::default() }, false, false, &e);
    assert!(!headed.args.iter().any(|a| a == "--js-flags=--max-old-space-size=256"));

    let ctx_a = device_context_options_env("equipe-a", &ContextBase::default(), &ContextConfig::default(), &e);
    let ctx_b = device_context_options_env("equipe-b", &ContextBase::default(), &ContextConfig::default(), &e);
    assert_eq!(ctx_a.viewport, Some(Some(identity_for_env("equipe-a", &e).viewport.clone())));
    assert_eq!(ctx_b.viewport, Some(Some(identity_for_env("equipe-b", &e).viewport.clone())));
    assert_eq!(ctx_a.proxy, None);
    assert_eq!(ctx_b.proxy.as_ref().map(|p| p.server.as_str()), Some("http://proxy.example:8080"));
}
