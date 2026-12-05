//! Subagentes isolados e contratos de execução de agentes.
//!
//! O crate define dois traits próprios, independentes do crate `agent`:
//!
//! - [`AgentExecutor`] — executa um turno de agente com um contexto pronto;
//! - [`SubagentRunner`] — executa uma tarefa isolada, com contexto próprio.
//!
//! O host implementa esses traits; o `novidia-team` cuida do ciclo de vida,
//! do cancelamento, do isolamento de contexto e da saída estruturada.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use tokio::task::JoinHandle;

use crate::cancel::CancelToken;
use crate::context::ContextItem;
use crate::error::TeamError;

/// Identificador estável de um agente dentro da equipe.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct AgentId(pub String);

impl AgentId {
    /// Cria um identificador a partir de um texto.
    #[must_use]
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    /// Identificador como texto.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for AgentId {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.0)
    }
}

/// Pedido de execução de um turno de agente.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AgentRequest {
    /// Agente executor.
    pub agent_id: AgentId,
    /// Papel do agente na equipe.
    pub role: String,
    /// Modelo sugerido (o executor pode sobrescrever).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Tarefa objetiva.
    pub task: String,
    /// Descrição longa da tarefa.
    #[serde(default)]
    pub description: String,
    /// Contexto já montado para o agente.
    #[serde(default)]
    pub context: Vec<ContextItem>,
    /// Schema JSON esperado da saída estruturada.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_schema: Option<serde_json::Value>,
    /// Escopos de escrita exigidos pela tarefa.
    #[serde(default)]
    pub required_write_scopes: Vec<String>,
}

/// Resultado de um turno de agente.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct AgentOutput {
    /// Resposta textual.
    #[serde(default)]
    pub text: String,
    /// Saída estruturada, quando solicitada.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub structured: Option<serde_json::Value>,
    /// Nomes das ferramentas chamadas.
    #[serde(default)]
    pub tool_calls: Vec<String>,
}

/// Executor de um turno de agente.
///
/// O host implementa este trait (normalmente delegando ao runtime de agente);
/// o `novidia-team` apenas orquestra.
#[async_trait]
pub trait AgentExecutor: Send + Sync {
    /// Executa um turno e devolve a saída do agente.
    async fn execute(&self, request: AgentRequest) -> Result<AgentOutput, TeamError>;
}

/// Pedido de execução de um subagente isolado.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SubagentRequest {
    /// Identificador da execução.
    pub id: String,
    /// Nome do subagente dentro da equipe.
    pub name: String,
    /// Tarefa a executar.
    pub task: String,
    /// Modelo sugerido.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Prompt de sistema próprio do subagente.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub system_prompt: Option<String>,
    /// Contexto isolado do subagente.
    #[serde(default)]
    pub context: Vec<ContextItem>,
    /// Schema JSON esperado da saída estruturada.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_schema: Option<serde_json::Value>,
    /// Limite de profundidade de delegação.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_depth: Option<u32>,
    /// Token de cancelamento cooperative da execução.
    #[serde(skip)]
    pub cancel: CancelToken,
}

/// Saída bruta de um subagente.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct SubagentOutput {
    /// Resposta textual.
    #[serde(default)]
    pub text: String,
    /// Saída estruturada.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub structured: Option<serde_json::Value>,
    /// Ferramentas chamadas.
    #[serde(default)]
    pub tool_calls: Vec<String>,
}

/// Executor de subagentes isolados.
#[async_trait]
pub trait SubagentRunner: Send + Sync {
    /// Executa a tarefa isolada e devolve a saída.
    async fn run(&self, request: SubagentRequest) -> Result<SubagentOutput, TeamError>;
}

/// Especificação de um subagente.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SubagentSpec {
    /// Nome do subagente.
    pub name: String,
    /// Tarefa a executar.
    pub task: String,
    /// Modelo sugerido.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Prompt de sistema próprio.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub system_prompt: Option<String>,
    /// Contexto inicial (copiado; o subagente nunca enxerga o contexto de
    /// outro subagente).
    #[serde(default)]
    pub context: Vec<ContextItem>,
    /// Schema JSON esperado da saída estruturada.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_schema: Option<serde_json::Value>,
    /// Limite de profundidade de delegação.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_depth: Option<u32>,
}

impl SubagentSpec {
    /// Cria uma especificação mínima (nome e tarefa).
    #[must_use]
    pub fn new(name: impl Into<String>, task: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            task: task.into(),
            model: None,
            system_prompt: None,
            context: Vec::new(),
            output_schema: None,
            max_depth: None,
        }
    }

    /// Define o modelo sugerido.
    #[must_use]
    pub fn with_model(mut self, model: impl Into<String>) -> Self {
        self.model = Some(model.into());
        self
    }

    /// Define o prompt de sistema próprio.
    #[must_use]
    pub fn with_system_prompt(mut self, prompt: impl Into<String>) -> Self {
        self.system_prompt = Some(prompt.into());
        self
    }

    /// Define o contexto inicial isolado.
    #[must_use]
    pub fn with_context(mut self, context: Vec<ContextItem>) -> Self {
        self.context = context;
        self
    }

    /// Define o schema da saída estruturada.
    #[must_use]
    pub fn with_output_schema(mut self, schema: serde_json::Value) -> Self {
        self.output_schema = Some(schema);
        self
    }
}

/// Tarefa assíncrona que executa um subagente.
type SubagentTaskHandle = JoinHandle<Result<SubagentResult, TeamError>>;

/// Estado do ciclo de vida de um subagente.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SubagentStatus {
    /// Criado, ainda não iniciado.
    Pending,
    /// Em execução.
    Running,
    /// Concluído com sucesso.
    Completed,
    /// Falhou.
    Failed,
    /// Cancelado.
    Cancelled,
}

/// Resultado final de um subagente.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SubagentResult {
    /// Identificador da execução.
    pub id: String,
    /// Nome do subagente.
    pub name: String,
    /// Resposta textual.
    pub text: String,
    /// Saída estruturada validada.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub structured: Option<serde_json::Value>,
    /// Ferramentas chamadas.
    #[serde(default)]
    pub tool_calls: Vec<String>,
    /// Estado final.
    pub status: SubagentStatus,
    /// Início da execução.
    pub started_at: DateTime<Utc>,
    /// Fim da execução.
    pub finished_at: DateTime<Utc>,
    /// Duração da execução.
    #[serde(with = "duration_millis")]
    pub duration: Duration,
}

mod duration_millis {
    use std::time::Duration;

    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(value: &Duration, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_u64(u64::try_from(value.as_millis()).unwrap_or(u64::MAX))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Duration, D::Error> {
        let millis = u64::deserialize(deserializer)?;
        Ok(Duration::from_millis(millis))
    }
}

/// Um subagente em execução, com contexto próprio e cancelamento.
pub struct Subagent {
    id: String,
    spec: SubagentSpec,
    context: Arc<Mutex<Vec<ContextItem>>>,
    status: Arc<Mutex<SubagentStatus>>,
    cancel: CancelToken,
    handle: Arc<Mutex<Option<SubagentTaskHandle>>>,
}

impl Subagent {
    /// Cria e inicia o subagente usando o executor informado.
    #[must_use]
    pub fn spawn(runner: Arc<dyn SubagentRunner>, spec: SubagentSpec) -> Self {
        let id = uuid::Uuid::new_v4().to_string();
        let context = Arc::new(Mutex::new(spec.context.clone()));
        let status = Arc::new(Mutex::new(SubagentStatus::Pending));
        let cancel = CancelToken::new();
        let handle_slot = Arc::new(Mutex::new(None));

        let request = SubagentRequest {
            id: id.clone(),
            name: spec.name.clone(),
            task: spec.task.clone(),
            model: spec.model.clone(),
            system_prompt: spec.system_prompt.clone(),
            context: spec.context.clone(),
            output_schema: spec.output_schema.clone(),
            max_depth: spec.max_depth,
            cancel: cancel.clone(),
        };

        let runner = Arc::clone(&runner);
        let task_status = Arc::clone(&status);
        let task_cancel = cancel.clone();
        let task_id = id.clone();
        let task_name = spec.name.clone();
        let schema = spec.output_schema.clone();

        let handle = tokio::spawn(async move {
            let started_at = Utc::now();
            let clock = std::time::Instant::now();
            if let Ok(mut guard) = task_status.lock() {
                *guard = SubagentStatus::Running;
            }
            if task_cancel.is_cancelled() {
                let mut guard = task_status.lock().map_err(|_| {
                    TeamError::Execution("estado do subagente corrompido".to_string())
                })?;
                *guard = SubagentStatus::Cancelled;
                return Err(TeamError::Cancelled);
            }
            let outcome = runner.run(request).await;
            let finished_at = Utc::now();
            let mut guard = task_status
                .lock()
                .map_err(|_| TeamError::Execution("estado do subagente corrompido".to_string()))?;
            match outcome {
                Ok(output) => {
                    if let Some(schema) = &schema {
                        let structured = output.structured.clone().ok_or_else(|| {
                            TeamError::InvalidStructuredOutput(format!(
                                "o subagente {task_name} não produziu saída estruturada"
                            ))
                        })?;
                        let violations = validate_against_schema(&structured, schema);
                        if !violations.is_empty() {
                            return Err(TeamError::InvalidStructuredOutput(format!(
                                "o subagente {task_name} produziu uma saída fora do schema: {violations:?}"
                            )));
                        }
                        *guard = SubagentStatus::Completed;
                        return Ok(SubagentResult {
                            id: task_id,
                            name: task_name,
                            text: output.text,
                            structured: Some(structured),
                            tool_calls: output.tool_calls,
                            status: SubagentStatus::Completed,
                            started_at,
                            finished_at,
                            duration: clock.elapsed(),
                        });
                    }
                    *guard = if task_cancel.is_cancelled() {
                        SubagentStatus::Cancelled
                    } else {
                        SubagentStatus::Completed
                    };
                    Ok(SubagentResult {
                        id: task_id,
                        name: task_name,
                        text: output.text,
                        structured: output.structured,
                        tool_calls: output.tool_calls,
                        status: *guard,
                        started_at,
                        finished_at,
                        duration: clock.elapsed(),
                    })
                }
                Err(error) => {
                    *guard = if task_cancel.is_cancelled() {
                        SubagentStatus::Cancelled
                    } else {
                        SubagentStatus::Failed
                    };
                    Err(error)
                }
            }
        });

        if let Ok(mut slot) = handle_slot.lock() {
            *slot = Some(handle);
        }

        Self {
            id,
            spec,
            context,
            status,
            cancel,
            handle: handle_slot,
        }
    }

    /// Identificador da execução.
    #[must_use]
    pub fn id(&self) -> &str {
        &self.id
    }

    /// Especificação do subagente.
    #[must_use]
    pub fn spec(&self) -> &SubagentSpec {
        &self.spec
    }

    /// Estado atual.
    #[must_use]
    pub fn status(&self) -> SubagentStatus {
        self.status
            .lock()
            .map(|guard| *guard)
            .unwrap_or(SubagentStatus::Failed)
    }

    /// Snapshot do contexto isolado do subagente.
    #[must_use]
    pub fn context(&self) -> Vec<ContextItem> {
        self.context
            .lock()
            .map(|guard| guard.clone())
            .unwrap_or_default()
    }

    /// Acrescenta um item ao contexto isolado deste subagente.
    pub fn push_context(&self, item: ContextItem) -> Result<(), TeamError> {
        let mut guard = self
            .context
            .lock()
            .map_err(|_| TeamError::Execution("contexto do subagente corrompido".to_string()))?;
        guard.push(item);
        Ok(())
    }

    /// Solicita o cancelamento da execução.
    pub fn cancel(&self) {
        self.cancel.cancel();
    }

    /// Aguarda o término da execução e devolve o resultado.
    pub async fn join(&self) -> Result<SubagentResult, TeamError> {
        let handle = {
            let mut slot = self.handle.lock().map_err(|_| {
                TeamError::Execution("execução do subagente corrompida".to_string())
            })?;
            slot.take()
        };
        let Some(handle) = handle else {
            return Err(TeamError::Execution(
                "a execução do subagente já foi consumida".to_string(),
            ));
        };
        match handle.await {
            Ok(result) => result,
            Err(error) => Err(TeamError::Execution(format!(
                "falha ao aguardar o subagente: {error}"
            ))),
        }
    }
}

/// Registro de subagentes, cada um com seu contexto isolado.
#[derive(Default)]
pub struct SubagentRegistry {
    entries: Mutex<BTreeMap<String, Arc<Subagent>>>,
}

impl SubagentRegistry {
    /// Cria um registro vazio.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Registra um subagente; nomes duplicados são recusados.
    pub fn register(&self, subagent: Arc<Subagent>) -> Result<(), TeamError> {
        let mut entries = self
            .entries
            .lock()
            .map_err(|_| TeamError::Execution("registro de subagentes corrompido".to_string()))?;
        let name = subagent.spec().name.clone();
        if entries.contains_key(&name) {
            return Err(TeamError::DuplicateAgent(name));
        }
        entries.insert(name, subagent);
        Ok(())
    }

    /// Recupera um subagente pelo nome.
    #[must_use]
    pub fn get(&self, name: &str) -> Option<Arc<Subagent>> {
        self.entries
            .lock()
            .ok()
            .and_then(|entries| entries.get(name).cloned())
    }

    /// Nomes registrados.
    #[must_use]
    pub fn names(&self) -> Vec<String> {
        self.entries
            .lock()
            .map(|entries| entries.keys().cloned().collect())
            .unwrap_or_default()
    }

    /// Acrescenta um item ao contexto de um subagente específico.
    pub fn push_context(&self, name: &str, item: ContextItem) -> Result<(), TeamError> {
        let subagent = self
            .get(name)
            .ok_or_else(|| TeamError::UnknownAgent(name.to_string()))?;
        subagent.push_context(item)
    }
}

/// Valida um valor JSON contra um subconjunto de JSON Schema.
///
/// Suporta: `type` (`object`, `array`, `string`, `number`, `integer`,
/// `boolean`, `null`), `required`, `properties`, `additionalProperties`,
/// `items` e `enum`.
#[must_use]
pub fn validate_against_schema(
    value: &serde_json::Value,
    schema: &serde_json::Value,
) -> Vec<String> {
    let mut violations = Vec::new();
    validate_value(value, schema, "$", &mut violations);
    violations
}

fn validate_value(
    value: &serde_json::Value,
    schema: &serde_json::Value,
    path: &str,
    violations: &mut Vec<String>,
) {
    let Some(schema) = schema.as_object() else {
        return;
    };

    if let Some(expected) = schema.get("type").and_then(|value| value.as_str()) {
        let ok = match expected {
            "object" => value.is_object(),
            "array" => value.is_array(),
            "string" => value.is_string(),
            "number" => value.is_number(),
            "integer" => value.is_i64() || value.is_u64(),
            "boolean" => value.is_boolean(),
            "null" => value.is_null(),
            _ => true,
        };
        if !ok {
            violations.push(format!("{path}: esperado tipo {expected}"));
            return;
        }
    }

    if let Some(options) = schema.get("enum").and_then(|value| value.as_array()) {
        if !options.contains(value) {
            violations.push(format!("{path}: valor fora do conjunto permitido"));
        }
    }

    if let Some(object) = value.as_object() {
        if let Some(required) = schema.get("required").and_then(|value| value.as_array()) {
            for name in required.iter().filter_map(|value| value.as_str()) {
                if !object.contains_key(name) {
                    violations.push(format!("{path}: propriedade obrigatória ausente: {name}"));
                }
            }
        }
        let properties = schema.get("properties").and_then(|value| value.as_object());
        if let Some(properties) = properties {
            for (name, sub_schema) in properties {
                if let Some(sub_value) = object.get(name) {
                    validate_value(sub_value, sub_schema, &format!("{path}.{name}"), violations);
                }
            }
        }
        if schema.get("additionalProperties") == Some(&serde_json::Value::Bool(false)) {
            for name in object.keys() {
                let known = properties.is_some_and(|properties| properties.contains_key(name));
                if !known {
                    violations.push(format!("{path}: propriedade não permitida: {name}"));
                }
            }
        }
    }

    if let Some(items) = value.as_array() {
        if let Some(item_schema) = schema.get("items") {
            for (index, item) in items.iter().enumerate() {
                validate_value(item, item_schema, &format!("{path}[{index}]"), violations);
            }
        }
    }
}
