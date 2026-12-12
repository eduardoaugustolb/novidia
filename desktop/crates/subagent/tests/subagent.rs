//! Testes de integração do subsistema de subagentes.

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use futures::StreamExt;
use futures::stream::BoxStream;
use novidia_agent::{
    ChatProvider, ChatRequest, ProviderError, ProviderEvent, Tool, ToolContext, ToolOutput,
};
use novidia_subagent::{
    InProcessProvider, SubagentError, SubagentManager, SubagentOptions, SubagentStatus,
};

/// Comportamento do provider falso.
#[derive(Clone)]
enum Script {
    /// Responde sempre com o mesmo texto.
    Reply(String),
    /// Nunca responde: usado para testar interrupção.
    Hang,
    ReplyThenHang,
}

/// Provider de LLM falso, controlado por script.
struct FakeProvider {
    script: Script,
}

#[async_trait]
impl ChatProvider for FakeProvider {
    fn id(&self) -> &str {
        "fake"
    }

    async fn stream(
        &self,
        _request: ChatRequest,
    ) -> Result<BoxStream<'static, Result<ProviderEvent, ProviderError>>, ProviderError> {
        match &self.script {
            Script::Reply(text) => {
                let events = vec![
                    Ok(ProviderEvent::TextDelta { text: text.clone() }),
                    Ok(ProviderEvent::Done),
                ];
                Ok(Box::pin(futures::stream::iter(events)))
            }
            Script::ReplyThenHang => Ok(Box::pin(
                futures::stream::iter([Ok(ProviderEvent::TextDelta {
                    text: "atividade em andamento".into(),
                })])
                .chain(futures::stream::pending()),
            )),
            Script::Hang => Ok(Box::pin(futures::stream::pending())),
        }
    }
}

fn manager_with(script: Script, max_depth: usize) -> SubagentManager {
    let manager = SubagentManager::with_max_depth(max_depth);
    manager
        .register_provider(Arc::new(InProcessProvider::new(Arc::new(FakeProvider {
            script,
        }))))
        .expect("provider registrado");
    manager
}

#[tokio::test(start_paused = true)]
async fn delegacao_devolve_a_saida_do_filho() {
    let manager = manager_with(Script::Reply("resultado do filho".to_owned()), 1);

    let result = manager
        .run_task(
            "sessao-pai",
            "resuma o README",
            SubagentOptions::new().with_label("resumo"),
        )
        .await
        .expect("delegação concluída");

    assert_eq!(result.output, "resultado do filho");
    assert_eq!(result.status, SubagentStatus::Completed);
    assert_eq!(result.label, "resumo");
    assert!(!result.child_id.is_empty());
    assert!(result.error.is_none());
}

#[tokio::test(start_paused = true)]
async fn limite_de_profundidade_e_respeitado() {
    let manager = manager_with(Script::Reply("ok".to_owned()), 1);

    let result = manager
        .run_task("sessao-pai", "primeiro nível", SubagentOptions::new())
        .await
        .expect("delegação de primeiro nível concluída");

    let error = manager
        .run_task(&result.child_id, "segundo nível", SubagentOptions::new())
        .await
        .expect_err("delegação além do limite deve falhar");

    match error {
        SubagentError::Depth(depth) => {
            assert_eq!(depth.attempted_depth, 2);
            assert_eq!(depth.max_depth, 1);
        }
        other => panic!("erro inesperado: {other}"),
    }
}

#[tokio::test(start_paused = true)]
async fn profundidade_zero_desabilita_a_delegacao() {
    let manager = manager_with(Script::Reply("ok".to_owned()), 0);

    let error = manager
        .run_task("sessao-pai", "tarefa", SubagentOptions::new())
        .await
        .expect_err("delegação com profundidade zero deve falhar");

    match error {
        SubagentError::Depth(depth) => assert_eq!(depth.attempted_depth, 1),
        other => panic!("erro inesperado: {other}"),
    }
}

#[tokio::test(start_paused = true)]
async fn catalogo_lista_o_filho_com_status() {
    let manager = manager_with(Script::Reply("saída".to_owned()), 1);

    let result = manager
        .run_task(
            "sessao-pai",
            "tarefa",
            SubagentOptions::new().with_label("tarefa rotulada"),
        )
        .await
        .expect("delegação concluída");

    let children = manager.list_children("sessao-pai");
    assert_eq!(children.len(), 1);
    let entry = &children[0];
    assert_eq!(entry.id, result.child_id);
    assert_eq!(entry.label, "tarefa rotulada");
    assert_eq!(entry.name, "agent-1");
    assert_eq!(entry.status, SubagentStatus::Completed);
    assert_eq!(entry.depth, 1);
    assert_eq!(entry.provider, "spawn");
    assert!(entry.finished_at_ms.is_some());
    assert!(manager.list_children("outro-pai").is_empty());
}

#[tokio::test(start_paused = true)]
async fn interrupt_cancela_o_filho() {
    let manager = manager_with(Script::Hang, 1);

    let handle = manager
        .spawn_child(
            "sessao-pai",
            SubagentOptions::new()
                .with_task("tarefa longa")
                .with_label("longa"),
        )
        .await
        .expect("filho criado");

    manager
        .interrupt(&handle.child_id)
        .await
        .expect("interrupção aceita");

    let result = tokio::time::timeout(Duration::from_secs(5), manager.wait(&handle.child_id))
        .await
        .expect("o filho deve terminar após a interrupção")
        .expect("resultado disponível");

    assert_eq!(result.status, SubagentStatus::Interrupted);
    assert!(result.error.is_some());
}

#[tokio::test(start_paused = true)]
async fn acompanha_atividade_e_interrompe_apenas_o_filho_selecionado() {
    let manager = manager_with(Script::ReplyThenHang, 1);
    let selected = manager
        .spawn_child("pai", SubagentOptions::new().with_task("primeiro"))
        .await
        .expect("filho selecionado");
    let sibling = manager
        .spawn_child("pai", SubagentOptions::new().with_task("segundo"))
        .await
        .expect("irmão");

    tokio::task::yield_now().await;
    assert_eq!(
        manager.activity(&selected.child_id).expect("atividade"),
        "atividade em andamento"
    );
    assert_eq!(
        manager
            .child(&selected.child_id)
            .expect("selecionado")
            .status,
        SubagentStatus::Running
    );

    manager
        .interrupt(&selected.child_id)
        .await
        .expect("interrupção");
    let result = tokio::time::timeout(Duration::from_secs(5), manager.wait(&selected.child_id))
        .await
        .expect("filho deve parar")
        .expect("resultado preservado");
    assert_eq!(result.status, SubagentStatus::Interrupted);
    assert_eq!(
        manager.child(&sibling.child_id).expect("irmão").status,
        SubagentStatus::Running
    );
    manager
        .interrupt(&sibling.child_id)
        .await
        .expect("limpeza do teste");
}

#[tokio::test(start_paused = true)]
async fn mensagem_de_continuacao_chega_ao_filho() {
    let manager = manager_with(Script::Reply("resposta".to_owned()), 1);

    let handle = manager
        .spawn_child("sessao-pai", SubagentOptions::new())
        .await
        .expect("filho criado");

    manager
        .send_message(&handle.child_id, "continue")
        .await
        .expect("mensagem aceita");

    let result = tokio::time::timeout(Duration::from_secs(5), manager.wait(&handle.child_id))
        .await
        .expect("o filho deve responder")
        .expect("resultado disponível");

    assert_eq!(result.output, "resposta");
    assert_eq!(result.status, SubagentStatus::Completed);
}

#[tokio::test(start_paused = true)]
async fn tool_delegate_devolve_a_saida_do_filho() {
    let manager = manager_with(Script::Reply("saída via tool".to_owned()), 1);
    let tool = novidia_subagent::DelegateTool::new(manager.clone(), "sessao-pai");
    let context = ToolContext::new("call-1", novidia_agent::CancellationToken::new());

    let output: ToolOutput = tool
        .execute(
            serde_json::json!({ "label": "tarefa", "prompt": "faça a tarefa" }),
            context,
        )
        .await
        .expect("tool executada");

    let text = output
        .content
        .iter()
        .filter_map(|block| match block {
            novidia_agent::ContentBlock::Text { text } => Some(text.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n");
    assert_eq!(text, "saída via tool");
}

#[tokio::test(start_paused = true)]
async fn tool_list_mostra_o_filho_criado() {
    let manager = manager_with(Script::Reply("ok".to_owned()), 1);
    manager
        .run_task(
            "sessao-pai",
            "tarefa",
            SubagentOptions::new().with_label("tarefa listada"),
        )
        .await
        .expect("delegação concluída");

    let tool = novidia_subagent::SubagentListTool::new(manager.clone(), "sessao-pai");
    let context = ToolContext::new("call-2", novidia_agent::CancellationToken::new());
    let output = tool
        .execute(serde_json::json!({}), context)
        .await
        .expect("tool executada");

    let text = output
        .content
        .iter()
        .filter_map(|block| match block {
            novidia_agent::ContentBlock::Text { text } => Some(text.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n");
    assert!(text.contains("tarefa listada"));
    assert!(text.contains("Completed"));
}

fn output_text(output: &ToolOutput) -> String {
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

fn child_id_of(text: &str) -> String {
    text.lines()
        .find_map(|line| line.strip_prefix("child_id: "))
        .unwrap_or_else(|| panic!("child_id ausente na saída: {text}"))
        .to_owned()
}

#[tokio::test(start_paused = true)]
async fn delegate_background_spawns_parallel_children_collected_by_wait() {
    let manager = manager_with(Script::Reply("saída via tool".to_owned()), 1);
    let delegate = novidia_subagent::DelegateTool::new(manager.clone(), "sessao-pai");
    let context = || ToolContext::new("call-bg", novidia_agent::CancellationToken::new());

    let first = delegate
        .execute(
            serde_json::json!({ "label": "tarefa-a", "prompt": "tarefa A", "background": true }),
            context(),
        )
        .await
        .expect("spawn em background");
    let first_id = child_id_of(&output_text(&first));

    let second = delegate
        .execute(
            serde_json::json!({ "label": "tarefa-b", "prompt": "tarefa B", "background": true }),
            context(),
        )
        .await
        .expect("segundo spawn em background");
    let second_id = child_id_of(&output_text(&second));
    assert_ne!(first_id, second_id);

    let wait_tool = novidia_subagent::SubagentWaitTool::new(manager.clone(), "sessao-pai");
    for child_id in [&first_id, &second_id] {
        let output = wait_tool
            .execute(
                serde_json::json!({ "child_id": child_id, "timeout_ms": 10_000 }),
                context(),
            )
            .await
            .expect("subagent_wait concluído");
        let text = output_text(&output);
        assert!(
            text.contains("saída via tool"),
            "resultado coletado: {text}"
        );
        assert!(text.contains(child_id.as_str()));
    }

    let listed = manager.list_children("sessao-pai");
    assert_eq!(listed.len(), 2);
}

#[tokio::test(start_paused = true)]
async fn subagent_wait_timeout_returns_running_state_without_error() {
    let manager = manager_with(Script::Hang, 1);
    let delegate = novidia_subagent::DelegateTool::new(manager.clone(), "sessao-pai");
    let context = || ToolContext::new("call-hang", novidia_agent::CancellationToken::new());

    let spawned = delegate
        .execute(
            serde_json::json!({ "prompt": "tarefa infinita", "background": true }),
            context(),
        )
        .await
        .expect("spawn em background");
    let child_id = child_id_of(&output_text(&spawned));

    let wait_tool = novidia_subagent::SubagentWaitTool::new(manager.clone(), "sessao-pai");
    let output = wait_tool
        .execute(
            serde_json::json!({ "child_id": child_id, "timeout_ms": 1_000 }),
            context(),
        )
        .await
        .expect("timeout não é erro");
    let text = output_text(&output);
    assert!(
        text.contains("ainda executando"),
        "estado devolvido: {text}"
    );

    let interrupt = novidia_subagent::SubagentInterruptTool::new(manager.clone(), "sessao-pai");
    interrupt
        .execute(serde_json::json!({ "child_id": child_id }), context())
        .await
        .expect("interrupção aceita");
}

#[tokio::test(start_paused = true)]
async fn stream_pendente_nao_trava_o_agente_pai() {
    // Sanidade do provider falso: um stream pendente não produz eventos.
    let provider = FakeProvider {
        script: Script::Hang,
    };
    let mut stream = provider
        .stream(ChatRequest {
            model: None,
            messages: Vec::new(),
            tools: Vec::new(),
        })
        .await
        .expect("stream criado");

    let outcome = tokio::time::timeout(Duration::from_secs(1), stream.next()).await;
    assert!(outcome.is_err());
}
