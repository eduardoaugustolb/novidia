//! A tool `workflow`: valida a chamada do modelo, executa o script pelo
//! executor plugado e devolve o resultado estruturado.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use novidia_agent::{
    CancellationToken, Tool, ToolContext, ToolError, ToolMetadata, ToolOutput, ToolRegistry,
    validate_tool_arguments,
};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::error::{WorkflowError, WorkflowErrorCode};
use crate::executor::{WorkflowExecutor, WorkflowProgressSink};
use crate::types::{WorkflowMeta, WorkflowOutcome, WorkflowRequest};

/// Configuração da tool de workflow.
#[derive(Clone, Debug)]
pub struct WorkflowToolConfig {
    /// Nome da tool vista pelo modelo (`workflow` por padrão).
    pub tool_name: String,
    /// Teto de caracteres do resultado renderizado.
    pub max_result_chars: usize,
    /// Exposição do parâmetro `run_in_background`.
    pub enable_run_in_background: bool,
    /// Canal de progresso repassado ao executor, para a narração ao vivo.
    pub progress: Option<Arc<dyn WorkflowProgressSink>>,
}

impl Default for WorkflowToolConfig {
    fn default() -> Self {
        Self {
            tool_name: "workflow".to_owned(),
            max_result_chars: 50_000,
            enable_run_in_background: true,
            progress: None,
        }
    }
}

impl WorkflowToolConfig {
    /// Renomeia a tool vista pelo modelo.
    #[must_use]
    pub fn with_tool_name(mut self, name: impl Into<String>) -> Self {
        self.tool_name = name.into();
        self
    }

    /// Define o teto de caracteres do resultado renderizado.
    #[must_use]
    pub fn with_max_result_chars(mut self, max_result_chars: usize) -> Self {
        self.max_result_chars = max_result_chars;
        self
    }

    /// Habilita ou desabilita a execução em background.
    #[must_use]
    pub fn with_run_in_background(mut self, enabled: bool) -> Self {
        self.enable_run_in_background = enabled;
        self
    }

    /// Define o canal de progresso repassado ao executor.
    #[must_use]
    pub fn with_progress_sink(mut self, progress: Arc<dyn WorkflowProgressSink>) -> Self {
        self.progress = Some(progress);
        self
    }
}

/// Estado de uma execução em background.
#[derive(Clone, Debug, PartialEq)]
pub enum BackgroundStatus {
    /// A execução ainda corre.
    Running,
    /// A execução concluiu com sucesso.
    Completed(WorkflowOutcome),
    /// A execução terminou com falha.
    Failed(String),
    /// A execução foi cancelada.
    Cancelled,
}

struct BackgroundRun {
    name: String,
    cancel: CancellationToken,
    status: BackgroundStatus,
}

#[derive(Default)]
struct BackgroundRegistry {
    runs: Mutex<HashMap<String, BackgroundRun>>,
}

impl BackgroundRegistry {
    fn insert(&self, id: &str, name: String, cancel: CancellationToken) {
        let mut runs = self
            .runs
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        runs.insert(
            id.to_owned(),
            BackgroundRun {
                name,
                cancel,
                status: BackgroundStatus::Running,
            },
        );
    }

    fn settle(&self, id: &str, result: Result<WorkflowOutcome, WorkflowError>) {
        let mut runs = self
            .runs
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let Some(run) = runs.get_mut(id) else {
            return;
        };
        run.status = match result {
            Ok(outcome) => BackgroundStatus::Completed(outcome),
            Err(error) if error.code == WorkflowErrorCode::Cancelled => BackgroundStatus::Cancelled,
            Err(error) => BackgroundStatus::Failed(error.message),
        };
    }

    fn status(&self, id: &str) -> Option<BackgroundStatus> {
        let runs = self
            .runs
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        runs.get(id).map(|run| run.status.clone())
    }

    fn cancel(&self, id: &str) -> bool {
        let runs = self
            .runs
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        match runs.get(id) {
            Some(run) => {
                run.cancel.cancel();
                true
            }
            None => false,
        }
    }
}

/// A tool `workflow`.
///
/// O agente escreve um script de orquestração; o executor plugado pelo
/// runtime executa o script (fases e subagentes) e devolve um resultado
/// estruturado. A tool cuida do contrato com o modelo: schema dos
/// argumentos, validação do bloco `meta`, teto de caracteres do resultado,
/// execução em background e cancelamento.
#[derive(Clone)]
pub struct WorkflowTool {
    executor: Arc<dyn WorkflowExecutor>,
    config: WorkflowToolConfig,
    description: String,
    background: Arc<BackgroundRegistry>,
}

impl std::fmt::Debug for WorkflowTool {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("WorkflowTool")
            .field("tool_name", &self.config.tool_name)
            .field("max_result_chars", &self.config.max_result_chars)
            .field(
                "enable_run_in_background",
                &self.config.enable_run_in_background,
            )
            .finish()
    }
}

impl WorkflowTool {
    /// Cria a tool com a configuração padrão.
    #[must_use]
    pub fn new(executor: Arc<dyn WorkflowExecutor>) -> Self {
        Self::with_config(executor, WorkflowToolConfig::default())
    }

    /// Cria a tool com uma configuração explícita.
    #[must_use]
    pub fn with_config(executor: Arc<dyn WorkflowExecutor>, config: WorkflowToolConfig) -> Self {
        let description = format!(
            "{}\n\nScript dialect accepted by this deployment:\n{}",
            BASE_DESCRIPTION,
            executor.script_contract()
        );
        Self {
            executor,
            config,
            description,
            background: Arc::new(BackgroundRegistry::default()),
        }
    }

    /// Configuração corrente da tool.
    #[must_use]
    pub fn config(&self) -> &WorkflowToolConfig {
        &self.config
    }

    /// Registra a tool no registro do agente.
    ///
    /// Devolve quantas tools foram registradas (sempre `1`).
    pub fn register_tools(&self, registry: &ToolRegistry) -> Result<usize, WorkflowError> {
        registry
            .register(Arc::new(self.clone()))
            .map_err(|error| WorkflowError::registration(error.to_string()))?;
        Ok(1)
    }

    /// Nome do workflow de uma execução em background.
    #[must_use]
    pub fn background_name(&self, run_id: &str) -> Option<String> {
        let runs = self
            .background
            .runs
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        runs.get(run_id).map(|run| run.name.clone())
    }

    /// Estado de uma execução em background.
    #[must_use]
    pub fn background_status(&self, run_id: &str) -> Option<BackgroundStatus> {
        self.background.status(run_id)
    }

    /// Cancela uma execução em background; devolve `false` quando o
    /// identificador é desconhecido.
    pub fn cancel_background(&self, run_id: &str) -> bool {
        self.background.cancel(run_id)
    }

    /// Parâmetros aceitos pela tool.
    #[must_use]
    pub fn parameters(&self) -> Value {
        let mut properties = json!({
            "script": {
                "type": "string",
                "description": "The orchestration script, as plain text. Its final value is the tool's result; return only JSON-serializable data."
            },
            "meta": {
                "type": "object",
                "additionalProperties": true,
                "description": "The workflow identity as plain JSON, not code.",
                "properties": {
                    "name": {
                        "type": "string",
                        "description": "Short kebab-case workflow name."
                    },
                    "description": {
                        "type": "string",
                        "description": "One-line description of what the workflow does."
                    },
                    "whenToUse": {
                        "type": "string",
                        "description": "Optional guidance on when this workflow applies."
                    },
                    "phases": {
                        "type": "array",
                        "description": "Optional phase declarations matched by the phase calls of the script.",
                        "items": {
                            "type": "object",
                            "additionalProperties": true,
                            "properties": {
                                "title": {
                                    "type": "string",
                                    "description": "The phase title the script matches by exact string."
                                },
                                "detail": {
                                    "type": "string",
                                    "description": "Optional one-line description of the phase."
                                },
                                "provider": {
                                    "type": "string",
                                    "description": "Optional provider override this phase is expected to use."
                                },
                                "model": {
                                    "type": "string",
                                    "description": "Optional model override this phase is expected to use."
                                }
                            }
                        }
                    }
                },
                "required": ["name", "description"]
            },
            "args": {
                "type": "object",
                "additionalProperties": true,
                "description": "Optional JSON input exposed to the workflow as its input."
            }
        });

        if self.config.enable_run_in_background {
            properties["run_in_background"] = json!({
                "type": "boolean",
                "description": "Run as a background job: return a run id immediately instead of waiting; the return value arrives with the completion notice."
            });
        }

        json!({
            "type": "object",
            "properties": properties,
            "required": ["script", "meta"]
        })
    }

    async fn run_foreground(
        &self,
        request: WorkflowRequest,
        context: &ToolContext,
    ) -> Result<WorkflowOutcome, WorkflowError> {
        let cancel = request.cancel.clone();
        let executor = Arc::clone(&self.executor);
        tokio::select! {
            result = executor.execute(request) => result,
            _ = context.cancellation.cancelled() => {
                cancel.cancel();
                Err(WorkflowError::cancelled(Some("parent step aborted")))
            }
        }
    }

    fn foreground_output(
        &self,
        run_id: &str,
        meta: &WorkflowMeta,
        outcome: &WorkflowOutcome,
    ) -> ToolOutput {
        let mut metadata = ToolMetadata::new();
        metadata.insert("kind".to_owned(), json!("foreground"));
        metadata.insert("runId".to_owned(), json!(run_id));
        metadata.insert("agentsStarted".to_owned(), json!(outcome.agents_started));
        metadata.insert("result".to_owned(), outcome.value.clone());
        ToolOutput::text(render_result(
            &meta.name,
            outcome.agents_started,
            &outcome.value,
            self.config.max_result_chars,
        ))
        .with_metadata(metadata)
    }

    fn background_output(
        &self,
        run_id: &str,
        meta: &WorkflowMeta,
        request: WorkflowRequest,
    ) -> ToolOutput {
        let cancel = request.cancel.clone();
        self.background.insert(run_id, meta.name.clone(), cancel);

        let executor = Arc::clone(&self.executor);
        let registry = Arc::clone(&self.background);
        let id = run_id.to_owned();
        tokio::spawn(async move {
            let result = executor.execute(request).await;
            registry.settle(&id, result);
        });

        let mut metadata = ToolMetadata::new();
        metadata.insert("kind".to_owned(), json!("background"));
        metadata.insert("runId".to_owned(), json!(run_id));
        ToolOutput::text(format!(
            "workflow \"{}\" started in the background as run {run_id}. Its return value arrives when the run settles; check on it with the runtime's job registry.",
            meta.name
        ))
        .with_metadata(metadata)
    }
}

/// Descrição base da tool, mostrada ao modelo.
const BASE_DESCRIPTION: &str = "Run an orchestration script that fans work out across many subagents, in phases, and returns the script's structured result. Use this for work that fans out across many independent pieces — an audit over many files, a migration, multi-angle research, adversarial verification of findings — where the orchestration is written as a script instead of delegating turn by turn.";

/// Renderiza o valor de retorno, respeitando o teto de caracteres.
fn render_result(name: &str, agents_started: usize, value: &Value, max_chars: usize) -> String {
    let rendered = serde_json::to_string_pretty(value).unwrap_or_else(|_| value.to_string());
    let total = rendered.chars().count();
    let clipped = if total > max_chars {
        let head: String = rendered.chars().take(max_chars).collect();
        format!(
            "{head}\n… [truncated: {} more characters]",
            total - max_chars
        )
    } else {
        rendered
    };
    let plural = if agents_started == 1 { "" } else { "s" };
    format!(
        "workflow \"{name}\" completed ({agents_started} agent{plural}).\nReturn value:\n{clipped}"
    )
}

#[async_trait]
impl Tool for WorkflowTool {
    fn name(&self) -> &str {
        &self.config.tool_name
    }

    fn description(&self) -> &str {
        &self.description
    }

    fn parameters_schema(&self) -> Value {
        self.parameters()
    }

    async fn execute(
        &self,
        arguments: Value,
        context: ToolContext,
    ) -> Result<ToolOutput, ToolError> {
        if context.is_cancelled() {
            return Err(ToolError::new(
                "workflow tool call was cancelled before dispatch",
            ));
        }

        let schema = self.parameters();
        let arguments = validate_tool_arguments(&self.config.tool_name, arguments, &schema)
            .map_err(|error| ToolError::new(error.to_string()))?;

        let script = arguments
            .get("script")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        let meta_value = arguments.get("meta").cloned().unwrap_or(Value::Null);
        let meta =
            WorkflowMeta::from_json(&meta_value).map_err(|error| ToolError::new(error.message))?;
        let args = arguments.get("args").cloned();
        let background = arguments
            .get("run_in_background")
            .and_then(Value::as_bool)
            .unwrap_or(false);

        if background {
            if !self.config.enable_run_in_background {
                return Err(ToolError::new(
                    "run_in_background is disabled for this tool",
                ));
            }
            let run_id = format!("run-{}", Uuid::new_v4());
            let request = WorkflowRequest {
                script,
                meta: meta.clone(),
                args,
                cancel: CancellationToken::new(),
                progress: self.config.progress.clone(),
            };
            return Ok(self.background_output(&run_id, &meta, request));
        }

        let run_id = format!("run-{}", Uuid::new_v4());
        let request = WorkflowRequest {
            script,
            meta: meta.clone(),
            args,
            cancel: CancellationToken::new(),
            progress: self.config.progress.clone(),
        };
        let outcome = self
            .run_foreground(request, &context)
            .await
            .map_err(|error| ToolError::new(error.message))?;
        Ok(self.foreground_output(&run_id, &meta, &outcome))
    }
}
