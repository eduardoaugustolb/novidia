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
        "Delega uma tarefa a um subagente novo. O subagente não vê esta conversa, então descreva todo o contexto necessário no prompt. Modo padrão (síncrono): aguarda até 60 segundos e retorna a resposta final ou o child_id para continuar aguardando. Para tarefas longas, use background=true e aguarde com subagent_wait. Em trabalho serial, colete e verifique o resultado antes de delegar a próxima etapa. Modo paralelo: chame delegate várias vezes com background=true para criar filhos que executam ao mesmo tempo, continue seu próprio trabalho e colete os resultados com subagent_wait(child_id). Use rótulos distintos para distinguir os filhos. Filhos em execução podem receber correções e coordenações via subagent_message (inclusive entre irmãos, usando os ids de subagent_list); um filho reporta ao pai pela resposta final coletada com subagent_wait."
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
                },
                "background": {
                    "type": "boolean",
                    "description": "Quando true, inicia o subagente e retorna o child_id imediatamente, sem aguardar o resultado. Colete depois com subagent_wait."
                }
            },
            "required": ["prompt"],
            "additionalProperties": false
        })
    }

    async fn execute(
        &self,
        arguments: Value,
        context: ToolContext,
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
        let background = arguments
            .get("background")
            .and_then(Value::as_bool)
            .unwrap_or(false);

        let mut options = SubagentOptions::new();
        if let Some(label) = label {
            options = options.with_label(label);
        }
        if let Some(provider) = self.provider.clone() {
            options = options.with_provider(provider);
        }

        let handle = self
            .manager
            .spawn_child(&self.parent_id, options.with_task(prompt))
            .await
            .map_err(|error| ToolError::new(error.to_string()))?;
        let pending = || ToolOutput::text(format!(
            "child_id: {}\nstatus: running\nrótulo: {}\nColete o resultado com subagent_wait(child_id=\"{}\"). O filho existente continua trabalhando.",
            handle.child_id, handle.label, handle.child_id
        ));
        if background {
            return Ok(pending());
        }

        let result = tokio::select! {
            _ = context.cancellation.cancelled() => return Ok(pending()),
            result = tokio::time::timeout(
                std::time::Duration::from_secs(60),
                self.manager.wait(&handle.child_id),
            ) => match result {
                Ok(result) => result.map_err(|error| ToolError::new(error.to_string()))?,
                Err(_) => return Ok(pending()),
            }
        };

        if let Some(error) = result.error {
            return Err(ToolError::new(format!(
                "subagente {} terminou com erro: {error}\n{}",
                result.child_id, result.output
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
        "Envia uma mensagem de continuação para um subagente em execução. Use o identificador devolvido por subagent_list. A mensagem entra na fila do filho e é entregue entre turnos dele; a resposta chega quando ele concluir o turno atual, coletável com subagent_wait. Qualquer agente que conheça o child_id pode escrever: filhos podem coordenar-se entre irmãos com esta tool, e o pai pode redirecionar um filho ainda em execução em vez de esperar o resultado final."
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

/// Tool `subagent_wait`: aguarda o resultado de um subagente em segundo plano.
///
/// Complementa `delegate(background=true)`: o pai dispara vários filhos,
/// segue trabalhando e bloqueia só aqui, com teto explícito, para coletar
/// a resposta final de cada um. Em estouro de tempo devolve o estado atual
/// sem erro, para o pai decidir sem ficar preso num loop de espera.
pub struct SubagentWaitTool {
    manager: SubagentManager,
    parent_id: String,
}

impl SubagentWaitTool {
    /// Cria a tool ligada a um pai.
    pub fn new(manager: SubagentManager, parent_id: impl Into<String>) -> Self {
        Self {
            manager,
            parent_id: parent_id.into(),
        }
    }

    /// Identificador do pai que aguarda.
    pub fn parent_id(&self) -> &str {
        &self.parent_id
    }
}

#[async_trait]
impl Tool for SubagentWaitTool {
    fn name(&self) -> &str {
        "subagent_wait"
    }

    fn description(&self) -> &str {
        "Aguarda o resultado de um subagente identificado por child_id e devolve a resposta final dele. Cada espera tem teto de 60000 ms: se o tempo estourar, a tool devolve o estado atual do filho sem erro, para você seguir trabalhando e chamar subagent_wait de novo depois — não fique preso esperando. Para coletar vários filhos em paralelo, chame subagent_wait para cada child_id; resultados já concluídos retornam na hora."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "child_id": {
                    "type": "string",
                    "description": "Identificador do subagente, devolvido por delegate(background=true) ou subagent_list.",
                    "minLength": 1
                },
                "timeout_ms": {
                    "type": "integer",
                    "minimum": 1,
                    "description": "Tempo máximo de espera em milissegundos (padrão: 120000)."
                }
            },
            "required": ["child_id"],
            "additionalProperties": false
        })
    }

    async fn execute(
        &self,
        arguments: Value,
        context: ToolContext,
    ) -> Result<ToolOutput, ToolError> {
        let child_id = required_string(&arguments, "child_id")?;
        let timeout_ms = arguments
            .get("timeout_ms")
            .and_then(Value::as_u64)
            .filter(|value| *value > 0)
            .unwrap_or(60_000)
            .min(60_000);
        tokio::select! {
            biased;
            _ = context.cancellation.cancelled() => {
                Ok(ToolOutput::text(format!(
                    "child_id: {child_id}\nespera cancelada; o subagente continua em execução"
                )))
            }
            result = tokio::time::timeout(
                std::time::Duration::from_millis(timeout_ms),
                self.manager.wait(&child_id),
            ) => {
                match result {
                    Ok(Ok(outcome)) => {
                        if let Some(error) = outcome.error {
                            Err(ToolError::new(format!(
                                "subagente {child_id} terminou com erro ({:?}): {error}\n{}",
                                outcome.status, outcome.output
                            )))
                        } else {
                            Ok(ToolOutput::text(format!(
                                "child_id: {}\nstatus: {:?}\n{}",
                                outcome.child_id, outcome.status, outcome.output
                            )))
                        }
                    }
                    Ok(Err(error)) => Err(ToolError::new(error.to_string())),
                    Err(_) => {
                        let status = self
                            .manager
                            .child(&child_id)
                            .map(|entry| format!("{:?}", entry.status))
                            .unwrap_or_else(|| "unknown".to_owned());
                        Ok(ToolOutput::text(format!(
                            "child_id: {child_id}\nstatus: {status}\nainda executando após {timeout_ms}ms; siga com outro trabalho e chame subagent_wait de novo quando precisar do resultado"
                        )))
                    }
                }
            }
        }
    }
}

/// Registra as cinco tools de subagente em um registry do `novidia-agent`.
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
        registry.register(std::sync::Arc::new(SubagentWaitTool::new(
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
