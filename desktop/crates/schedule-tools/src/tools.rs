//! Implementação das tools de agendamento sobre o contrato
//! [`ScheduleService`].
//!
//! Cada tool devolve ao modelo um JSON determinístico: o valor canônico em
//! texto e, quando há falha, um código estável e uma mensagem em pt-BR.

use std::sync::Arc;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use novidia_agent::{Tool, ToolContext, ToolError, ToolMetadata, ToolOutput};
use novidia_team::schedule::ScheduleRule;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::error::ScheduleServiceError;
use crate::model::ScheduleStatus;
use crate::service::{
    CreateScheduleRequest, EditOutcome, EditScheduleRequest, ListScheduleQuery, SchedulePatch,
    ScheduleService,
};

/// Nomes das tools registradas por [`crate::ScheduleTools`].
pub const TOOL_NAMES: [&str; 7] = [
    "schedule_create",
    "schedule_list",
    "schedule_view",
    "schedule_edit",
    "schedule_cancel",
    "schedule_run_now",
    "schedule_history",
];

/// Parâmetros de `schedule_create`.
#[derive(Debug, Deserialize)]
struct CreateArgs {
    title: String,
    prompt: String,
    kind: RuleKind,
    at: Option<String>,
    after_seconds: Option<i64>,
    every_seconds: Option<i64>,
    expression: Option<String>,
}

/// Parâmetros de `schedule_list`.
#[derive(Debug, Deserialize)]
struct ListArgs {
    status: Option<StatusArg>,
    limit: Option<i64>,
    offset: Option<i64>,
}

/// Parâmetros de `schedule_view`, `schedule_cancel` e `schedule_run_now`.
#[derive(Debug, Deserialize)]
struct IdArgs {
    id: String,
}

/// Parâmetros de `schedule_history`.
#[derive(Debug, Deserialize)]
struct HistoryArgs {
    id: Option<String>,
    limit: Option<i64>,
}

/// Parâmetros de `schedule_edit`.
#[derive(Debug, Deserialize)]
struct EditArgs {
    id: String,
    action: EditAction,
    title: Option<String>,
    prompt: Option<String>,
    kind: Option<RuleKind>,
    at: Option<String>,
    after_seconds: Option<i64>,
    every_seconds: Option<i64>,
    expression: Option<String>,
    active: Option<bool>,
}

/// Família da regra de recorrência aceita pelas tools.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
enum RuleKind {
    /// Execução única em um instante absoluto (UTC).
    At,
    /// Execução única depois de um atraso.
    After,
    /// Execução recorrente de intervalo fixo.
    Every,
    /// Execução recorrente por cron simplificado (UTC).
    Cron,
}

/// Situação aceita pelo filtro de listagem.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
enum StatusArg {
    /// Apenas tarefas habilitadas.
    Active,
    /// Apenas tarefas pausadas.
    Paused,
    /// Apenas tarefas encerradas.
    Ended,
}

impl From<StatusArg> for ScheduleStatus {
    fn from(value: StatusArg) -> Self {
        match value {
            StatusArg::Active => ScheduleStatus::Active,
            StatusArg::Paused => ScheduleStatus::Paused,
            StatusArg::Ended => ScheduleStatus::Ended,
        }
    }
}

/// Ação aceita por `schedule_edit`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
enum EditAction {
    /// Altera os campos informados.
    Update,
    /// Remove a tarefa.
    Delete,
}

/// Tool de agendamento ligada a um [`ScheduleService`].
pub(crate) struct ScheduleTool {
    service: Arc<dyn ScheduleService>,
    name: &'static str,
    description: &'static str,
    schema: Value,
}

impl ScheduleTool {
    pub(crate) fn new(
        service: Arc<dyn ScheduleService>,
        name: &'static str,
        description: &'static str,
        schema: Value,
    ) -> Self {
        Self {
            service,
            name,
            description,
            schema,
        }
    }
}

#[async_trait]
impl Tool for ScheduleTool {
    fn name(&self) -> &str {
        self.name
    }

    fn description(&self) -> &str {
        self.description
    }

    fn parameters_schema(&self) -> Value {
        self.schema.clone()
    }

    async fn execute(
        &self,
        arguments: Value,
        context: ToolContext,
    ) -> Result<ToolOutput, ToolError> {
        if context.is_cancelled() {
            return Err(ToolError::new("a execução da tool foi cancelada"));
        }
        match self.name {
            "schedule_create" => {
                let args: CreateArgs = parse(arguments)?;
                let rule = build_rule(
                    args.kind,
                    args.at.as_deref(),
                    args.after_seconds,
                    args.every_seconds,
                    args.expression.as_deref(),
                )?;
                let view = self
                    .service
                    .create(CreateScheduleRequest {
                        title: args.title,
                        prompt: args.prompt,
                        rule,
                    })
                    .await?;
                Ok(output(&view)?)
            }
            "schedule_list" => {
                let args: ListArgs = parse(arguments)?;
                let limit = match args.limit {
                    Some(value) if value < 0 => {
                        return Err(invalid_rule("limit deve ser um inteiro não-negativo"));
                    }
                    Some(value) => usize::try_from(value).ok(),
                    None => None,
                };
                let offset = match args.offset {
                    Some(value) if value < 0 => {
                        return Err(invalid_rule("offset deve ser um inteiro não-negativo"));
                    }
                    Some(value) => usize::try_from(value).ok(),
                    None => None,
                };
                let page = self
                    .service
                    .list(ListScheduleQuery {
                        status: args.status.map(ScheduleStatus::from),
                        limit,
                        offset,
                    })
                    .await?;
                Ok(output(&page)?)
            }
            "schedule_view" => {
                let args: IdArgs = parse(arguments)?;
                match self.service.view(&args.id).await? {
                    Some(view) => Ok(output(&view)?),
                    None => Err(not_found(&args.id)),
                }
            }
            "schedule_edit" => {
                let args: EditArgs = parse(arguments)?;
                if args.action == EditAction::Delete {
                    if args.title.is_some()
                        || args.prompt.is_some()
                        || args.kind.is_some()
                        || args.active.is_some()
                    {
                        return Err(invalid_selector(
                            "a remoção aceita apenas id e action; use action update para alterar campos",
                        ));
                    }
                    let removed = self.service.cancel(&args.id).await?;
                    if !removed {
                        return Err(not_found(&args.id));
                    }
                    return output(&json!({ "id": args.id, "deleted": true }));
                }
                if args.title.is_none()
                    && args.prompt.is_none()
                    && args.kind.is_none()
                    && args.active.is_none()
                {
                    return Err(invalid_selector(
                        "a atualização exige ao menos um campo (title, prompt, rule ou active)",
                    ));
                }
                let rule = match args.kind {
                    Some(kind) => Some(build_rule(
                        kind,
                        args.at.as_deref(),
                        args.after_seconds,
                        args.every_seconds,
                        args.expression.as_deref(),
                    )?),
                    None => None,
                };
                match self
                    .service
                    .edit(EditScheduleRequest {
                        id: args.id,
                        patch: SchedulePatch {
                            title: args.title,
                            prompt: args.prompt,
                            rule,
                            active: args.active,
                        },
                    })
                    .await?
                {
                    EditOutcome::Updated(view) => Ok(output(&*view)?),
                    EditOutcome::Deleted { id } => output(&json!({ "id": id, "deleted": true })),
                }
            }
            "schedule_cancel" => {
                let args: IdArgs = parse(arguments)?;
                if self.service.cancel(&args.id).await? {
                    Ok(output(&json!({ "id": args.id, "cancelled": true }))?)
                } else {
                    Err(not_found(&args.id))
                }
            }
            "schedule_run_now" => {
                let args: IdArgs = parse(arguments)?;
                match self.service.run_now(&args.id).await? {
                    Some(run) => Ok(output(&run)?),
                    None => Err(not_found(&args.id)),
                }
            }
            "schedule_history" => {
                let args: HistoryArgs = parse(arguments)?;
                let limit = match args.limit {
                    Some(value) if value < 0 => {
                        return Err(invalid_rule("limit deve ser um inteiro não-negativo"));
                    }
                    Some(value) => usize::try_from(value).ok(),
                    None => None,
                };
                let history = self
                    .service
                    .history(args.id.as_deref(), limit.unwrap_or(50))
                    .await?;
                Ok(output(&history)?)
            }
            _ => Err(ToolError::new("tool de agendamento desconhecida")),
        }
    }
}

/// Converte os parâmetros da tool na regra equivalente do agendador.
fn build_rule(
    kind: RuleKind,
    at: Option<&str>,
    after_seconds: Option<i64>,
    every_seconds: Option<i64>,
    expression: Option<&str>,
) -> Result<ScheduleRule, ToolError> {
    match kind {
        RuleKind::At => {
            let at = at.ok_or_else(|| invalid_rule("a regra at exige o campo at"))?;
            let instant = DateTime::parse_from_rfc3339(at)
                .map_err(|error| invalid_rule(format!("at inválido: {error}")))?
                .with_timezone(&Utc);
            Ok(ScheduleRule::At { at: instant })
        }
        RuleKind::After => {
            let seconds = after_seconds
                .ok_or_else(|| invalid_rule("a regra after exige o campo after_seconds"))?;
            if seconds <= 0 {
                return Err(invalid_rule("after_seconds deve ser positivo"));
            }
            Ok(ScheduleRule::After {
                delay: std::time::Duration::from_secs(
                    u64::try_from(seconds)
                        .map_err(|_| invalid_rule("after_seconds deve ser positivo"))?,
                ),
            })
        }
        RuleKind::Every => {
            let seconds = every_seconds
                .ok_or_else(|| invalid_rule("a regra every exige o campo every_seconds"))?;
            if seconds <= 0 {
                return Err(invalid_rule("every_seconds deve ser positivo"));
            }
            Ok(ScheduleRule::Every {
                interval: std::time::Duration::from_secs(
                    u64::try_from(seconds)
                        .map_err(|_| invalid_rule("every_seconds deve ser positivo"))?,
                ),
                start_at: None,
            })
        }
        RuleKind::Cron => {
            let expression =
                expression.ok_or_else(|| invalid_rule("a regra cron exige o campo expression"))?;
            if expression.trim().is_empty() {
                return Err(invalid_rule("expression não pode ser vazia"));
            }
            Ok(ScheduleRule::Cron {
                expression: expression.trim().to_owned(),
            })
        }
    }
}

/// Interpreta os argumentos JSON da tool.
fn parse<T: for<'de> Deserialize<'de>>(arguments: Value) -> Result<T, ToolError> {
    serde_json::from_value(arguments)
        .map_err(|error| invalid_rule(format!("argumentos inválidos: {error}")))
}

/// Serializa o valor da tool e devolve o texto e os metadados.
fn output<T: serde::Serialize>(value: &T) -> Result<ToolOutput, ToolError> {
    let structured = serde_json::to_value(value).map_err(|error| {
        ToolError::new(format!("não foi possível serializar o resultado: {error}"))
    })?;
    let text = serde_json::to_string(&structured).map_err(|error| {
        ToolError::new(format!("não foi possível serializar o resultado: {error}"))
    })?;
    let mut metadata = ToolMetadata::new();
    metadata.insert("value".to_owned(), structured);
    Ok(ToolOutput {
        content: vec![novidia_agent::ContentBlock::text(text)],
        metadata,
    })
}

/// Falha de regra inválida com código estável.
fn invalid_rule(message: impl Into<String>) -> ToolError {
    ToolError::new(message.into()).with_metadata(metadata_of("invalid_rule"))
}

/// Falha de tarefa inexistente com código estável.
fn not_found(id: &str) -> ToolError {
    ToolError::new(format!("tarefa não encontrada: {id}"))
        .with_metadata(metadata_of("schedule_not_found"))
}

/// Falha de combinação inválida de parâmetros com código estável.
fn invalid_selector(message: impl Into<String>) -> ToolError {
    ToolError::new(message.into()).with_metadata(metadata_of("invalid_selector"))
}

/// Metadados com o código estável da falha.
fn metadata_of(code: &str) -> ToolMetadata {
    let mut metadata = ToolMetadata::new();
    metadata.insert("code".to_owned(), Value::String(code.to_owned()));
    metadata
}

/// Converte uma falha do serviço em uma falha de tool com código estável.
impl From<ScheduleServiceError> for ToolError {
    fn from(error: ScheduleServiceError) -> Self {
        ToolError::new(error.to_string()).with_metadata(metadata_of(error.code()))
    }
}
