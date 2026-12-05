use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use novidia_team::{
    BranchCase, Condition, StepKind, StepOutput, StepStatus, Workflow, WorkflowExecutor,
    WorkflowStatus, WorkflowStep,
};

struct FakeExecutor {
    attempts: AtomicU32,
    fail_times: u32,
}

#[async_trait::async_trait]
impl WorkflowExecutor for FakeExecutor {
    async fn execute_step(
        &self,
        step: &WorkflowStep,
        _context: &novidia_team::WorkflowContext,
    ) -> Result<StepOutput, novidia_team::TeamError> {
        let attempt = self.attempts.fetch_add(1, Ordering::SeqCst) + 1;
        if attempt <= self.fail_times {
            return Err(novidia_team::TeamError::Execution(format!(
                "falha simulada em {}",
                step.id
            )));
        }
        Ok(StepOutput::value(serde_json::json!({ "step": step.id })))
    }
}

#[test]
fn topological_order_respects_dependencies() {
    let mut workflow = Workflow::new("build");
    workflow
        .add_step(WorkflowStep::new(
            "compile",
            StepKind::Agent {
                role: "builder".into(),
                prompt: "compilar".into(),
            },
        ))
        .expect("compile");
    workflow
        .add_step(
            WorkflowStep::new(
                "test",
                StepKind::Tool {
                    tool: "cargo".into(),
                    arguments: serde_json::json!({"args": ["test"]}),
                },
            )
            .with_dependencies(["compile"]),
        )
        .expect("test");
    workflow
        .add_step(
            WorkflowStep::new(
                "publish",
                StepKind::Agent {
                    role: "releaser".into(),
                    prompt: "publicar".into(),
                },
            )
            .with_dependencies(["test"]),
        )
        .expect("publish");

    let order = workflow.topological_order().expect("ordem topológica");
    assert_eq!(order, vec!["compile", "test", "publish"]);
}

#[test]
fn cycle_is_detected() {
    let mut workflow = Workflow::new("cycle");
    workflow
        .add_step(WorkflowStep::new(
            "a",
            StepKind::Agent {
                role: "x".into(),
                prompt: "a".into(),
            },
        ))
        .expect("a");
    // `b` depende de `a`; depois injetamos a dependência inversa para formar
    // o ciclo sem depender da ordem de inserção.
    workflow
        .add_step(
            WorkflowStep::new(
                "b",
                StepKind::Agent {
                    role: "x".into(),
                    prompt: "b".into(),
                },
            )
            .with_dependencies(["a"]),
        )
        .expect("b");
    workflow.steps[0].depends_on.push("b".into());

    let error = workflow.topological_order().expect_err("ciclo esperado");
    assert!(matches!(error, novidia_team::TeamError::WorkflowCycle(_)));
}

#[tokio::test]
async fn step_is_retried_until_success() {
    let mut workflow = Workflow::new("retry");
    workflow
        .add_step(
            WorkflowStep::new(
                "flaky",
                StepKind::Agent {
                    role: "worker".into(),
                    prompt: "tentar".into(),
                },
            )
            .with_retries(3, Duration::ZERO),
        )
        .expect("step");

    let executor = Arc::new(FakeExecutor {
        attempts: AtomicU32::new(0),
        fail_times: 2,
    });
    let report = workflow.run(executor).await.expect("relatório do workflow");

    assert_eq!(report.status, WorkflowStatus::Completed);
    let step = report.step("flaky").expect("relatório da etapa");
    assert_eq!(step.status, StepStatus::Completed);
    assert_eq!(step.attempts, 3);
}

#[tokio::test]
async fn failed_step_after_retries_is_reported() {
    let mut workflow = Workflow::new("failure");
    workflow
        .add_step(
            WorkflowStep::new(
                "always-fails",
                StepKind::Agent {
                    role: "worker".into(),
                    prompt: "falhar".into(),
                },
            )
            .with_retries(2, Duration::ZERO),
        )
        .expect("step");

    let executor = Arc::new(FakeExecutor {
        attempts: AtomicU32::new(0),
        fail_times: 5,
    });
    let report = workflow.run(executor).await.expect("relatório");

    assert_eq!(report.status, WorkflowStatus::Failed);
    let step = report.step("always-fails").expect("relatório da etapa");
    assert_eq!(step.status, StepStatus::Failed);
    assert_eq!(step.attempts, 2);
    assert!(step.error.is_some());
}

struct BranchExecutor;

#[async_trait::async_trait]
impl WorkflowExecutor for BranchExecutor {
    async fn execute_step(
        &self,
        step: &WorkflowStep,
        _context: &novidia_team::WorkflowContext,
    ) -> Result<StepOutput, novidia_team::TeamError> {
        match &step.kind {
            StepKind::Branch { .. } => Ok(StepOutput::branch("yes")),
            _ => Ok(StepOutput::value(serde_json::json!("done"))),
        }
    }
}

#[tokio::test]
async fn conditional_branch_skips_the_other_path() {
    let mut workflow = Workflow::new("branch");
    workflow
        .add_step(WorkflowStep::new(
            "decide",
            StepKind::Branch {
                cases: vec![BranchCase {
                    when: Condition::Equals {
                        key: "gate".into(),
                        value: serde_json::json!("go"),
                    },
                    target: "yes".into(),
                }],
                default_target: Some("no".into()),
            },
        ))
        .expect("decide");
    workflow
        .add_step(
            WorkflowStep::new(
                "yes",
                StepKind::Agent {
                    role: "worker".into(),
                    prompt: "caminho sim".into(),
                },
            )
            .with_dependencies(["decide"]),
        )
        .expect("yes");
    workflow
        .add_step(
            WorkflowStep::new(
                "no",
                StepKind::Agent {
                    role: "worker".into(),
                    prompt: "caminho não".into(),
                },
            )
            .with_dependencies(["decide"]),
        )
        .expect("no");

    let report = workflow
        .run(Arc::new(BranchExecutor))
        .await
        .expect("relatório");

    assert_eq!(
        report.step("yes").map(|s| s.status),
        Some(StepStatus::Completed)
    );
    assert_eq!(
        report.step("no").map(|s| s.status),
        Some(StepStatus::Skipped)
    );
}

#[tokio::test]
async fn conditional_step_is_skipped_when_condition_is_false() {
    let mut workflow = Workflow::new("conditional");
    workflow
        .add_step(
            WorkflowStep::new(
                "optional",
                StepKind::Agent {
                    role: "worker".into(),
                    prompt: "opcional".into(),
                },
            )
            .with_condition(Condition::Equals {
                key: "last".into(),
                value: serde_json::json!("nunca"),
            }),
        )
        .expect("step");

    let report = workflow
        .run(Arc::new(FakeExecutor {
            attempts: AtomicU32::new(0),
            fail_times: 0,
        }))
        .await
        .expect("relatório");

    assert_eq!(
        report.step("optional").map(|step| step.status),
        Some(StepStatus::Skipped)
    );
}

#[test]
fn workflow_round_trips_through_yaml() {
    let yaml = r#"
name: pipeline
steps:
  - id: build
    kind:
      kind: agent
      role: builder
      prompt: compile
  - id: test
    depends_on: [build]
    kind:
      kind: tool
      tool: cargo
"#;
    let workflow = Workflow::from_yaml(yaml).expect("workflow do YAML");
    assert_eq!(workflow.steps.len(), 2);
    assert_eq!(
        workflow.topological_order().expect("ordem"),
        vec!["build", "test"]
    );

    let encoded = workflow.to_yaml().expect("YAML");
    let decoded = Workflow::from_yaml(&encoded).expect("workflow recarregado");
    assert_eq!(decoded.name, workflow.name);
}
