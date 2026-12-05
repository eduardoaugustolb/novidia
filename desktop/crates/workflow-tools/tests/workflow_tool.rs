//! Testes de comportamento da tool `workflow`.

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use novidia_agent::{CancellationToken, Tool, ToolContext, ToolRegistry};
use novidia_team::TeamError;
use novidia_team::subagent::{SubagentOutput, SubagentRequest, SubagentRunner};
use novidia_workflow_tools::{
    BackgroundStatus, SubagentWorkflowExecutor, TeamWorkflowExecutor, WorkflowError,
    WorkflowExecutor, WorkflowOutcome, WorkflowRequest, WorkflowTool, WorkflowToolConfig,
};
use serde_json::{Value, json};

/// Executor que devolve um resultado fixo.
struct StaticExecutor {
    result: Result<WorkflowOutcome, WorkflowError>,
}

#[async_trait]
impl WorkflowExecutor for StaticExecutor {
    fn script_contract(&self) -> &str {
        "A fixed script."
    }

    async fn execute(&self, _request: WorkflowRequest) -> Result<WorkflowOutcome, WorkflowError> {
        self.result.clone()
    }
}

/// Executor que só termina quando a execução é cancelada.
struct PendingExecutor {
    started: Arc<tokio::sync::Notify>,
}

#[async_trait]
impl WorkflowExecutor for PendingExecutor {
    fn script_contract(&self) -> &str {
        "A pending script."
    }

    async fn execute(&self, request: WorkflowRequest) -> Result<WorkflowOutcome, WorkflowError> {
        self.started.notify_one();
        request.cancel.cancelled().await;
        Err(WorkflowError::cancelled(Some("cancelled by the executor")))
    }
}

/// Executor que avisa o teste quando a execução foi cancelada.
struct SignallingExecutor {
    observed: Arc<tokio::sync::Notify>,
}

#[async_trait]
impl WorkflowExecutor for SignallingExecutor {
    fn script_contract(&self) -> &str {
        "A pending script."
    }

    async fn execute(&self, request: WorkflowRequest) -> Result<WorkflowOutcome, WorkflowError> {
        request.cancel.cancelled().await;
        self.observed.notify_one();
        Err(WorkflowError::cancelled(Some("cancelled by the executor")))
    }
}

/// Subagente falso que devolve um texto e guarda a última tarefa recebida.
#[derive(Default)]
struct FakeRunner {
    fail: bool,
    tasks: std::sync::Mutex<Vec<String>>,
}

#[async_trait]
impl SubagentRunner for FakeRunner {
    async fn run(&self, request: SubagentRequest) -> Result<SubagentOutput, TeamError> {
        if self.fail {
            return Err(TeamError::Execution("the subagent exploded".to_owned()));
        }
        if let Ok(mut tasks) = self.tasks.lock() {
            tasks.push(request.task.clone());
        }
        Ok(SubagentOutput {
            text: format!("done:{}", request.id),
            structured: None,
            tool_calls: Vec::new(),
        })
    }
}

fn arguments() -> Value {
    json!({
        "script": "return 1",
        "meta": { "name": "audit", "description": "audits the repository" }
    })
}

fn context() -> ToolContext {
    ToolContext::new("call-1", CancellationToken::new())
}

fn text_of(output: &novidia_agent::ToolOutput) -> String {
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

async fn wait_for_background(tool: &WorkflowTool, run_id: &str) -> BackgroundStatus {
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let Some(status) = tool.background_status(run_id)
                && status != BackgroundStatus::Running
            {
                return status;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap_or(BackgroundStatus::Running)
}

#[tokio::test]
async fn foreground_run_returns_the_structured_result() {
    let executor = Arc::new(StaticExecutor {
        result: Ok(WorkflowOutcome {
            value: json!({ "findings": [1, 2] }),
            agents_started: 7,
            phases: Vec::new(),
            logs: Vec::new(),
        }),
    });
    let tool = WorkflowTool::new(executor);

    let output = tool
        .execute(arguments(), context())
        .await
        .expect("the workflow should succeed");

    let rendered = text_of(&output);
    let metadata = output.metadata;
    assert_eq!(metadata.get("kind"), Some(&json!("foreground")));
    assert_eq!(metadata.get("agentsStarted"), Some(&json!(7)));
    assert_eq!(metadata.get("result"), Some(&json!({ "findings": [1, 2] })));
    assert!(metadata.get("runId").is_some());

    assert!(rendered.contains("workflow \"audit\" completed (7 agents)."));
    assert!(rendered.contains("\"findings\""));
}

#[tokio::test]
async fn oversized_results_are_truncated_with_a_notice() {
    let executor = Arc::new(StaticExecutor {
        result: Ok(WorkflowOutcome::new(json!({ "blob": "x".repeat(500) }))),
    });
    let tool = WorkflowTool::with_config(
        executor,
        WorkflowToolConfig::default().with_max_result_chars(40),
    );

    let output = tool
        .execute(arguments(), context())
        .await
        .expect("the workflow should succeed");

    let rendered = text_of(&output);
    assert!(rendered.contains("[truncated:"));
    assert!(rendered.chars().count() < 400);
    // O valor estruturado continua completo para o runtime.
    assert_eq!(
        output.metadata.get("result"),
        Some(&json!({ "blob": "x".repeat(500) }))
    );
}

#[tokio::test]
async fn executor_failures_become_tool_errors() {
    let executor = Arc::new(StaticExecutor {
        result: Err(WorkflowError::run_failed("script threw: boom")),
    });
    let tool = WorkflowTool::new(executor);

    let error = tool
        .execute(arguments(), context())
        .await
        .expect_err("the workflow should fail");

    assert!(
        error
            .message
            .contains("workflow run failed: script threw: boom")
    );
}

#[tokio::test]
async fn cancelling_the_tool_cancels_the_run() {
    let started = Arc::new(tokio::sync::Notify::new());
    let tool = WorkflowTool::new(Arc::new(PendingExecutor {
        started: Arc::clone(&started),
    }));
    let cancellation = CancellationToken::new();
    let context = ToolContext::new("call-1", cancellation.clone());

    let handle = tokio::spawn(async move { tool.execute(arguments(), context).await });

    // Sem `sleep`: o teste espera o executor começar e só então cancela.
    started.notified().await;
    cancellation.cancel();
    let error = handle
        .await
        .expect("the task should join")
        .expect_err("the workflow should be cancelled");

    assert!(error.message.contains("workflow run was cancelled"));
}

#[tokio::test]
async fn the_schema_exposes_the_orchestration_parameters() {
    let tool = WorkflowTool::new(Arc::new(StaticExecutor {
        result: Ok(WorkflowOutcome::new(Value::Null)),
    }));

    assert_eq!(tool.name(), "workflow");
    let schema = tool.parameters_schema();
    assert_eq!(schema.get("type"), Some(&json!("object")));
    let required = schema.get("required").and_then(Value::as_array);
    assert!(required.is_some_and(|items| items.contains(&json!("script"))));
    assert!(required.is_some_and(|items| items.contains(&json!("meta"))));
    let properties = schema.get("properties").and_then(Value::as_object);
    assert!(properties.is_some_and(|items| items.contains_key("args")));
    assert!(properties.is_some_and(|items| items.contains_key("run_in_background")));
    assert!(tool.description().contains("orchestration script"));

    let disabled = WorkflowTool::with_config(
        Arc::new(StaticExecutor {
            result: Ok(WorkflowOutcome::new(Value::Null)),
        }),
        WorkflowToolConfig::default().with_run_in_background(false),
    );
    let schema = disabled.parameters_schema();
    let properties = schema.get("properties").and_then(Value::as_object);
    assert!(!properties.is_some_and(|items| items.contains_key("run_in_background")));

    let error = disabled
        .execute(
            json!({
                "script": "return 1",
                "meta": { "name": "audit", "description": "d" },
                "run_in_background": true
            }),
            context(),
        )
        .await
        .expect_err("the background flag is disabled");
    assert!(error.message.contains("run_in_background is disabled"));
}

#[tokio::test]
async fn register_tools_registers_the_tool_once() {
    let tool = WorkflowTool::new(Arc::new(StaticExecutor {
        result: Ok(WorkflowOutcome::new(Value::Null)),
    }));
    let registry = ToolRegistry::new();

    let registered = tool
        .register_tools(&registry)
        .expect("the tool should be registered");
    assert_eq!(registered, 1);
    assert!(registry.get("workflow").is_some());

    let error = tool
        .register_tools(&registry)
        .expect_err("the duplicate registration should fail");
    assert!(error.message.contains("already registered"));
}

#[tokio::test]
async fn invalid_meta_is_reported_to_the_model() {
    let tool = WorkflowTool::new(Arc::new(StaticExecutor {
        result: Ok(WorkflowOutcome::new(Value::Null)),
    }));

    let error = tool
        .execute(
            json!({
                "script": "return 1",
                "meta": { "name": "", "description": "d", "unexpected": true }
            }),
            context(),
        )
        .await
        .expect_err("the meta is invalid");

    assert!(
        error
            .message
            .contains("meta.name must be a non-empty string")
    );
    assert!(
        error
            .message
            .contains("meta.unexpected is not a recognized field")
    );
}

#[tokio::test]
async fn background_runs_settle_and_can_be_cancelled() {
    let observed = Arc::new(tokio::sync::Notify::new());
    let tool = WorkflowTool::new(Arc::new(SignallingExecutor {
        observed: Arc::clone(&observed),
    }));

    let output = tool
        .execute(
            json!({
                "script": "return 1",
                "meta": { "name": "audit", "description": "d" },
                "run_in_background": true
            }),
            context(),
        )
        .await
        .expect("the background call should be accepted");

    assert_eq!(output.metadata.get("kind"), Some(&json!("background")));
    let run_id = output
        .metadata
        .get("runId")
        .and_then(Value::as_str)
        .expect("the background call returns a run id")
        .to_owned();
    assert!(text_of(&output).contains("started in the background"));

    assert!(tool.cancel_background(&run_id));
    observed.notified().await;
    let status = wait_for_background(&tool, &run_id).await;
    assert_eq!(status, BackgroundStatus::Cancelled);
    assert!(!tool.cancel_background("run-unknown"));
}

#[tokio::test]
async fn the_team_executor_runs_the_script_document() {
    let runner = Arc::new(FakeRunner {
        fail: false,
        ..FakeRunner::default()
    });
    let steps = Arc::new(SubagentWorkflowExecutor::new(
        Arc::clone(&runner) as Arc<dyn SubagentRunner>
    ));
    let executor = Arc::new(TeamWorkflowExecutor::new(steps));
    let tool = WorkflowTool::new(executor);

    let output = tool
        .execute(
            json!({
                "script": json!({
                    "phases": [{
                        "title": "Scan",
                        "steps": [
                            { "id": "s1", "prompt": "look at the first file" },
                            { "id": "s2", "prompt": "look at the second file" }
                        ]
                    }],
                    "return": { "step": "s1" }
                })
                .to_string(),
                "meta": { "name": "audit", "description": "audits the repository" },
                "args": { "files": ["a.ts"] }
            }),
            context(),
        )
        .await
        .expect("the workflow should succeed");

    assert_eq!(output.metadata.get("agentsStarted"), Some(&json!(2)));
    assert_eq!(output.metadata.get("result"), Some(&json!("done:s1")));

    // O `args` da chamada chega ao prompt da etapa de agente.
    let tasks = runner.tasks.lock().expect("the runner records the tasks");
    assert!(tasks.iter().all(|task| task.contains("\"files\":[")));
}

#[tokio::test]
async fn a_failing_step_fails_the_workflow() {
    let steps = Arc::new(SubagentWorkflowExecutor::new(Arc::new(FakeRunner {
        fail: true,
        ..FakeRunner::default()
    })));
    let executor = Arc::new(TeamWorkflowExecutor::new(steps));
    let tool = WorkflowTool::new(executor);

    let error = tool
        .execute(
            json!({
                "script": json!({
                    "phases": [{
                        "title": "Scan",
                        "steps": [{ "id": "s1", "prompt": "look at the first file" }]
                    }]
                })
                .to_string(),
                "meta": { "name": "audit", "description": "audits the repository" }
            }),
            context(),
        )
        .await
        .expect_err("the step fails");

    assert!(error.message.contains("workflow run failed"));
    assert!(error.message.contains("the subagent exploded"));
}
