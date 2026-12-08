use std::sync::Arc;

use novidia_agent::CancellationToken;
use novidia_agent::tool::ToolContext;
use novidia_agent::types::ContentBlock;
use novidia_runtime::toolbridge::{AutoApprove, build_session_tools};
use serde_json::json;
use tempfile::tempdir;

#[tokio::test]
async fn o_loop_do_agente_recebe_as_tools_do_workspace() {
    let workspace = tempdir().expect("workspace temporário");
    std::fs::write(workspace.path().join("a.txt"), "conteúdo do arquivo\n").expect("arquivo");

    let mut workspace_tools = novidia_tools::ToolRegistry::new();
    novidia_tools::register_standard_tools_with_aliases(&mut workspace_tools).expect("tools");

    let registry = build_session_tools(&workspace_tools, workspace.path(), Arc::new(AutoApprove))
        .await
        .expect("registro de tools");

    // O modelo enxerga as tools canônicas e os aliases do harness.
    assert!(registry.get("read_file").is_some());
    assert!(registry.get("bash").is_some());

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
