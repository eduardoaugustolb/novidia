//! Vocabulário de workflow: identidade (`meta`), pedido de execução e
//! resultado estruturado.

use std::sync::Arc;

use novidia_agent::CancellationToken;
use serde_json::Value;

use crate::error::WorkflowError;

/// Fase declarada no bloco `meta`.
///
/// Fases agrupam trabalho para narração e relatórios; não impõem ordem de
/// execução (mesma semântica do harness original).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkflowPhase {
    /// Título da fase; o script casa com ele por string exata.
    pub title: String,
    /// Descrição curta da fase.
    pub detail: Option<String>,
    /// Provedor esperado para a fase (informativo).
    pub provider: Option<String>,
    /// Modelo esperado para a fase (informativo).
    pub model: Option<String>,
}

/// Identidade do workflow, entregue pelo modelo como JSON puro.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkflowMeta {
    /// Nome curto do workflow (kebab-case).
    pub name: String,
    /// Descrição de uma linha do que o workflow faz.
    pub description: String,
    /// Orientação sobre quando o workflow se aplica.
    pub when_to_use: Option<String>,
    /// Fases declaradas.
    pub phases: Vec<WorkflowPhase>,
}

impl WorkflowMeta {
    /// Meta mínima, com nome e descrição.
    #[must_use]
    pub fn new(name: impl Into<String>, description: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            description: description.into(),
            when_to_use: None,
            phases: Vec::new(),
        }
    }

    /// Valida e normaliza o bloco `meta`.
    ///
    /// Todas as violações são reunidas em uma única falha, como no harness
    /// original, para que o modelo corrija a chamada de uma vez.
    pub fn from_json(value: &Value) -> Result<Self, WorkflowError> {
        let Some(object) = value.as_object() else {
            return Err(WorkflowError::meta_invalid(&[
                "meta must be an object".to_owned()
            ]));
        };

        let mut violations = Vec::new();
        for key in object.keys() {
            if !matches!(
                key.as_str(),
                "name" | "description" | "whenToUse" | "phases"
            ) {
                violations.push(format!(
                    "meta.{key} is not a recognized field (name/description/whenToUse/phases)"
                ));
            }
        }

        let name = match object.get("name") {
            Some(Value::String(text)) if !text.is_empty() => Some(text.clone()),
            Some(Value::String(_)) => {
                violations.push("meta.name must be a non-empty string".to_owned());
                None
            }
            Some(_) => {
                violations.push("meta.name must be a non-empty string".to_owned());
                None
            }
            None => {
                violations.push("meta.name must be a non-empty string".to_owned());
                None
            }
        };

        let description = match object.get("description") {
            Some(Value::String(text)) if !text.is_empty() => Some(text.clone()),
            Some(Value::String(_)) => {
                violations.push("meta.description must be a non-empty string".to_owned());
                None
            }
            Some(_) => {
                violations.push("meta.description must be a non-empty string".to_owned());
                None
            }
            None => {
                violations.push("meta.description must be a non-empty string".to_owned());
                None
            }
        };

        let when_to_use = match object.get("whenToUse") {
            Some(Value::String(text)) => Some(text.clone()),
            Some(_) => {
                violations.push("meta.whenToUse must be a string".to_owned());
                None
            }
            None => None,
        };

        let mut phases = Vec::new();
        match object.get("phases") {
            None => {}
            Some(Value::Array(entries)) => {
                for (index, entry) in entries.iter().enumerate() {
                    if let Some(phase) = parse_phase(entry, index, &mut violations) {
                        phases.push(phase);
                    }
                }
            }
            Some(_) => violations.push("meta.phases must be an array".to_owned()),
        }

        if !violations.is_empty() {
            return Err(WorkflowError::meta_invalid(&violations));
        }

        Ok(Self {
            name: name.unwrap_or_default(),
            description: description.unwrap_or_default(),
            when_to_use,
            phases,
        })
    }
}

fn parse_phase(value: &Value, index: usize, violations: &mut Vec<String>) -> Option<WorkflowPhase> {
    let Some(object) = value.as_object() else {
        violations.push(format!("meta.phases[{index}] must be an object"));
        return None;
    };
    for key in object.keys() {
        if !matches!(key.as_str(), "title" | "detail" | "provider" | "model") {
            violations.push(format!(
                "meta.phases[{index}].{key} is not a recognized field"
            ));
        }
    }

    let title = match object.get("title") {
        Some(Value::String(text)) if !text.is_empty() => text.clone(),
        _ => {
            violations.push(format!(
                "meta.phases[{index}].title must be a non-empty string"
            ));
            return None;
        }
    };

    let mut optional = |field: &str| -> Option<String> {
        match object.get(field) {
            Some(Value::String(text)) => Some(text.clone()),
            Some(_) => {
                violations.push(format!("meta.phases[{index}].{field} must be a string"));
                None
            }
            None => None,
        }
    };

    Some(WorkflowPhase {
        title,
        detail: optional("detail"),
        provider: optional("provider"),
        model: optional("model"),
    })
}

/// Pedido de execução de um workflow.
///
/// O `cancel` é o sinal cooperativo da execução: o executor deve observá-lo
/// para encerrar subagentes e liberar recursos.
#[derive(Clone, Debug)]
pub struct WorkflowRequest {
    /// Script de orquestração, escrito pelo modelo.
    pub script: String,
    /// Identidade validada do workflow.
    pub meta: WorkflowMeta,
    /// Entrada opcional entregue ao script.
    pub args: Option<Value>,
    /// Sinal de cancelamento da execução.
    pub cancel: CancellationToken,
    /// Canal opcional de progresso ao vivo.
    pub progress: Option<Arc<dyn crate::executor::WorkflowProgressSink>>,
}

impl WorkflowRequest {
    /// Pedido mínimo, sem entrada e sem canal de progresso.
    #[must_use]
    pub fn new(script: impl Into<String>, meta: WorkflowMeta) -> Self {
        Self {
            script: script.into(),
            meta,
            args: None,
            cancel: CancellationToken::new(),
            progress: None,
        }
    }

    /// Define a entrada do script.
    #[must_use]
    pub fn with_args(mut self, args: Value) -> Self {
        self.args = Some(args);
        self
    }

    /// Define o canal de progresso.
    #[must_use]
    pub fn with_progress(
        mut self,
        progress: Arc<dyn crate::executor::WorkflowProgressSink>,
    ) -> Self {
        self.progress = Some(progress);
        self
    }
}

/// Estado final de uma etapa.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StepStatus {
    /// Concluída com sucesso.
    Completed,
    /// Falhou.
    Failed,
    /// Não executada (dependência pulada ou fase cancelada).
    Skipped,
    /// Cancelada.
    Cancelled,
}

/// Estado final de uma fase.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PhaseStatus {
    /// Todas as etapas da fase concluíram.
    Completed,
    /// Ao menos uma etapa da fase falhou.
    Failed,
    /// A fase não foi executada.
    Skipped,
    /// A fase foi cancelada.
    Cancelled,
}

/// Resultado de uma etapa.
#[derive(Clone, Debug, PartialEq)]
pub struct StepOutcome {
    /// Identificador da etapa.
    pub id: String,
    /// Estado final.
    pub status: StepStatus,
    /// Saída da etapa, quando concluída.
    pub output: Option<Value>,
    /// Mensagem de erro, quando falhou.
    pub error: Option<String>,
}

/// Resultado de uma fase.
#[derive(Clone, Debug, PartialEq)]
pub struct PhaseOutcome {
    /// Título da fase.
    pub title: String,
    /// Estado final da fase.
    pub status: PhaseStatus,
    /// Quantos subagentes a fase iniciou.
    pub agents_started: usize,
    /// Etapas da fase.
    pub steps: Vec<StepOutcome>,
}

/// Resultado estruturado de uma execução de workflow.
#[derive(Clone, Debug, PartialEq)]
pub struct WorkflowOutcome {
    /// Valor de retorno do script (`null` quando o script não retorna nada).
    pub value: Value,
    /// Quantos subagentes a execução iniciou.
    pub agents_started: usize,
    /// Fases executadas.
    pub phases: Vec<PhaseOutcome>,
    /// Narração do script (`log(...)`).
    pub logs: Vec<String>,
}

impl WorkflowOutcome {
    /// Resultado simples, sem fases nem narração.
    #[must_use]
    pub fn new(value: Value) -> Self {
        Self {
            value,
            agents_started: 0,
            phases: Vec::new(),
            logs: Vec::new(),
        }
    }
}
