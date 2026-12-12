//! Integration tests of the planning domain: lifecycle, dependencies,
//! persistence round-trip and validation.

use std::path::PathBuf;

use novidia_planner::{
    Goal, GoalStatus, Plan, Planner, PlannerError, Priority, TodoList, TodoStatus, ToolCommand,
};
use serde_json::json;
use uuid::Uuid;

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("novidia-planner-{name}-{}", Uuid::new_v4()));
    std::fs::create_dir_all(&dir).expect("cria diretório temporário");
    dir
}

fn list_with_three_items() -> TodoList {
    let mut list = TodoList::new();
    let first = list
        .create(
            "Escrever o esqueleto",
            Some("criar os módulos".to_owned()),
            Priority::High,
            Vec::new(),
            vec!["setup".to_owned()],
        )
        .expect("cria primeira tarefa");
    let second = list
        .create(
            "Implementar a API",
            None,
            Priority::Normal,
            vec![first.id],
            Vec::new(),
        )
        .expect("cria segunda tarefa");
    list.create(
        "Escrever os testes",
        None,
        Priority::Low,
        vec![second.id],
        Vec::new(),
    )
    .expect("cria terceira tarefa");
    list
}

#[test]
fn todo_lifecycle_updates_status_and_result() {
    let mut list = list_with_three_items();
    let id = list.items()[0].id;

    let updated = list
        .update_status(id, TodoStatus::InProgress)
        .expect("move para in_progress");
    assert_eq!(updated.status, TodoStatus::InProgress);
    assert!(updated.completed_at.is_none());

    let done = list
        .update_status(id, TodoStatus::Done)
        .expect("conclui a tarefa");
    assert_eq!(done.status, TodoStatus::Done);
    assert!(done.completed_at.is_some());

    let reopened = list
        .update_status(id, TodoStatus::InProgress)
        .expect("reabre a tarefa");
    assert_eq!(reopened.status, TodoStatus::InProgress);
    assert!(reopened.completed_at.is_none());

    let with_result = list
        .update(
            id,
            novidia_planner::todo::TodoPatch {
                result: Some("feito".to_owned()),
                ..Default::default()
            },
        )
        .expect("registra o resultado");
    assert_eq!(with_result.result.as_deref(), Some("feito"));
}

#[test]
fn todo_rejects_invalid_transitions_and_empty_titles() {
    let mut list = list_with_three_items();
    let id = list.items()[0].id;
    list.update_status(id, TodoStatus::Cancelled)
        .expect("cancela a tarefa");

    let error = list
        .update_status(id, TodoStatus::InProgress)
        .expect_err("cancelado é terminal");
    assert!(matches!(
        error,
        PlannerError::InvalidTransition {
            from: TodoStatus::Cancelled,
            to: TodoStatus::InProgress
        }
    ));

    let error = list
        .create("   ", None, Priority::Normal, Vec::new(), Vec::new())
        .expect_err("título vazio é rejeitado");
    assert!(matches!(error, PlannerError::EmptyTitle));
}

#[test]
fn todo_dependencies_reject_cycles_and_unknown_items() {
    let mut list = list_with_three_items();
    let first = list.items()[0].id;
    let second = list.items()[1].id;
    let third = list.items()[2].id;

    list.add_dependency(third, first)
        .expect("dependência sem ciclo é aceita");

    let error = list
        .add_dependency(first, third)
        .expect_err("ciclo é rejeitado");
    assert!(matches!(error, PlannerError::CyclicDependency(_)));

    let error = list
        .add_dependency(first, Uuid::new_v4())
        .expect_err("dependência inexistente é rejeitada");
    assert!(matches!(error, PlannerError::UnknownDependency { .. }));

    let error = list
        .create(
            "Depende de alguém",
            None,
            Priority::Normal,
            vec![Uuid::new_v4()],
            Vec::new(),
        )
        .expect_err("dependência inexistente na criação é rejeitada");
    assert!(matches!(error, PlannerError::UnknownDependency { .. }));

    list.remove_dependency(third, first)
        .expect("remove a dependência");
    assert!(
        !list
            .get(third)
            .expect("tarefa existe")
            .dependencies
            .contains(&first)
    );
    assert!(list.get(second).expect("tarefa existe").depends_on(first));
}

#[test]
fn todo_reorder_and_progress() {
    let mut list = list_with_three_items();
    let ids: Vec<Uuid> = list.items().iter().map(|item| item.id).collect();

    let mut reversed = ids.clone();
    reversed.reverse();
    list.reorder(&reversed).expect("reordena a lista");
    assert_eq!(
        list.items().iter().map(|item| item.id).collect::<Vec<_>>(),
        reversed
    );

    let error = list
        .reorder(&ids[..2])
        .expect_err("reordenação incompleta é rejeitada");
    assert!(matches!(error, PlannerError::IncompleteReorder));

    assert_eq!(list.percentage(), 0.0);
    for item in list.items().to_vec() {
        if item.status != TodoStatus::Done {
            list.update_status(item.id, TodoStatus::InProgress)
                .expect("move para in_progress");
            list.update_status(item.id, TodoStatus::Done)
                .expect("conclui a tarefa");
        }
    }
    let progress = list.progress();
    assert_eq!(progress.done, 3);
    assert_eq!(progress.total, 3);
    assert_eq!(progress.percentage, 100.0);
}

#[test]
fn todo_persistence_round_trip_yaml_and_json() {
    let list = list_with_three_items();
    let dir = temp_dir("todo-persistence");

    let yaml_path = dir.join("todos.yaml");
    list.save_yaml(&yaml_path).expect("salva YAML");
    let from_yaml = TodoList::load_yaml(&yaml_path).expect("lê YAML");
    assert_eq!(from_yaml.items().len(), 3);
    assert_eq!(
        from_yaml.items()[1].dependencies,
        list.items()[1].dependencies
    );

    let json_path = dir.join("todos.json");
    list.save_json(&json_path).expect("salva JSON");
    let from_json = TodoList::load_json(&json_path).expect("lê JSON");
    assert_eq!(from_json, list);

    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn plan_steps_dependencies_notes_and_revisions() {
    let mut plan = Plan::new("Plano de migração");
    let first = plan
        .add_step(
            "Mapear o código",
            Some("levantar chamadas".to_owned()),
            Vec::new(),
        )
        .expect("adiciona o primeiro passo");
    let second = plan
        .add_step("Migrar a API", None, vec![first.id])
        .expect("adiciona o segundo passo");

    plan.set_step_status(second.id, TodoStatus::InProgress)
        .expect("atualiza o estado do passo");
    plan.add_step_note(second.id, "revisar com o time")
        .expect("anota o passo");
    let revision = plan.revise("ajustada a ordem de execução");

    assert_eq!(revision.number, 1);
    assert_eq!(plan.revisions.len(), 1);
    assert_eq!(plan.step(second.id).expect("passo existe").notes.len(), 2);

    let error = plan
        .add_step_dependency(first.id, second.id)
        .expect_err("ciclo entre passos é rejeitado");
    assert!(matches!(error, PlannerError::CyclicDependency(_)));

    let error = plan
        .add_step("   ", None, Vec::new())
        .expect_err("título vazio é rejeitado");
    assert!(matches!(error, PlannerError::EmptyTitle));
}

#[test]
fn plan_converts_to_todo_list_and_back() {
    let mut plan = Plan::new("Plano de trabalho");
    let first = plan
        .add_step("Preparar", None, Vec::new())
        .expect("adiciona passo");
    let second = plan
        .add_step("Executar", None, vec![first.id])
        .expect("adiciona passo");
    plan.set_step_status(second.id, TodoStatus::InProgress)
        .expect("inicia passo");
    plan.set_step_status(second.id, TodoStatus::Done)
        .expect("conclui passo");

    let list = plan.to_todo_list();
    assert_eq!(list.items().len(), 2);
    assert_eq!(list.items()[0].status, TodoStatus::Pending);
    assert_eq!(list.items()[1].status, TodoStatus::Done);
    assert_eq!(list.items()[1].dependencies, vec![list.items()[0].id]);
    assert_eq!(list.percentage(), 50.0);

    let back = Plan::from_todo_list(&list);
    assert_eq!(back.steps.len(), 2);
    assert_eq!(back.steps[1].status, TodoStatus::Done);
    assert_eq!(back.steps[1].dependencies, vec![back.steps[0].id]);
    assert_eq!(back.percentage(), 50.0);
}

#[test]
fn plan_persistence_round_trip() {
    let mut plan = Plan::new("Plano persistido");
    plan.add_step("Passo único", None, Vec::new())
        .expect("adiciona passo");
    plan.add_note("nota do plano");

    let dir = temp_dir("plan-persistence");
    let yaml_path = dir.join("plan.yaml");
    plan.save_yaml(&yaml_path).expect("salva YAML");
    let from_yaml = Plan::load_yaml(&yaml_path).expect("lê YAML");
    assert_eq!(from_yaml.steps.len(), 1);
    assert_eq!(from_yaml.notes, plan.notes);

    let json_path = dir.join("plan.json");
    plan.save_json(&json_path).expect("salva JSON");
    assert_eq!(Plan::load_json(&json_path).expect("lê JSON"), plan);

    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn goal_lifecycle_metrics_and_criteria() {
    let mut goal = Goal::new("Entregar a migração completa").expect("cria a meta");
    let criterion = goal
        .add_criterion("Testes verdes")
        .expect("adiciona critério");
    goal.add_metric("cobertura", 80.0, 40.0, Some("%".to_owned()))
        .expect("adiciona métrica");

    assert_eq!(goal.status, GoalStatus::Active);
    assert_eq!(goal.progress, 0.0);

    goal.meet_criterion(criterion.id).expect("marca o critério");
    goal.update_metric("cobertura", 80.0)
        .expect("atualiza a métrica");
    let progress = goal.recalculate_progress();
    assert_eq!(progress, 100.0);
    assert!(goal.is_satisfied());

    goal.set_status(GoalStatus::Complete, None)
        .expect("conclui a meta");
    assert_eq!(goal.status, GoalStatus::Complete);
    assert_eq!(goal.progress, 100.0);

    let error = goal
        .set_status(GoalStatus::Active, None)
        .expect_err("meta concluída é terminal");
    assert!(matches!(
        error,
        PlannerError::InvalidGoalTransition {
            from: GoalStatus::Complete,
            to: GoalStatus::Active
        }
    ));
}

#[test]
fn goal_validations_reject_empty_objective_and_invalid_progress() {
    let error = Goal::new("   ").expect_err("objetivo vazio é rejeitado");
    assert!(matches!(error, PlannerError::EmptyObjective));

    let mut goal = Goal::new("Objetivo válido").expect("cria a meta");
    let error = goal
        .set_progress(140.0)
        .expect_err("progresso fora do intervalo é rejeitado");
    assert!(matches!(error, PlannerError::InvalidProgress(_)));

    let error = goal
        .set_status(GoalStatus::Blocked, None)
        .expect_err("meta bloqueada exige motivo");
    assert!(matches!(error, PlannerError::InvalidArguments { .. }));
}

#[test]
fn goal_hierarchy_rejects_cycles() {
    let mut planner = Planner::new();
    let parent = Goal::new("Meta pai").expect("cria a meta pai");
    let parent_id = parent.id;
    planner.set_goal(parent).expect("registra a meta pai");

    let mut child = Goal::new("Meta filha").expect("cria a meta filha");
    child.parent_id = Some(parent_id);
    let child_id = child.id;
    planner.set_goal(child).expect("registra a meta filha");
    assert_eq!(planner.current_goal().expect("meta atual").id, child_id);

    let mut cyclic_parent = planner.goal(parent_id).expect("meta pai existe").clone();
    cyclic_parent.parent_id = Some(child_id);
    let error = planner
        .set_goal(cyclic_parent)
        .expect_err("hierarquia cíclica é rejeitada");
    assert!(matches!(error, PlannerError::CyclicGoalHierarchy(_)));
}

#[tokio::test]
async fn tool_surface_executes_every_command() {
    let mut planner = Planner::new();

    let created = planner
        .execute_tool(
            "create_todo",
            json!({
                "title": "Investigar o proxy",
                "description": "ler os logs",
                "priority": "high",
                "tags": ["diagnóstico"]
            }),
        )
        .await
        .expect("cria a tarefa");
    let id = created["todo"]["id"]
        .as_str()
        .expect("id da tarefa")
        .to_owned();

    let updated = planner
        .execute_tool(
            "update_todo",
            json!({ "id": id, "status": "in_progress", "result": "logs lidos" }),
        )
        .await
        .expect("atualiza a tarefa");
    assert_eq!(updated["todo"]["status"], json!("in_progress"));
    assert_eq!(updated["counts"]["in_progress"], json!(1));

    let listed = planner
        .execute_tool("list_todos", json!({}))
        .await
        .expect("lista as tarefas");
    assert_eq!(listed["todos"].as_array().map(Vec::len), Some(1));

    let filtered = planner
        .execute_tool("list_todos", json!({ "status": "done" }))
        .await
        .expect("lista por estado");
    assert_eq!(filtered["todos"].as_array().map(Vec::len), Some(0));

    let plan = planner
        .execute_tool(
            "set_plan",
            json!({
                "title": "Plano da investigação",
                "steps": [
                    { "key": "a", "title": "Ler logs" },
                    { "key": "b", "title": "Corrigir", "depends_on": ["a"] }
                ]
            }),
        )
        .await
        .expect("define o plano");
    assert_eq!(plan["plan"]["steps"].as_array().map(Vec::len), Some(2));

    let goal = planner
        .execute_tool(
            "set_goal",
            json!({
                "objective": "Deixar o proxy estável",
                "criteria": ["sem erros 500"],
                "metrics": [{ "name": "erros", "target": 0, "current": 0 }]
            }),
        )
        .await
        .expect("define a meta");
    assert_eq!(goal["goal"]["objective"], json!("Deixar o proxy estável"));
    assert_eq!(goal["goal"]["status"], json!("active"));

    let progress = planner
        .execute_tool("progress", json!({ "target": "todos" }))
        .await
        .expect("reporta o progresso");
    assert_eq!(progress["counts"]["total"], json!(1));

    let goal_progress = planner
        .execute_tool("progress", json!({ "target": "goal" }))
        .await
        .expect("reporta o progresso da meta");
    assert_eq!(goal_progress["target"], json!("goal"));
}

#[tokio::test]
async fn tool_surface_rejects_unknown_tool_and_invalid_arguments() {
    let mut planner = Planner::new();

    let error = planner
        .execute_tool("unknown_tool", json!({}))
        .await
        .expect_err("ferramenta desconhecida é rejeitada");
    assert!(matches!(error, PlannerError::UnknownTool(_)));

    let error = planner
        .execute_tool("create_todo", json!({ "title": 42 }))
        .await
        .expect_err("argumentos inválidos são rejeitados");
    assert!(matches!(error, PlannerError::InvalidArguments { .. }));

    let error = planner
        .execute_tool(
            "set_plan",
            json!({
                "title": "Plano quebrado",
                "steps": [{ "key": "a", "title": "A", "depends_on": ["fantasma"] }]
            }),
        )
        .await
        .expect_err("dependência de passo inexistente é rejeitada");
    assert!(matches!(error, PlannerError::MissingStepDependency(_)));
}

#[test]
fn tool_command_serializes_with_tool_and_args() {
    let command = ToolCommand::ListTodos(novidia_planner::ListTodosArgs {
        status: Some(TodoStatus::Blocked),
    });
    let value = serde_json::to_value(&command).expect("serializa o comando");
    assert_eq!(value["tool"], json!("list_todos"));
    assert_eq!(value["args"]["status"], json!("blocked"));

    let parsed = ToolCommand::from_tool_call("list_todos", json!({ "status": "blocked" }))
        .expect("interpreta a chamada");
    assert_eq!(parsed, command);
}

#[test]
fn planner_state_persistence_round_trip() {
    let mut planner = Planner::new();
    planner
        .todos_mut()
        .create("Tarefa", None, Priority::Normal, Vec::new(), Vec::new())
        .expect("cria a tarefa");
    let mut plan = Plan::new("Plano");
    plan.add_step("Passo", None, Vec::new())
        .expect("adiciona passo");
    planner.set_plan(plan);
    planner
        .set_goal(Goal::new("Objetivo").expect("cria a meta"))
        .expect("define a meta");

    let dir = temp_dir("planner-persistence");
    let yaml_path = dir.join("planner.yaml");
    planner.save_yaml(&yaml_path).expect("salva YAML");
    let from_yaml = Planner::load_yaml(&yaml_path).expect("lê YAML");
    assert_eq!(from_yaml.todos().len(), 1);
    assert!(from_yaml.plan().is_some());
    assert_eq!(from_yaml.goals().len(), 1);

    let json_path = dir.join("planner.json");
    planner.save_json(&json_path).expect("salva JSON");
    assert_eq!(Planner::load_json(&json_path).expect("lê JSON"), planner);

    std::fs::remove_dir_all(&dir).ok();
}

#[tokio::test]
async fn workspace_loader_creates_empty_planner() {
    let dir = temp_dir("workspace");
    let planner = novidia_planner::load_workspace(&dir)
        .await
        .expect("carrega o workspace");
    assert!(planner.todos().is_empty());
    assert!(planner.plan().is_none());
    std::fs::remove_dir_all(&dir).ok();
}

#[tokio::test]
async fn goal_tool_requires_criterion_evidence_before_completion() {
    let mut planner = Planner::new();
    let created = planner.execute_tool("set_goal", serde_json::json!({
        "objective": "Validar a mudança",
        "criteria": ["Testes passaram"]
    })).await.expect("cria meta");
    let id = created["goal"]["id"].as_str().expect("id");
    let criterion = created["goal"]["criteria"][0]["id"].as_str().expect("critério");
    let mut update = serde_json::json!({
        "id": id,
        "objective": "",
        "status": "complete"
    });
    assert!(planner.execute_tool("set_goal", update.clone()).await.is_err());
    update["criterion_evidence"] = serde_json::json!({(criterion): "23 testes passaram"});
    let completed = planner.execute_tool("set_goal", update).await.expect("conclui meta");
    assert_eq!(completed["goal"]["criteria"][0]["evidence"], "23 testes passaram");
}
