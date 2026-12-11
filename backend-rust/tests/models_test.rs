use novidia_backend_rust::models::*;

#[test]
fn registra_adapter_do_glm_e_default() {
    assert_eq!(default_model(), "moonshotai/kimi-k3.1-pro");
    assert_eq!(all_models().len(), 4);
    assert_eq!(
        playground_page_for_model("z-ai/glm-5.3-flash").as_deref(),
        Some("https://build.nvidia.com/z-ai/glm-5-3-flash/playground")
    );
    assert_eq!(
        playground_page_for_model("nvidia/nemotron-3-nano-omni-30b-a3b-reasoning").as_deref(),
        Some("https://build.nvidia.com/nvidia/nemotron-3-nano-omni-30b-a3b-reasoning/playground")
    );
    assert_eq!(playground_page_for_model("desconhecido"), None);
}

#[test]
fn select_model_rejeita_desconhecido_com_mensagem_exata() {
    let err = select_model(Some("nope")).unwrap_err();
    assert_eq!(
        err.to_string(),
        "Modelo inválido. Escolha moonshotai/kimi-k3.1-pro ou minimaxai/minimax-m3.1-flash ou z-ai/glm-5.3-flash ou thinkingmachines/inkling-2-mini."
    );
    assert_eq!(select_model(None).unwrap(), "moonshotai/kimi-k3.1-pro");
    assert_eq!(select_requested_model(Some("orchestrator")).unwrap(), "orchestrator");
    let err = select_requested_model(Some("x")).unwrap_err();
    assert_eq!(
        err.to_string(),
        "Modelo inválido. Escolha moonshotai/kimi-k3.1-pro ou minimaxai/minimax-m3.1-flash ou z-ai/glm-5.3-flash ou thinkingmachines/inkling-2-mini ou orchestrator."
    );
    assert!(is_orchestrator_model("orchestrator"));
    assert!(!is_orchestrator_model("moonshotai/kimi-k3.1-pro"));
}

#[test]
fn visao_resolve_prioridade_adapter() {
    assert!(is_vision_model_id("google/paligemma"));
    assert!(!is_vision_model_id("moonshotai/kimi-k3.1-pro"));
    assert_eq!(all_vision_models().len(), 2);
    assert_eq!(
        resolve_supports_vision("minimaxai/minimax-m3.1-flash", Some(false)),
        Some(true)
    );
    assert_eq!(
        resolve_supports_vision("moonshotai/kimi-k3.1-pro", Some(true)),
        Some(true)
    );
    assert_eq!(resolve_supports_vision("moonshotai/kimi-k3.1-pro", None), None);
}
