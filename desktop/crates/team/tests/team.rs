use std::sync::Arc;

use async_trait::async_trait;
use novidia_team::{
    AccessScope, AgentExecutor, AgentId, AgentOutput, AgentRequest, AgentSpec, TaskRequest,
    TaskStatus, Team,
};

struct EchoExecutor;

#[async_trait]
impl AgentExecutor for EchoExecutor {
    async fn execute(&self, request: AgentRequest) -> Result<AgentOutput, novidia_team::TeamError> {
        Ok(AgentOutput {
            text: format!("{}:{}", request.role, request.task),
            structured: None,
            tool_calls: vec![],
        })
    }
}

fn build_team() -> Team {
    let mut team = Team::new("squad");
    team.add_agent(
        AgentSpec::new(AgentId::new("ana"), "Ana", "reviewer")
            .with_model("fast-model")
            .with_scope(AccessScope::ReadOnly),
    )
    .expect("ana");
    team.add_agent(
        AgentSpec::new(AgentId::new("bruno"), "Bruno", "builder").with_scope(AccessScope::Write {
            paths: vec!["/workspace".into()],
        }),
    )
    .expect("bruno");
    team
}

#[tokio::test]
async fn team_distributes_tasks_by_role_and_aggregates_results() {
    let mut team = build_team();
    let tasks = vec![
        TaskRequest::new("t1", "revisar código").with_role("reviewer"),
        TaskRequest::new("t2", "implementar").with_role("builder"),
    ];

    let assignments = team.distribute(&tasks).expect("distribuição");
    assert_eq!(assignments.len(), 2);
    assert_eq!(assignments[0].agent_id, AgentId::new("ana"));
    assert_eq!(assignments[1].agent_id, AgentId::new("bruno"));
    assert_eq!(assignments[0].model.as_deref(), Some("fast-model"));

    // A execução distribui de novo: usa uma equipe nova para não colidir com
    // o quadro já preenchido pela distribuição anterior.
    let mut executing = build_team();
    let report = executing
        .execute(Arc::new(EchoExecutor), &tasks, Vec::new())
        .await
        .expect("execução da equipe");

    assert_eq!(report.successes, 2);
    assert_eq!(report.failures, 0);
    assert_eq!(report.results.len(), 2);
    assert!(report.summary.contains("revisar código"));
    assert_eq!(report.by_agent.len(), 2);
    assert_eq!(
        executing.tasks.get("t1").map(|task| task.status),
        Some(TaskStatus::Completed)
    );
}

#[test]
fn distribution_respects_access_scope() {
    let mut team = build_team();
    let tasks = vec![
        TaskRequest::new("t1", "gravar")
            .with_role("reviewer")
            .with_write_scopes(vec!["/workspace/arquivo.txt".into()]),
    ];

    let error = team.distribute(&tasks).expect_err("escopo insuficiente");
    assert!(matches!(error, novidia_team::TeamError::ScopeDenied { .. }));
}

#[test]
fn distribution_rejects_unknown_role() {
    let mut team = build_team();
    let tasks = vec![TaskRequest::new("t1", "tarefa").with_role("arquiteto")];
    let error = team.distribute(&tasks).expect_err("sem agente");
    assert!(matches!(
        error,
        novidia_team::TeamError::NoAgentAvailable { .. }
    ));
}

#[test]
fn duplicate_agents_are_rejected() {
    let mut team = build_team();
    let error = team
        .add_agent(AgentSpec::new(AgentId::new("ana"), "Outra Ana", "reviewer"))
        .expect_err("duplicado");
    assert!(matches!(error, novidia_team::TeamError::DuplicateAgent(_)));
}

#[test]
fn task_revision_is_checked() {
    let mut team = build_team();
    let mut task = novidia_team::TeamTask::new("t1", "assunto", "descrição");
    task.revision = 3;
    team.add_task(task).expect("tarefa");

    let error = team
        .complete_task("t1", 1, TaskStatus::Completed)
        .expect_err("revisão divergente");
    assert!(matches!(
        error,
        novidia_team::TeamError::TaskRevisionMismatch { .. }
    ));

    team.complete_task("t1", 3, TaskStatus::Completed)
        .expect("conclusão");
    assert_eq!(
        team.tasks.get("t1").map(|task| task.status),
        Some(TaskStatus::Completed)
    );
}

#[test]
fn blocked_tasks_are_not_ready() {
    let mut team = build_team();
    team.add_task(novidia_team::TeamTask::new("t1", "primeira", ""))
        .expect("t1");
    let mut second = novidia_team::TeamTask::new("t2", "segunda", "");
    second.blocked_by = vec!["t1".into()];
    team.add_task(second).expect("t2");

    assert!(!team.is_ready("t2"));
    team.complete_task("t1", 0, TaskStatus::Completed)
        .expect("conclusão");
    assert!(team.is_ready("t2"));
}

#[test]
fn team_round_trips_through_yaml() {
    let team = build_team();
    let encoded = team.to_yaml().expect("YAML");
    let decoded = Team::from_yaml(&encoded).expect("equipe recarregada");
    assert_eq!(decoded.agents.len(), 2);
    assert_eq!(decoded.agents[0].role, "reviewer");
}
