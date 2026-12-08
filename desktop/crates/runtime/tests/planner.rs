use std::sync::Arc;

use novidia_agent::{CancellationToken, ToolContext, ToolRegistry};
use novidia_runtime::planner::PlannerRuntime;
use serde_json::json;

#[tokio::test]
async fn as_tools_do_planner_atualizam_o_estado_compartilhado() {
    let temp = tempfile::tempdir().expect("diretório temporário");
    let runtime = PlannerRuntime::load(temp.path());
    let tools = ToolRegistry::new();

    let registered = runtime
        .register_tools(&tools)
        .expect("as tools são registradas");
    assert_eq!(registered, 6, "as seis tools do planner são registradas");

    let create = tools.get("create_todo").expect("a tool de criação existe");
    let context = ToolContext::new("call-1", CancellationToken::new());
    create
        .execute(json!({ "title": "Escrever o relatório" }), context.clone())
        .await
        .expect("a tarefa é criada");

    let state = runtime.state();
    assert_eq!(state.todos.items().len(), 1);
    let todo = &state.todos.items()[0];
    assert_eq!(todo.title, "Escrever o relatório");

    let update = tools
        .get("update_todo")
        .expect("a tool de atualização existe");
    update
        .execute(
            json!({ "id": todo.id.to_string(), "status": "in_progress" }),
            context.clone(),
        )
        .await
        .expect("a tarefa é atualizada");
    let state = runtime.state();
    assert_eq!(
        state.todos.items()[0].status,
        novidia_planner::TodoStatus::InProgress
    );

    let goal = tools.get("set_goal").expect("a tool de objetivo existe");
    goal.execute(
        json!({ "objective": "Entregar o harness" }),
        context.clone(),
    )
    .await
    .expect("o objetivo é criado");
    let state = runtime.state();
    assert_eq!(state.goals.len(), 1);
    assert_eq!(state.goals[0].objective, "Entregar o harness");

    let list = tools.get("list_todos").expect("a tool de listagem existe");
    list.execute(json!({}), context)
        .await
        .expect("a listagem funciona");

    // O estado é persistido no workspace para sobreviver a um reinício.
    let saved = temp.path().join("planner.yaml");
    assert!(saved.exists(), "o estado do planner é salvo no workspace");
    let reloaded = PlannerRuntime::load(temp.path()).state();
    assert_eq!(reloaded.todos.items().len(), 1);
    assert_eq!(reloaded.goals.len(), 1);
}

#[tokio::test]
async fn o_planner_recusa_transicoes_invalidas() {
    let runtime = PlannerRuntime::ephemeral();
    let tools = ToolRegistry::new();
    runtime
        .register_tools(&tools)
        .expect("as tools são registradas");

    let create = tools.get("create_todo").expect("a tool de criação existe");
    let context = ToolContext::new("call-1", CancellationToken::new());
    create
        .execute(json!({ "title": "Tarefa" }), context.clone())
        .await
        .expect("a tarefa é criada");

    let update = tools
        .get("update_todo")
        .expect("a tool de atualização existe");
    let failure = update
        .execute(
            json!({ "id": "11111111-1111-4111-8111-111111111111", "status": "done" }),
            context,
        )
        .await
        .expect_err("uma tarefa inexistente falha");
    assert!(
        failure.message.contains("não encontrada"),
        "{}",
        failure.message
    );
    assert_eq!(runtime.state().todos.items().len(), 1);
}

#[test]
fn o_planner_compartilhado_e_visivel_por_dois_leitores() {
    let runtime = Arc::new(PlannerRuntime::ephemeral());
    let outro = Arc::clone(&runtime);
    assert_eq!(outro.state().todos.items().len(), 0);
}
