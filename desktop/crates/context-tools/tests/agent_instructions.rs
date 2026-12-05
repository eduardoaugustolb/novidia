use std::fs;

use novidia_context_tools::{ContextInjector, ContextRuntime, InstructionConfig};

fn runtime(root: &std::path::Path) -> ContextRuntime {
    ContextRuntime::new(root.to_path_buf())
}

#[tokio::test]
async fn workspace_sem_arquivos_de_instrucao_nao_falha() {
    let temp = tempfile::tempdir().expect("tempdir");
    let blocks = runtime(temp.path())
        .agent_instructions()
        .await
        .expect("sem erro");

    assert!(blocks.is_empty());
}

#[tokio::test]
async fn le_agents_md_e_claude_md_do_workspace() {
    let temp = tempfile::tempdir().expect("tempdir");
    fs::write(temp.path().join("AGENTS.md"), "# Regras\n\nUse português.").expect("escreve");
    fs::write(temp.path().join("CLAUDE.md"), "# Claude\n\nSeja direto.").expect("escreve");

    let blocks = runtime(temp.path())
        .agent_instructions()
        .await
        .expect("sem erro");

    assert_eq!(blocks.len(), 2);
    assert!(blocks[0].content.contains("Instructions from: AGENTS.md"));
    assert!(blocks[0].content.contains("Use português."));
    assert!(blocks[1].content.contains("Instructions from: CLAUDE.md"));
    assert_eq!(blocks[0].label.as_deref(), Some("instructions:AGENTS.md"));
}

#[tokio::test]
async fn le_arquivos_locais_e_substitui_agentes_md() {
    let temp = tempfile::tempdir().expect("tempdir");
    fs::write(temp.path().join("AGENTS.md"), "Base").expect("escreve");
    fs::write(temp.path().join("AGENTS.local.md"), "Local").expect("escreve");

    let blocks = runtime(temp.path())
        .agent_instructions()
        .await
        .expect("sem erro");

    assert_eq!(blocks.len(), 2);
    assert!(blocks[0].content.contains("Base"));
    assert!(
        blocks[1]
            .content
            .contains("Instructions from: AGENTS.local.md")
    );
    assert!(blocks[1].content.contains("Local"));
}

#[tokio::test]
async fn arquivos_iguais_no_mesmo_diretorio_sao_colapsados() {
    let temp = tempfile::tempdir().expect("tempdir");
    fs::write(temp.path().join("AGENTS.md"), "mesmo conteúdo\n").expect("escreve");
    fs::write(temp.path().join("CLAUDE.md"), "  mesmo conteúdo  ").expect("escreve");

    let blocks = runtime(temp.path())
        .agent_instructions()
        .await
        .expect("sem erro");

    assert_eq!(blocks.len(), 1);
    assert!(blocks[0].content.contains("AGENTS.md"));
}

#[tokio::test]
async fn percorre_da_raiz_do_projeto_ate_o_diretorio_de_trabalho() {
    let temp = tempfile::tempdir().expect("tempdir");
    fs::create_dir(temp.path().join(".git")).expect("cria marcador");
    fs::write(temp.path().join("AGENTS.md"), "raiz").expect("escreve");
    let nested = temp.path().join("servico");
    fs::create_dir(&nested).expect("cria");
    fs::write(nested.join("AGENTS.md"), "servico").expect("escreve");

    let blocks = runtime(&nested)
        .agent_instructions()
        .await
        .expect("sem erro");

    assert_eq!(blocks.len(), 2);
    assert!(blocks[0].content.contains("raiz"));
    assert!(blocks[1].content.contains("servico"));
    assert!(
        blocks[1]
            .content
            .contains("Instructions from: servico/AGENTS.md")
    );
}

#[tokio::test]
async fn respeita_o_limite_total_de_bytes() {
    let temp = tempfile::tempdir().expect("tempdir");
    fs::write(temp.path().join("AGENTS.md"), "x".repeat(500)).expect("escreve");

    let config = InstructionConfig {
        max_total_bytes: 100,
        ..InstructionConfig::default()
    };
    let runtime = ContextRuntime::new(temp.path().to_path_buf()).with_instruction_config(config);

    let blocks = runtime.agent_instructions().await.expect("sem erro");

    assert_eq!(blocks.len(), 1);
    assert!(blocks[0].content.len() < 200);
    assert_eq!(
        blocks[0].metadata.as_ref().and_then(|m| m.get("truncated")),
        Some(&serde_json::Value::Bool(true))
    );
}

#[tokio::test]
async fn arquivo_acima_do_limite_por_arquivo_e_ignorado() {
    let temp = tempfile::tempdir().expect("tempdir");
    fs::write(temp.path().join("AGENTS.md"), "y".repeat(4096)).expect("escreve");

    let config = InstructionConfig {
        max_source_bytes: 128,
        ..InstructionConfig::default()
    };
    let runtime = ContextRuntime::new(temp.path().to_path_buf()).with_instruction_config(config);

    let blocks = runtime.agent_instructions().await.expect("sem erro");

    assert!(blocks.is_empty());
}

#[tokio::test]
async fn erro_de_io_e_propagado() {
    let temp = tempfile::tempdir().expect("tempdir");
    let blocker = temp.path().join("bloqueio");
    fs::write(&blocker, "sou um arquivo, nao um diretorio").expect("escreve");

    let runtime = ContextRuntime::new(blocker.join("subdiretorio"));
    let result = runtime.agent_instructions().await;

    assert!(result.is_err());
}

#[tokio::test]
async fn contexto_de_sistema_une_tempo_e_instrucoes() {
    let temp = tempfile::tempdir().expect("tempdir");
    fs::write(temp.path().join("AGENTS.md"), "instrucao").expect("escreve");

    let blocks = runtime(temp.path())
        .build_system_context()
        .await
        .expect("sem erro");

    assert_eq!(blocks.len(), 2);
    assert_eq!(blocks[0].label.as_deref(), Some("time-context"));
    assert_eq!(blocks[1].label.as_deref(), Some("instructions:AGENTS.md"));
}

#[tokio::test]
async fn injetor_de_contexto_e_implementado_pelo_runtime() {
    let temp = tempfile::tempdir().expect("tempdir");
    let injector: &dyn ContextInjector = &runtime(temp.path());

    let blocks = injector.system_context().await.expect("sem erro");

    assert_eq!(blocks.len(), 1);
    assert_eq!(blocks[0].label.as_deref(), Some("time-context"));
}
