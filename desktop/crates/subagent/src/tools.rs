//! Tools model-facing do subsistema de subagentes.

use async_trait::async_trait;
use novidia_agent::{Registration, Tool, ToolContext, ToolError, ToolOutput, ToolRegistry};
use serde_json::{Value, json};

use crate::error::SubagentError;
use crate::manager::SubagentManager;
use crate::types::SubagentOptions;

/// Tool `delegate`: delega uma tarefa a um subagente novo.
///
/// A chamada aguarda o resultado do filho e devolve apenas a resposta final;
/// o histórico interno do filho não chega ao pai.
pub struct DelegateTool {
    manager: SubagentManager,
    parent_id: String,
    provider: Option<String>,
}

impl DelegateTool {
    /// Cria a tool ligada a um pai.
    pub fn new(manager: SubagentManager, parent_id: impl Into<String>) -> Self {
        Self {
            manager,
            parent_id: parent_id.into(),
            provider: None,
        }
    }

    /// Define o provider usado pela delegação.
    pub fn with_provider(mut self, provider: impl Into<String>) -> Self {
        self.provider = Some(provider.into());
        self
    }
}

#[async_trait]
impl Tool for DelegateTool {
    fn name(&self) -> &str {
        "delegate"
    }

    fn description(&self) -> &str {
        "Delega uma tarefa a um subagente novo e devolve a resposta final dele. Use para trabalho isolado ou paralelo: o subagente não vê esta conversa, então descreva o contexto necessário no prompt. O resultado é a única coisa que volta para você."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "label": {
                    "type": "string",
                    "description": "Rótulo curto da tarefa delegada, usado para identificar o filho no catálogo."
                },
                "prompt": {
                    "type": "string",
                    "description": "Tarefa completa que o subagente deve executar.",
                    "minLength": 1
                }
            },
            "required": ["prompt"],
            "additionalProperties": false
        })
    }

    async fn execute(
        &self,
        arguments: Value,
        _context: ToolContext,
    ) -> Result<ToolOutput, ToolError> {
        let prompt = arguments
            .get("prompt")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .ok_or_else(|| ToolError::new("a tool delegate exige o campo \"prompt\""))?;
        let label = arguments
            .get("label")
            .and_then(Value::as_str)
            .map(str::to_owned);

        let mut options = SubagentOptions::new();
        if let Some(label) = label {
            options = options.with_label(label);
        }
        if let Some(provider) = self.provider.clone() {
            options = options.with_provider(provider);
        }

        let result = self
            .manager
            .run_task(&self.parent_id, &prompt, options)
            .await
            .map_err(|error| ToolError::new(error.to_string()))?;

        if let Some(error) = result.error {
            return Err(ToolError::new(format!(
                "subagente {} terminou com erro: {error}",
                result.child_id
            )));
        }
        Ok(ToolOutput::text(result.output))
    }
}

/// Tool `subagent_list`: lista os filhos diretos do agente pai.
pub struct SubagentListTool {
    manager: SubagentManager,
    parent_id: String,
}

impl SubagentListTool {
    /// Cria a tool ligada a um pai.
    pub fn new(manager: SubagentManager, parent_id: impl Into<String>) -> Self {
        Self {
            manager,
            parent_id: parent_id.into(),
        }
    }
}

#[async_trait]
impl Tool for SubagentListTool {
    fn name(&self) -> &str {
        "subagent_list"
    }

    fn description(&self) -> &str {
        "Lista os subagentes criados por este agente, com identificador, nome, rótulo e estado (running, completed, failed, cancelled, interrupted)."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {},
            "additionalProperties": false
        })
    }

    async fn execute(
        &self,
        _arguments: Value,
        _context: ToolContext,
    ) -> Result<ToolOutput, ToolError> {
        let entries = self.manager.list_children(&self.parent_id);
        if entries.is_empty() {
            return Ok(ToolOutput::text("nenhum subagente criado até agora"));
        }
        let mut lines = Vec::with_capacity(entries.len());
        for entry in entries {
            lines.push(format!(
                "{id} | nome={name} | rótulo={label} | estado={status:?} | profundidade={depth}",
                id = entry.id,
                name = entry.name,
                label = entry.label,
                status = entry.status,
                depth = entry.depth,
            ));
        }
        Ok(ToolOutput::text(lines.join("\n")))
    }
}

/// Tool `subagent_message`: envia uma mensagem a um subagente em execução.
pub struct SubagentMessageTool {
    manager: SubagentManager,
    parent_id: String,
}

impl SubagentMessageTool {
    /// Cria a tool ligada a um pai.
    pub fn new(manager: SubagentManager, parent_id: impl Into<String>) -> Self {
        Self {
            manager,
            parent_id: parent_id.into(),
        }
    }

    /// Identificador do pai que emitiu a mensagem.
    pub fn parent_id(&self) -> &str {
        &self.parent_id
    }
}

#[async_trait]
impl Tool for SubagentMessageTool {
    fn name(&self) -> &str {
        "subagent_message"
    }

    fn description(&self) -> &str {
        "Envia uma mensagem de continuação para um subagente em execução. Use o identificador devolvido por subagent_list. A mensagem é aceita pela caixa de entrada do filho; a resposta chega quando ele concluir o turno."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "child_id": {
                    "type": "string",
                    "description": "Identificador do subagente de destino.",
                    "minLength": 1
                },
                "message": {
                    "type": "string",
                    "description": "Mensagem entregue ao subagente.",
                    "minLength": 1
                }
            },
            "required": ["child_id", "message"],
            "additionalProperties": false
        })
    }

    async fn execute(
        &self,
        arguments: Value,
        _context: ToolContext,
    ) -> Result<ToolOutput, ToolError> {
        let child_id = required_string(&arguments, "child_id")?;
        let message = required_string(&arguments, "message")?;
        self.manager
            .send_message(&child_id, &message)
            .await
            .map_err(|error| ToolError::new(error.to_string()))?;
        Ok(ToolOutput::text(format!(
            "mensagem aceita pelo subagente {child_id}"
        )))
    }
}

/// Tool `subagent_interrupt`: interrompe o turno corrente de um subagente.
pub struct SubagentInterruptTool {
    manager: SubagentManager,
    parent_id: String,
}

impl SubagentInterruptTool {
    /// Cria a tool ligada a um pai.
    pub fn new(manager: SubagentManager, parent_id: impl Into<String>) -> Self {
        Self {
            manager,
            parent_id: parent_id.into(),
        }
    }

    /// Identificador do pai que pediu a interrupção.
    pub fn parent_id(&self) -> &str {
        &self.parent_id
    }
}

#[async_trait]
impl Tool for SubagentInterruptTool {
    fn name(&self) -> &str {
        "subagent_interrupt"
    }

    fn description(&self) -> &str {
        "Interrompe o turno corrente de um subagente em execução. O pedido é aceito de imediato; o subagente para o trabalho atual e continua disponível para novas mensagens."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "child_id": {
                    "type": "string",
                    "description": "Identificador do subagente a interromper.",
                    "minLength": 1
                }
            },
            "required": ["child_id"],
            "additionalProperties": false
        })
    }

    async fn execute(
        &self,
        arguments: Value,
        _context: ToolContext,
    ) -> Result<ToolOutput, ToolError> {
        let child_id = required_string(&arguments, "child_id")?;
        self.manager
            .interrupt(&child_id)
            .await
            .map_err(|error: SubagentError| ToolError::new(error.to_string()))?;
        Ok(ToolOutput::text(format!(
            "interrupção aceita para o subagente {child_id}"
        )))
    }
}

/// Registra as quatro tools de subagente em um registry do `novidia-agent`.
///
/// Os handles de [`Registration`] devem ser mantidos vivos: ao descartá-los a
/// tool continua registrada até que [`Registration::unregister`] seja chamado.
pub fn register_subagent_tools(
    registry: &ToolRegistry,
    manager: SubagentManager,
    parent_id: &str,
) -> Result<Vec<Registration>, novidia_agent::ToolRegistryError> {
    let registrations = vec![
        registry.register(std::sync::Arc::new(DelegateTool::new(
            manager.clone(),
            parent_id,
        )))?,
        registry.register(std::sync::Arc::new(SubagentListTool::new(
            manager.clone(),
            parent_id,
        )))?,
        registry.register(std::sync::Arc::new(SubagentMessageTool::new(
            manager.clone(),
            parent_id,
        )))?,
        registry.register(std::sync::Arc::new(SubagentInterruptTool::new(
            manager, parent_id,
        )))?,
    ];
    Ok(registrations)
}

fn required_string(arguments: &Value, field: &str) -> Result<String, ToolError> {
    arguments
        .get(field)
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| ToolError::new(format!("campo obrigatório ausente: {field}")))
}
