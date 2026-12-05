//! Tools model-facing de consulta de sessões.

use std::sync::Arc;

use async_trait::async_trait;
use novidia_agent::{Tool, ToolContext, ToolError, ToolOutput};
use serde_json::{Value, json};

use crate::error::SessionQueryError;
use crate::provider::SessionQueryProvider;
use crate::types::SessionSummary;

/// Entradas por página quando o modelo não passa `limit`.
pub const DEFAULT_PAGE_LIMIT: usize = 20;

/// Maior `limit` aceito pelas tools.
pub const MAX_PAGE_LIMIT: usize = 100;

/// Tool `list_workspace`: lista as sessões do workspace.
///
/// Devolve um array JSON com os resumos das sessões, da mais recente para a
/// mais antiga, sem abrir o log das conversas.
pub struct ListWorkspaceTool {
    provider: Arc<dyn SessionQueryProvider>,
}

impl ListWorkspaceTool {
    /// Cria a tool ligada a um provider.
    pub fn new(provider: Arc<dyn SessionQueryProvider>) -> Self {
        Self { provider }
    }
}

#[async_trait]
impl Tool for ListWorkspaceTool {
    fn name(&self) -> &str {
        "list_workspace"
    }

    fn description(&self) -> &str {
        "Lista as sessões do workspace, da mais recente para a mais antiga. Use para descobrir quais sessões existem antes de abrir uma delas. Cada item traz identificador, título disponível, workspace, situação de arquivamento e os tempos de criação e atualização em ISO 8601. Não retoma agentes nem abre logs de conversa."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "workspace_id": {
                    "type": "string",
                    "description": "Filtra pelas sessões do workspace informado. Omita para listar as sessões de todos os workspaces.",
                    "minLength": 1
                },
                "archived": {
                    "type": "boolean",
                    "description": "Quando verdadeiro, lista apenas sessões arquivadas; quando falso ou ausente, lista apenas sessões não arquivadas. O padrão é falso."
                },
                "limit": {
                    "type": "integer",
                    "minimum": 1,
                    "maximum": MAX_PAGE_LIMIT,
                    "description": "Máximo de sessões retornadas, de 1 a 100. O padrão é 20."
                },
                "offset": {
                    "type": "integer",
                    "minimum": 0,
                    "description": "Quantidade de sessões casadas com o filtro a pular. O padrão é 0."
                }
            },
            "additionalProperties": false
        })
    }

    async fn execute(
        &self,
        arguments: Value,
        context: ToolContext,
    ) -> Result<ToolOutput, ToolError> {
        if context.is_cancelled() {
            return Err(ToolError::new("consulta cancelada"));
        }
        let filter = WorkspaceFilter::from_arguments(&arguments)?;
        let mut summaries = self.provider.list_workspace().await.map_err(tool_error)?;
        if context.is_cancelled() {
            return Err(ToolError::new("consulta cancelada"));
        }

        summaries.retain(|summary| filter.matches(summary));
        summaries.sort_by(|left, right| {
            right
                .updated_at
                .cmp(&left.updated_at)
                .then_with(|| left.session_id.cmp(&right.session_id))
        });

        let page = paginate(summaries, filter.limit, filter.offset);
        let rendered = serde_json::to_string(&page).map_err(|error| {
            ToolError::new(format!("falha ao serializar a lista de sessões: {error}"))
        })?;
        Ok(ToolOutput::text(rendered))
    }
}

/// Tool `list_session`: mostra o detalhe e as mensagens de uma sessão.
pub struct ListSessionTool {
    provider: Arc<dyn SessionQueryProvider>,
}

impl ListSessionTool {
    /// Cria a tool ligada a um provider.
    pub fn new(provider: Arc<dyn SessionQueryProvider>) -> Self {
        Self { provider }
    }
}

#[async_trait]
impl Tool for ListSessionTool {
    fn name(&self) -> &str {
        "list_session"
    }

    fn description(&self) -> &str {
        "Mostra o detalhe de uma sessão e as suas mensagens. Use o identificador devolvido por list_workspace. Devolve os metadados da sessão e uma página das mensagens, na ordem de gravação; título, modelo e diretório de trabalho aparecem como null quando não são conhecidos."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "session_id": {
                    "type": "string",
                    "description": "Identificador da sessão, como devolvido por list_workspace.",
                    "minLength": 1
                },
                "limit": {
                    "type": "integer",
                    "minimum": 1,
                    "maximum": MAX_PAGE_LIMIT,
                    "description": "Máximo de mensagens retornadas, de 1 a 100. O padrão é 20."
                },
                "offset": {
                    "type": "integer",
                    "minimum": 0,
                    "description": "Quantidade de mensagens a pular. O padrão é 0."
                }
            },
            "required": ["session_id"],
            "additionalProperties": false
        })
    }

    async fn execute(
        &self,
        arguments: Value,
        context: ToolContext,
    ) -> Result<ToolOutput, ToolError> {
        if context.is_cancelled() {
            return Err(ToolError::new("consulta cancelada"));
        }
        let session_id = required_string(&arguments, "session_id")?;
        let limit = optional_usize(&arguments, "limit")?.unwrap_or(DEFAULT_PAGE_LIMIT);
        let offset = optional_usize(&arguments, "offset")?.unwrap_or(0);
        if !(1..=MAX_PAGE_LIMIT).contains(&limit) {
            return Err(ToolError::new(format!(
                "o campo \"limit\" deve ser um inteiro de 1 a {MAX_PAGE_LIMIT}"
            )));
        }

        let detail = self
            .provider
            .list_session(&session_id)
            .await
            .map_err(tool_error)?;
        if context.is_cancelled() {
            return Err(ToolError::new("consulta cancelada"));
        }

        let page = SessionDetailPage {
            session_id: detail.session_id,
            title: detail.title,
            state: detail.state,
            model: detail.model,
            working_directory: detail.working_directory,
            created_at: detail.created_at,
            updated_at: detail.updated_at,
            message_count: detail.message_count,
            event_count: detail.event_count,
            messages: detail
                .messages
                .into_iter()
                .skip(offset)
                .take(limit)
                .collect(),
        };
        let rendered = serde_json::to_string(&page).map_err(|error| {
            ToolError::new(format!("falha ao serializar o detalhe da sessão: {error}"))
        })?;
        Ok(ToolOutput::text(rendered))
    }
}

/// Filtros aplicados à listagem de sessões.
#[derive(Debug, Clone)]
struct WorkspaceFilter {
    workspace_id: Option<String>,
    archived: bool,
    limit: usize,
    offset: usize,
}

impl WorkspaceFilter {
    fn from_arguments(arguments: &Value) -> Result<Self, ToolError> {
        let workspace_id = optional_string(arguments, "workspace_id")?;
        let archived = match arguments.get("archived") {
            None | Some(Value::Null) => false,
            Some(Value::Bool(value)) => *value,
            Some(_) => {
                return Err(ToolError::new("o campo \"archived\" deve ser um booleano"));
            }
        };
        let limit = optional_usize(arguments, "limit")?.unwrap_or(DEFAULT_PAGE_LIMIT);
        let offset = optional_usize(arguments, "offset")?.unwrap_or(0);
        if !(1..=MAX_PAGE_LIMIT).contains(&limit) {
            return Err(ToolError::new(format!(
                "o campo \"limit\" deve ser um inteiro de 1 a {MAX_PAGE_LIMIT}"
            )));
        }
        Ok(Self {
            workspace_id,
            archived,
            limit,
            offset,
        })
    }

    fn matches(&self, summary: &SessionSummary) -> bool {
        if summary.archived != self.archived {
            return false;
        }
        match &self.workspace_id {
            None => true,
            Some(workspace_id) => summary.workspace_id.as_deref() == Some(workspace_id.as_str()),
        }
    }
}

/// Página do detalhe de uma sessão, com as mensagens já paginadas.
#[derive(Debug, Clone, serde::Serialize)]
struct SessionDetailPage {
    session_id: String,
    title: Option<String>,
    state: novidia_session::SessionState,
    model: Option<String>,
    working_directory: Option<String>,
    created_at: chrono::DateTime<chrono::Utc>,
    updated_at: chrono::DateTime<chrono::Utc>,
    message_count: usize,
    event_count: usize,
    messages: Vec<crate::types::SessionMessage>,
}

fn paginate(summaries: Vec<SessionSummary>, limit: usize, offset: usize) -> Vec<SessionSummary> {
    summaries.into_iter().skip(offset).take(limit).collect()
}

fn required_string(arguments: &Value, field: &str) -> Result<String, ToolError> {
    arguments
        .get(field)
        .and_then(Value::as_str)
        .map(str::to_owned)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| ToolError::new(format!("campo obrigatório ausente: {field}")))
}

fn optional_string(arguments: &Value, field: &str) -> Result<Option<String>, ToolError> {
    match arguments.get(field) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(value)) if !value.is_empty() => Ok(Some(value.clone())),
        Some(Value::String(_)) => Err(ToolError::new(format!(
            "o campo \"{field}\" não pode ser vazio"
        ))),
        Some(_) => Err(ToolError::new(format!(
            "o campo \"{field}\" deve ser um texto"
        ))),
    }
}

fn optional_usize(arguments: &Value, field: &str) -> Result<Option<usize>, ToolError> {
    match arguments.get(field) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Number(number)) => number
            .as_u64()
            .and_then(|value| usize::try_from(value).ok())
            .map(Some)
            .ok_or_else(|| {
                ToolError::new(format!(
                    "o campo \"{field}\" deve ser um inteiro não negativo"
                ))
            }),
        Some(_) => Err(ToolError::new(format!(
            "o campo \"{field}\" deve ser um inteiro não negativo"
        ))),
    }
}

fn tool_error(error: SessionQueryError) -> ToolError {
    ToolError::new(error.to_string())
}
