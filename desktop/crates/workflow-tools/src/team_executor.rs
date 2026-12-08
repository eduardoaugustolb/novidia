//! Executor padrão: roda o script no grafo de etapas do `novidia-team`.
//!
//! O script do modelo é um documento JSON com fases e etapas. O documento é
//! traduzido para [`novidia_team::workflow::Workflow`] e executado pelo
//! executor de etapas do runtime; o resultado da execução vira o resultado
//! estruturado da tool.

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use novidia_agent::{CancellationToken, ToolContext, ToolRegistry};
use novidia_team::cancel::CancelToken;
use novidia_team::context::ContextItem;
use novidia_team::subagent::{SubagentOutput, SubagentRequest, SubagentRunner};
use novidia_team::workflow::{
    StepKind, StepOutput, StepStatus as TeamStepStatus, Workflow, WorkflowContext,
    WorkflowExecutor as TeamStepExecutor, WorkflowStatus, WorkflowStep,
};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::error::WorkflowError;
use crate::executor::WorkflowExecutor;
use crate::types::{
    PhaseOutcome, PhaseStatus, StepOutcome, StepStatus, WorkflowOutcome, WorkflowRequest,
};

/// Contrato do dialeto aceito por [`TeamWorkflowExecutor`], mostrado ao modelo.
pub const TEAM_SCRIPT_CONTRACT: &str = "\
The script is a JSON document:
- `phases`: array of `{ \"title\": string, \"detail\"?: string, \"steps\": [...] }`. Phases group steps for progress reporting and impose no execution order.
- `steps`: array of steps. Agent step: `{ \"id\": string, \"prompt\": string, \"role\"?: string, \"depends_on\"?: string[], \"max_attempts\"?: integer }`. Tool step: `{ \"id\": string, \"kind\": \"tool\", \"tool\": string, \"arguments\"?: object }`. Steps without dependencies run concurrently; a dependency must name a step declared before it.
- `return`: `{ \"step\": \"<id>\" }` selects which step output the tool returns; without it the last completed step output is returned.
- `args`: the tool call's `args` input is appended to every agent step prompt as a JSON context line (`Workflow context: {...}`).";

/// Documento do script, na forma JSON.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ScriptDocument {
    /// Fases do workflow.
    #[serde(default)]
    phases: Vec<DocumentPhase>,
    /// Escolha da etapa cujo valor é retornado.
    #[serde(default, rename = "return")]
    return_step: Option<ReturnSelection>,
}

/// Fase do documento.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct DocumentPhase {
    /// Título da fase.
    title: String,
    /// Descrição curta da fase.
    #[serde(default)]
    detail: Option<String>,
    /// Etapas da fase.
    #[serde(default)]
    steps: Vec<DocumentStep>,
}

/// Etapa do documento.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct DocumentStep {
    /// Identificador da etapa.
    id: String,
    /// Tipo da etapa: `agent` (padrão) ou `tool`.
    #[serde(default)]
    kind: Option<String>,
    /// Papel do agente, para etapas de agente.
    #[serde(default)]
    role: Option<String>,
    /// Instrução enviada ao subagente, para etapas de agente.
    #[serde(default)]
    prompt: Option<String>,
    /// Nome da tool, para etapas de tool.
    #[serde(default)]
    tool: Option<String>,
    /// Argumentos da tool, para etapas de tool.
    #[serde(default)]
    arguments: Option<Value>,
    /// Etapas que precisam concluir antes desta.
    #[serde(default)]
    depends_on: Vec<String>,
    /// Número máximo de tentativas.
    #[serde(default)]
    max_attempts: Option<u32>,
}

/// Seleção da etapa retornada.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ReturnSelection {
    /// Identificador da etapa.
    step: String,
}

/// Executor que roda o script no grafo de etapas do `novidia-team`.
pub struct TeamWorkflowExecutor {
    steps: Arc<dyn TeamStepExecutor>,
}

impl TeamWorkflowExecutor {
    /// Cria o executor sobre um executor de etapas do runtime.
    #[must_use]
    pub fn new(steps: Arc<dyn TeamStepExecutor>) -> Self {
        Self { steps }
    }
}

#[async_trait]
impl WorkflowExecutor for TeamWorkflowExecutor {
    fn script_contract(&self) -> &str {
        TEAM_SCRIPT_CONTRACT
    }

    async fn execute(&self, request: WorkflowRequest) -> Result<WorkflowOutcome, WorkflowError> {
        let document = parse_document(&request.script)?;
        let workflow = build_workflow(&request.meta.name, &document, request.args.as_ref())?;

        if let Some(progress) = request.progress.clone() {
            for phase in &document.phases {
                progress.phase(&phase.title).await;
            }
        }

        let cancel = CancelToken::new();
        let report = tokio::select! {
            report = workflow.run_with(Arc::clone(&self.steps), Some(&cancel)) => {
                report.map_err(|error| WorkflowError::run_failed(error.to_string()))?
            }
            _ = request.cancel.cancelled() => {
                cancel.cancel();
                return Err(WorkflowError::cancelled(Some("workflow cancelled")));
            }
        };

        if report.status == WorkflowStatus::Cancelled {
            return Err(WorkflowError::cancelled(Some("workflow cancelled")));
        }

        let outcome = build_outcome(&document, &report);
        if report.status == WorkflowStatus::Failed {
            let details: Vec<String> = outcome
                .phases
                .iter()
                .flat_map(|phase| phase.steps.iter())
                .filter_map(|step| {
                    step.error
                        .as_ref()
                        .map(|error| format!("{}: {error}", step.id))
                })
                .collect();
            return Err(WorkflowError::run_failed(if details.is_empty() {
                "one or more steps failed".to_owned()
            } else {
                details.join("; ")
            }));
        }

        if let Some(progress) = request.progress.clone() {
            for phase in &document.phases {
                let detail = phase
                    .detail
                    .as_deref()
                    .map(|detail| format!(" ({detail})"))
                    .unwrap_or_default();
                progress
                    .log(&format!(
                        "phase \"{}\"{detail} finished with {} step(s)",
                        phase.title,
                        outcome
                            .phases
                            .iter()
                            .find(|candidate| candidate.title == phase.title)
                            .map_or(0, |candidate| candidate.steps.len())
                    ))
                    .await;
            }
        }

        Ok(outcome)
    }
}

/// Lê o documento do script.
fn parse_document(script: &str) -> Result<ScriptDocument, WorkflowError> {
    serde_json::from_str(script).map_err(|error| {
        WorkflowError::script_parse(format!("workflow script does not parse: {error}"))
    })
}

/// Traduz o documento para o grafo de etapas do `novidia-team`.
///
/// O `args` da chamada entra como uma linha de contexto no prompt de cada
/// etapa de agente, para que o script receba a entrada do modelo.
fn build_workflow(
    name: &str,
    document: &ScriptDocument,
    args: Option<&Value>,
) -> Result<Workflow, WorkflowError> {
    let mut workflow = Workflow::new(name.to_owned());
    for phase in &document.phases {
        for step in &phase.steps {
            let kind = match step.kind.as_deref() {
                None | Some("agent") => StepKind::Agent {
                    role: step.role.clone().unwrap_or_else(|| "workflow".to_owned()),
                    prompt: match step.prompt.as_deref() {
                        Some(prompt) if !prompt.is_empty() => match args {
                            Some(args) => format!(
                                "{prompt}\n\nWorkflow context: {}",
                                serde_json::to_string(args).unwrap_or_else(|_| args.to_string())
                            ),
                            None => prompt.to_owned(),
                        },
                        _ => {
                            return Err(WorkflowError::invalid_argument(format!(
                                "step \"{}\" requires a non-empty prompt",
                                step.id
                            )));
                        }
                    },
                },
                Some("tool") => StepKind::Tool {
                    tool: match step.tool.as_deref() {
                        Some(tool) if !tool.is_empty() => tool.to_owned(),
                        _ => {
                            return Err(WorkflowError::invalid_argument(format!(
                                "step \"{}\" requires a tool name",
                                step.id
                            )));
                        }
                    },
                    arguments: step.arguments.clone().unwrap_or_else(|| json!({})),
                },
                Some(other) => {
                    return Err(WorkflowError::invalid_argument(format!(
                        "step \"{}\" has an unsupported kind \"{other}\" (agent, tool)",
                        step.id
                    )));
                }
            };

            let workflow_step = WorkflowStep {
                id: step.id.clone(),
                name: step.id.clone(),
                depends_on: step.depends_on.clone(),
                max_attempts: step.max_attempts.unwrap_or(1).max(1),
                retry_delay: Duration::ZERO,
                when: None,
                kind,
            };
            workflow
                .add_step(workflow_step)
                .map_err(|error| WorkflowError::run_failed(error.to_string()))?;
        }
    }
    Ok(workflow)
}

/// Traduz o relatório do `novidia-team` para o resultado da tool.
fn build_outcome(
    document: &ScriptDocument,
    report: &novidia_team::workflow::WorkflowReport,
) -> WorkflowOutcome {
    let mut agents_started = 0usize;
    let mut phases = Vec::new();

    for phase in &document.phases {
        let mut steps = Vec::new();
        let mut phase_agents = 0usize;
        let mut failed = false;
        let mut cancelled = false;
        let mut completed = 0usize;

        for step in &phase.steps {
            let Some(entry) = report.step(&step.id) else {
                continue;
            };
            let is_agent = matches!(step.kind.as_deref(), None | Some("agent"));
            if is_agent && entry.attempts > 0 {
                phase_agents += 1;
            }
            match entry.status {
                TeamStepStatus::Completed => completed += 1,
                TeamStepStatus::Failed => failed = true,
                TeamStepStatus::Cancelled => cancelled = true,
                TeamStepStatus::Skipped => {}
            }
            steps.push(StepOutcome {
                id: step.id.clone(),
                status: map_step_status(entry.status),
                output: entry.output.clone(),
                error: entry.error.clone(),
            });
        }

        agents_started += phase_agents;
        let status = if failed {
            PhaseStatus::Failed
        } else if cancelled {
            PhaseStatus::Cancelled
        } else if completed == steps.len() && !steps.is_empty() {
            PhaseStatus::Completed
        } else {
            PhaseStatus::Skipped
        };

        phases.push(PhaseOutcome {
            title: phase.title.clone(),
            status,
            agents_started: phase_agents,
            steps,
        });
    }

    let value = select_value(document, report);

    WorkflowOutcome {
        value,
        agents_started,
        phases,
        logs: Vec::new(),
    }
}

fn map_step_status(status: TeamStepStatus) -> StepStatus {
    match status {
        TeamStepStatus::Completed => StepStatus::Completed,
        TeamStepStatus::Failed => StepStatus::Failed,
        TeamStepStatus::Skipped => StepStatus::Skipped,
        TeamStepStatus::Cancelled => StepStatus::Cancelled,
    }
}

fn select_value(
    document: &ScriptDocument,
    report: &novidia_team::workflow::WorkflowReport,
) -> Value {
    if let Some(selection) = &document.return_step
        && let Some(entry) = report.step(&selection.step)
        && let Some(output) = &entry.output
    {
        return output.clone();
    }

    report
        .steps
        .iter()
        .rev()
        .find_map(|entry| entry.output.clone())
        .unwrap_or(Value::Null)
}

/// Executor de etapas que delega as etapas de agente a um
/// [`novidia_team::SubagentRunner`] e as etapas de tool ao registro de tools
/// do agente.
pub struct SubagentWorkflowExecutor {
    runner: Arc<dyn SubagentRunner>,
    tools: ToolRegistry,
}

impl SubagentWorkflowExecutor {
    /// Cria o executor sem acesso a tools (só etapas de agente).
    #[must_use]
    pub fn new(runner: Arc<dyn SubagentRunner>) -> Self {
        Self {
            runner,
            tools: ToolRegistry::new(),
        }
    }

    /// Cria o executor com acesso ao registro de tools do agente.
    #[must_use]
    pub fn with_tools(runner: Arc<dyn SubagentRunner>, tools: ToolRegistry) -> Self {
        Self { runner, tools }
    }
}

#[async_trait]
impl TeamStepExecutor for SubagentWorkflowExecutor {
    async fn execute_step(
        &self,
        step: &WorkflowStep,
        _context: &WorkflowContext,
    ) -> Result<StepOutput, novidia_team::TeamError> {
        match &step.kind {
            StepKind::Agent { role, prompt } => {
                let request = SubagentRequest {
                    id: step.id.clone(),
                    name: role.clone(),
                    task: prompt.clone(),
                    model: None,
                    system_prompt: None,
                    context: Vec::<ContextItem>::new(),
                    output_schema: None,
                    max_depth: None,
                    cancel: CancelToken::new(),
                };
                let output: SubagentOutput = self.runner.run(request).await?;
                let value = match output.structured {
                    Some(structured) => structured,
                    None => json!(output.text),
                };
                Ok(StepOutput::value(value))
            }
            StepKind::Tool {
                tool: name,
                arguments,
            } => {
                let tool = self.tools.get(name).ok_or_else(|| {
                    novidia_team::TeamError::Execution(format!("unknown tool \"{name}\""))
                })?;
                let context = ToolContext::new(step.id.clone(), CancellationToken::new());
                let output = tool
                    .execute(arguments.clone(), context)
                    .await
                    .map_err(|error| novidia_team::TeamError::Execution(error.message))?;
                let value = if output.metadata.is_empty() {
                    json!(render_text(&output.content))
                } else {
                    Value::Object(output.metadata)
                };
                Ok(StepOutput::value(value))
            }
            StepKind::Branch { .. } => Err(novidia_team::TeamError::Execution(
                "branch steps are not supported by the subagent executor".to_owned(),
            )),
        }
    }
}

fn render_text(content: &[novidia_agent::ContentBlock]) -> String {
    content
        .iter()
        .filter_map(|block| match block {
            novidia_agent::ContentBlock::Text { text } => Some(text.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n")
}
