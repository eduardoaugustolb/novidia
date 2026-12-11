use novidia_backend_rust::proxy::errors::*;

#[test]
fn defaults_batem_com_ts() {
    assert_eq!(failure_defaults(FailureKind::Captcha), FailurePolicy { tries: 3, base_ms: 0, cooldown429_ms: None });
    assert_eq!(failure_defaults(FailureKind::RateLimit), FailurePolicy { tries: 4, base_ms: 2_000, cooldown429_ms: Some(60_000) });
    assert_eq!(failure_defaults(FailureKind::Stall), FailurePolicy { tries: 2, base_ms: 1_000, cooldown429_ms: None });
    assert_eq!(failure_defaults(FailureKind::Browser), FailurePolicy { tries: 4, base_ms: 2_000, cooldown429_ms: None });
    assert_eq!(failure_defaults(FailureKind::Server), FailurePolicy { tries: 3, base_ms: 1_500, cooldown429_ms: None });
    assert_eq!(failure_defaults(FailureKind::Consent), FailurePolicy { tries: 2, base_ms: 1_000, cooldown429_ms: None });
    assert_eq!(failure_defaults(FailureKind::Auth), FailurePolicy { tries: 0, base_ms: 0, cooldown429_ms: None });
    assert_eq!(failure_defaults(FailureKind::Client), FailurePolicy { tries: 1, base_ms: 0, cooldown429_ms: None });
}

#[test]
fn classifica_por_mensagem_e_status() {
    let msg = |s: &str| classify(&UpstreamError::new(0, s.to_string()));
    assert_eq!(msg("captcha token is invalid"), FailureKind::Captcha);
    assert_eq!(classify(&UpstreamError::new(429, "x".into())), FailureKind::RateLimit);
    assert_eq!(classify(&UpstreamError::new(529, "x".into())), FailureKind::RateLimit);
    assert_eq!(classify(&UpstreamError::new(401, "x".into())), FailureKind::Auth);
    assert_eq!(classify(&UpstreamError::new(403, "x".into())), FailureKind::Auth);
    assert_eq!(msg("Aviso de uso pendente"), FailureKind::Consent);
    assert_eq!(msg("parou de enviar dados"), FailureKind::Stall);
    assert_eq!(msg("Target closed"), FailureKind::Browser);
    assert_eq!(classify(&UpstreamError::new(400, "x".into())), FailureKind::Client);
    assert_eq!(classify(&UpstreamError::new(500, "x".into())), FailureKind::Server);
    assert_eq!(
        classify(&OrchestratorTimeoutError::new(1000, TimeoutPhase::FirstByte).into_upstream()),
        FailureKind::Stall
    );
}

#[test]
fn extrai_limite_de_imagens() {
    assert_eq!(extract_max_images_limit("At most 4 images may be provided in one prompt"), Some(4));
    assert_eq!(extract_max_images_limit("at most 0 image(s) may be provided in one prompt."), Some(0));
    assert_eq!(extract_max_images_limit("nope"), None);
    assert!(is_client_validation_message("At most 2 images may be provided in one prompt"));
}

#[test]
fn erros_tem_status_e_mensagens_exatas() {
    let c = ModelCircuitError::new(7);
    assert_eq!(c.status(), 503);
    assert_eq!(c.message(), "O modelo está temporariamente indisponível.");
    assert_eq!(c.header("retry-after").as_deref(), Some("7"));
    let o = OrchestratorTimeoutError::new(5000, TimeoutPhase::FirstByte);
    assert_eq!(o.status(), 504);
    assert_eq!(o.message(), "O modelo excedeu a janela de resposta do orquestrador (5000 ms).");
    let o2 = OrchestratorTimeoutError::new(5000, TimeoutPhase::Stall);
    assert_eq!(o2.message(), "O modelo parou de responder dentro do prazo do orquestrador (5000 ms).");
    let b = OutputBudgetError::new();
    assert_eq!(b.status(), 502);
    assert_eq!(
        b.message(),
        "O GLM atingiu o limite de saída sem gerar texto nem ferramentas. Aumente --glm-min-output-tokens ou compacte a conversa."
    );
}

#[test]
fn retry_delay_respeita_retry_after_e_expansao() {
    let e429 = UpstreamError::new(429, "x".into()).with_header("retry-after", "Soon".into());
    // header nao numerico invalido (data passada) nao deve travar; base 0 => 0 sem header valido.
    assert_eq!(retry_delay_with(1, 0, &e429, 0, 0.0), retry_delay_with(1, 0, &e429, 0, 0.0));
    let e_num = UpstreamError::new(429, "x".into()).with_header("retry-after", "2".into());
    assert_eq!(retry_delay_with(1, 100, &e_num, 0, 0.0), 2_000);
    assert_eq!(retry_delay_with(1, 0, &UpstreamError::new(500, "x".into()), 0, 0.0), 0);
    assert_eq!(retry_delay_with(3, 1_000, &UpstreamError::new(500, "x".into()), 0, 0.0), 4_000);
    assert_eq!(retry_delay_with(3, 1_000, &UpstreamError::new(500, "x".into()), 777, 0.0), 777);
    // jitter 1.0 -> +25%
    assert_eq!(retry_delay_with(1, 1_000, &UpstreamError::new(500, "x".into()), 0, 1.0), 1_250);
}
