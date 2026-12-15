use std::sync::Arc;

use ivvo_agent::CancellationToken;
use ivvo_agent::tool::ToolContext;
use ivvo_agent::types::ContentBlock;
use ivvo_runtime::toolbridge::{AutoApprove, build_session_tools};
use serde_json::json;
use tempfile::tempdir;

#[tokio::test]
async fn o_loop_do_agente_recebe_as_tools_do_workspace() {
    let workspace = tempdir().expect("workspace temporário");
    std::fs::write(workspace.path().join("a.txt"), "conteúdo do arquivo\n").expect("arquivo");

    let mut workspace_tools = ivvo_tools::ToolRegistry::new();
    ivvo_tools::register_standard_tools_with_aliases(&mut workspace_tools).expect("tools");

    let registry = build_session_tools(&workspace_tools, workspace.path(), Arc::new(AutoApprove))
        .await
        .expect("registro de tools");

    // O modelo enxerga só as tools canônicas; aliases de migração ficam de
    // fora do registry da sessão para não duplicar a superfície.
    assert!(registry.get("read_file").is_some());
    assert!(registry.get("run_command").is_some());
    assert!(registry.get("bash").is_none());
    assert!(registry.get("read").is_none());

    let tool = registry.get("read_file").expect("read_file registrada");
    let output = tool
        .execute(
            json!({ "file_path": "a.txt" }),
            ToolContext::new("call-1", CancellationToken::new()),
        )
        .await
        .expect("execução da tool");

    let rendered = output
        .content
        .iter()
        .map(|block| match block {
            ContentBlock::Text { text } => text.clone(),
            _ => String::new(),
        })
        .collect::<String>();
    assert!(
        rendered.contains("conteúdo do arquivo"),
        "render: {rendered}"
    );
}
