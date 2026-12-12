use std::path::Path;
use std::sync::{Arc, Mutex};

use novidia_agent::{CancellationToken, ToolContext, ToolRegistry};
use novidia_runtime::capabilities::{McpSnapshot, host_capabilities, refresh_mcp_snapshot};
use novidia_runtime::mcp::McpRuntime;
use novidia_runtime::planner::PlannerRuntime;
use novidia_runtime::skills::SkillTool;
use novidia_skill::{SkillCatalog, SkillScope, parse_skill_str};
use novidia_tools::{ToolRegistry as WorkspaceToolRegistry, register_standard_tools};
use serde_json::json;

fn catalog() -> Arc<SkillCatalog> {
    let skill = parse_skill_str(
        "---\nname: deploy\ndescription: publica a versão atual\n---\n\nRode o passo de publicação.\n",
        "/tmp/skills/deploy/SKILL.md",
        SkillScope::Global,
    )
    .expect("a skill de teste é válida");
    Arc::new(SkillCatalog::from_skills([skill]))
}

#[tokio::test]
async fn a_tool_de_skills_lista_e_carrega_o_corpo() {
    let registry = ToolRegistry::new();
    SkillTool::register(catalog(), &registry).expect("a tool de skills é registrada");

    let tool = registry
        .get("skill")
        .expect("a tool `skill` está registrada");
    let context = ToolContext::new("call-1", CancellationToken::new());

    let listing = tool
        .execute(json!({ "action": "list" }), context.clone())
        .await
        .expect("a listagem funciona");
    let text = listing
        .content
        .iter()
        .filter_map(|block| match block {
            novidia_agent::ContentBlock::Text { text } => Some(text.clone()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n");
    assert!(text.contains("deploy"), "a listagem mostra a skill: {text}");

    let loaded = tool
        .execute(
            json!({ "action": "load", "name": "deploy" }),
            context.clone(),
        )
        .await
        .expect("o carregamento funciona");
    let text = loaded
        .content
        .iter()
        .filter_map(|block| match block {
            novidia_agent::ContentBlock::Text { text } => Some(text.clone()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        text.contains("Rode o passo de publicação"),
        "o corpo da skill é devolvido: {text}"
    );

    let failure = tool
        .execute(json!({ "action": "load", "name": "inexistente" }), context)
        .await
        .expect_err("uma skill inexistente falha");
    assert!(failure.message.contains("inexistente"));
}

#[tokio::test]
async fn as_capacidades_do_host_refletem_o_catalogo_e_as_tools() {
    let mut workspace_tools = WorkspaceToolRegistry::new();
    register_standard_tools(&mut workspace_tools).expect("as tools padrão são registradas");

    let snapshot: McpSnapshot = Arc::new(Mutex::new(Vec::new()));
    let planner = Arc::new(PlannerRuntime::load(Path::new(".")));
    let capabilities = host_capabilities(
        catalog(),
        Arc::new(workspace_tools),
        Arc::clone(&snapshot),
        Arc::clone(&planner),
    );

    let skills = capabilities.skills();
    assert_eq!(skills.len(), 1);
    assert_eq!(skills[0].name, "deploy");
    assert_eq!(skills[0].source, "global");
    assert!(skills[0].enabled);
    assert!(skills[0].path.contains("deploy"));

    let tools = capabilities.tools();
    assert!(tools.iter().any(|tool| tool.name == "read_file"));
    assert!(
        tools.iter().all(|tool| tool.source != "mcp:demo"),
        "sem servidores MCP, não há tools de MCP"
    );
    assert!(
        tools
            .iter()
            .any(|tool| tool.name == "create_todo" && tool.source.starts_with("planner:")),
        "as tools do planner aparecem no catálogo"
    );
    assert!(
        tools.iter().any(|tool| tool.name == "ask_user"),
        "a tool de perguntas aparece no catálogo"
    );
}

#[tokio::test]
async fn a_configuracao_mcp_e_lida_e_o_estado_publicado() {
    let temp = tempfile::tempdir().expect("diretório temporário");
    let home = temp.path().join("home");
    std::fs::create_dir_all(&home).expect("home criada");
    std::fs::write(
        home.join("mcp.json"),
        r#"{"mcpServers":{"quebrado":{"type":"stdio","command":"comando-que-nao-existe-novidia"}}}"#,
    )
    .expect("configuração escrita");

    let workspace = temp.path().join("workspace");
    std::fs::create_dir_all(workspace.join(".novidia")).expect("workspace criado");
    std::fs::write(
        workspace.join(".novidia/mcp.json"),
        r#"{"mcpServers":{"quebrado":{"type":"stdio","command":"comando-do-projeto-que-nao-existe"}}}"#,
    ).expect("configuração do projeto escrita");

    let runtime = McpRuntime::load(&home, &workspace)
        .await
        .expect("a configuração MCP é lida");
    assert!(!runtime.is_empty(), "o servidor MCP é registrado");
    assert_eq!(runtime.servers()[0].name, "quebrado");
    assert_eq!(runtime.servers()[0].transport, "stdio");
    assert_eq!(
        runtime.servers()[0].command.as_deref(),
        Some("comando-do-projeto-que-nao-existe")
    );

    let snapshot: McpSnapshot = Arc::new(Mutex::new(Vec::new()));
    refresh_mcp_snapshot(&runtime, &snapshot).await;
    let servers = snapshot.lock().expect("snapshot legível").clone();
    assert_eq!(servers.len(), 1);
    assert_eq!(servers[0].name, "quebrado");
    assert_ne!(servers[0].status, novidia_host::McpStatus::Connected);

    runtime.stop_all().await;
}
