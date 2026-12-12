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
        "wait",
        "skill",
        "run_code",
        "delegate",
        "subagent_list",
        "subagent_message",
        "subagent_wait",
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

fn output_text(output: &novidia_agent::ToolOutput) -> String {
    output
        .content
        .iter()
        .filter_map(|block| match block {
            novidia_agent::ContentBlock::Text { text } => Some(text.clone()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn context() -> novidia_agent::ToolContext {
    novidia_agent::ToolContext::new("call-wait", novidia_agent::CancellationToken::new())
}

#[tokio::test]
async fn wait_tool_covers_job_file_and_webhook_modes() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let jobs = Arc::new(JobRegistry::new());
    let tools = ToolRegistry::new();
    register_job_tools(&tools, Arc::clone(&jobs)).expect("job tools registradas");
    let wait = tools.get("wait").expect("a tool wait existe");

    // mode=job: resolves when the background job settles.
    let job_id = jobs
        .spawn(novidia_jobs::JobSpec {
            command: "sh".to_owned(),
            args: vec!["-c".to_owned(), "sleep 0.2; echo done-marker".to_owned()],
            cwd: None,
            env: Vec::new(),
            timeout: None,
        })
        .await
        .expect("job iniciado");
    let output = wait
        .execute(
            json!({ "mode": "job", "job_id": job_id.as_str(), "timeout_ms": 10_000 }),
            context(),
        )
        .await
        .expect("wait(job) roda");
    let text = output_text(&output);
    assert!(
        text.contains("done-marker"),
        "saída do job devolvida: {text}"
    );
    assert!(text.contains("Some(0)"), "exit code devolvido: {text}");

    // mode=file: resolves when the file appears with the expected content.
    let dir = tempfile::tempdir().expect("diretório temporário");
    let target = dir.path().join("ready.txt");
    let writer = target.clone();
    tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        let _ = tokio::fs::write(writer, "ready now").await;
    });
    let output = wait
        .execute(
            json!({ "mode": "file", "path": target.to_string_lossy(), "contains": "ready", "timeout_ms": 10_000 }),
            context(),
        )
        .await
        .expect("wait(file) roda");
    assert!(output_text(&output).contains("file ready"));

    // webhook_open + webhook_await: a real HTTP POST wakes the waiter.
    let output = wait
        .execute(json!({ "mode": "webhook_open" }), context())
        .await
        .expect("webhook aberto");
    let text = output_text(&output);
    let id = text
        .lines()
        .find_map(|line| line.strip_prefix("id: "))
        .expect("id do webhook")
        .to_owned();
    let url = text
        .lines()
        .find_map(|line| line.strip_prefix("url: "))
        .expect("url do webhook")
        .to_owned();
    let authority_and_path = url.strip_prefix("http://").expect("url http");
    let (authority, path) = authority_and_path.split_once('/').expect(" authority/path");
    let authority = authority.to_owned();
    let request_path = format!("/{path}");
    tokio::spawn(async move {
        let mut stream = tokio::net::TcpStream::connect(authority)
            .await
            .expect("conecta no webhook");
        let body = "ping-payload!";
        let request = format!(
            "POST {request_path} HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        stream
            .write_all(request.as_bytes())
            .await
            .expect("envia POST");
        let mut response = String::new();
        let _ = stream.read_to_string(&mut response).await;
        assert!(response.contains("200"), "webhook responde 200: {response}");
    });
    let output = wait
        .execute(
            json!({ "mode": "webhook_await", "id": id, "timeout_ms": 10_000 }),
            context(),
        )
        .await
        .expect("wait(webhook_await) roda");
    let text = output_text(&output);
    assert!(text.contains("ping-payload!"), "payload devolvido: {text}");
}
