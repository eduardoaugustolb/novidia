use std::sync::Arc;

use novidia_agent::{ChatProvider, ToolRegistry};
use novidia_jobs::JobRegistry;
use novidia_ptc::{InterpreterRuntime, RuntimeConfig as PtcRuntimeConfig};
use novidia_runtime::mcp::McpRuntime;
use novidia_runtime::session_extras::{
    register_code_tools, register_delegation_tools, register_job_tools, register_mcp_tools,
    register_skill_tools,
};
use novidia_skill::{SkillCatalog, SkillScope, parse_skill_str};
use serde_json::json;

/// Provider falso que só responde o suficiente para registrar as tools.
struct EchoProvider;

#[async_trait::async_trait]
impl ChatProvider for EchoProvider {
    fn id(&self) -> &str {
        "echo"
    }

    async fn stream(
        &self,
        _request: novidia_agent::ChatRequest,
    ) -> Result<
        futures::stream::BoxStream<
            'static,
            Result<novidia_agent::ProviderEvent, novidia_agent::ProviderError>,
        >,
        novidia_agent::ProviderError,
    > {
        Ok(Box::pin(futures::stream::empty()))
    }
}

fn catalog() -> Arc<SkillCatalog> {
    let skill = parse_skill_str(
        "---\nname: revisar\ndescription: revisa o diff\n---\n\nLeia o diff.\n",
        "/tmp/skills/revisar/SKILL.md",
        SkillScope::Global,
    )
    .expect("a skill de teste é válida");
    Arc::new(SkillCatalog::from_skills([skill]))
}

#[tokio::test]
async fn a_sessao_recebe_as_tools_extras_do_harness() {
    let temp = tempfile::tempdir().expect("diretório temporário");
    let tools = ToolRegistry::new();

    register_job_tools(&tools, Arc::new(JobRegistry::new()))
        .expect("as tools de job são registradas");
    register_skill_tools(&tools, catalog()).expect("a tool de skills é registrada");
    let mcp = McpRuntime::empty();
    assert_eq!(register_mcp_tools(&tools, &mcp).await, 0);

    let ptc = Arc::new(
        InterpreterRuntime::new(PtcRuntimeConfig::new(temp.path().to_path_buf()))
            .await
            .expect("o runtime de programas é criado"),
    );
    register_code_tools(&tools, ptc, "session-1").expect("a tool de programas é registrada");

    register_delegation_tools(&tools, Arc::new(EchoProvider), "modelo", "session-1")
        .expect("as tools de delegação são registradas");

    for name in [
        "job_start",
        "job_inspect",
        "job_kill",
        "skill",
        "run_code",
        "delegate",
        "subagent_list",
        "subagent_message",
        "subagent_interrupt",
    ] {
        assert!(tools.get(name).is_some(), "a tool `{name}` está registrada");
    }

    let run_code = tools.get("run_code").expect("a tool run_code existe");
    let output = run_code
        .execute(
            json!({ "code": "print(\"ola\"); 1 + 1" }),
            novidia_agent::ToolContext::new("call-1", novidia_agent::CancellationToken::new()),
        )
        .await
        .expect("o programa roda");
    let text = output
        .content
        .iter()
        .filter_map(|block| match block {
            novidia_agent::ContentBlock::Text { text } => Some(text.clone()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        text.contains("ola"),
        "a saída do programa é devolvida: {text}"
    );
    assert!(
        text.contains("2"),
        "o valor de conclusão é devolvido: {text}"
    );
}
