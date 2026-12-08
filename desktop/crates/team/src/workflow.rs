//! Workflows: grafos de etapas com dependências, execução topológica,
//! retentativas, ramificações condicionais e relatório de execução.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use tokio::task::JoinSet;

use crate::cancel::CancelToken;
use crate::error::TeamError;

/// Condição avaliada contra as saídas já produzidas pelo workflow.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Condition {
    /// Sempre verdadeira.
    Always,
    /// Sempre falsa.
    Never,
    /// Igualdade com um valor da saída de uma etapa.
    Equals {
        /// Chave da saída (`id` da etapa ou `last`).
        key: String,
        /// Valor esperado.
        value: serde_json::Value,
    },
    /// Desigualdade com um valor da saída de uma etapa.
    NotEquals {
        /// Chave da saída (`id` da etapa ou `last`).
        key: String,
        /// Valor comparado.
        value: serde_json::Value,
    },
    /// A saída textual contém uma substring.
    Contains {
        /// Chave da saída.
        key: String,
        /// Substring procurada.
        value: String,
    },
    /// A saída é "verdadeira" (não nula, não `false`, não string vazia).
    Truthy {
        /// Chave da saída.
        key: String,
    },
}

impl Condition {
    /// Avalia a condição contra o contexto do workflow.
    #[must_use]
    pub fn evaluate(&self, context: &WorkflowContext) -> bool {
        match self {
            Condition::Always => true,
            Condition::Never => false,
            Condition::Equals { key, value } => context.get(key) == Some(value),
            Condition::NotEquals { key, value } => context.get(key) != Some(value),
            Condition::Contains { key, value } => context
                .get(key)
                .and_then(|value| value.as_str())
                .is_some_and(|text| text.contains(value.as_str())),
            Condition::Truthy { key } => context.get(key).is_some_and(truthy),
        }
    }
}

fn truthy(value: &serde_json::Value) -> bool {
    match value {
        serde_json::Value::Null => false,
        serde_json::Value::Bool(flag) => *flag,
        serde_json::Value::String(text) => !text.is_empty(),
        serde_json::Value::Array(items) => !items.is_empty(),
        serde_json::Value::Object(map) => !map.is_empty(),
        _ => true,
    }
}

/// Contexto visível às etapas: saídas das etapas concluídas.
#[derive(Clone, Debug, Default)]
pub struct WorkflowContext {
    outputs: BTreeMap<String, serde_json::Value>,
    last: Option<serde_json::Value>,
}

impl WorkflowContext {
    /// Cria um contexto vazio.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Registra a saída de uma etapa.
    pub fn insert(&mut self, step: impl Into<String>, value: serde_json::Value) {
        self.last = Some(value.clone());
        self.outputs.insert(step.into(), value);
    }

    /// Valor de uma chave: o identificador de uma etapa ou `last`.
    #[must_use]
    pub fn get(&self, key: &str) -> Option<&serde_json::Value> {
        if key == "last" {
            return self.last.as_ref();
        }
        self.outputs.get(key)
    }

    /// Todas as saídas registradas.
    #[must_use]
    pub fn outputs(&self) -> &BTreeMap<String, serde_json::Value> {
        &self.outputs
    }
}

/// Ramo de uma etapa de decisão.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct BranchCase {
    /// Condição avaliada no momento da execução.
    pub when: Condition,
    /// Etapa alvo quando a condição é verdadeira.
    pub target: String,
}

/// O que uma etapa faz.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum StepKind {
    /// Delega a etapa a um agente da equipe.
    Agent {
        /// Papel do agente responsável.
        role: String,
        /// Instrução enviada ao agente.
        prompt: String,
    },
    /// Executa uma ferramenta.
    Tool {
        /// Nome da ferramenta.
        tool: String,
        /// Argumentos da ferramenta.
        #[serde(default)]
        arguments: serde_json::Value,
    },
    /// Decide o próximo caminho do grafo.
    Branch {
        /// Ramos avaliados em ordem.
        #[serde(default)]
        cases: Vec<BranchCase>,
        /// Destino quando nenhum caso casa.
        #[serde(default)]
        default_target: Option<String>,
    },
}

/// Uma etapa do workflow.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct WorkflowStep {
    /// Identificador único da etapa.
    pub id: String,
    /// Nome legível.
    #[serde(default)]
    pub name: String,
    /// Etapas que precisam terminar com sucesso antes desta.
    #[serde(default)]
    pub depends_on: Vec<String>,
    /// Número máximo de tentativas (1 = sem retentativa).
    #[serde(default = "default_attempts")]
    pub max_attempts: u32,
    /// Espera entre tentativas.
    #[serde(default)]
    pub retry_delay: Duration,
    /// Condição de execução; `None` significa "sempre".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub when: Option<Condition>,
    /// Ação executada pela etapa.
    pub kind: StepKind,
}

fn default_attempts() -> u32 {
    1
}

impl WorkflowStep {
    /// Cria uma etapa com uma tentativa e sem condição.
    #[must_use]
    pub fn new(id: impl Into<String>, kind: StepKind) -> Self {
        let id = id.into();
        Self {
            name: id.clone(),
            id,
            depends_on: Vec::new(),
            max_attempts: 1,
            retry_delay: Duration::ZERO,
            when: None,
            kind,
        }
    }

    /// Declara dependências.
    #[must_use]
    pub fn with_dependencies(
        mut self,
        dependencies: impl IntoIterator<Item = impl Into<String>>,
    ) -> Self {
        self.depends_on = dependencies.into_iter().map(Into::into).collect();
        self
    }

    /// Configura a política de retentativa.
    #[must_use]
    pub fn with_retries(mut self, max_attempts: u32, retry_delay: Duration) -> Self {
        self.max_attempts = max_attempts.max(1);
        self.retry_delay = retry_delay;
        self
    }

    /// Configura a condição de execução.
    #[must_use]
    pub fn with_condition(mut self, condition: Condition) -> Self {
        self.when = Some(condition);
        self
    }
}

/// Saída produced por uma etapa.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct StepOutput {
    /// Valor da etapa.
    #[serde(default)]
    pub value: serde_json::Value,
    /// Destino escolhido por uma etapa de decisão.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch_target: Option<String>,
}

impl StepOutput {
    /// Cria uma saída sem ramificação.
    #[must_use]
    pub fn value(value: serde_json::Value) -> Self {
        Self {
            value,
            branch_target: None,
        }
    }

    /// Cria uma saída de decisão apontando para `target`.
    #[must_use]
    pub fn branch(target: impl Into<String>) -> Self {
        Self {
            value: serde_json::Value::Null,
            branch_target: Some(target.into()),
        }
    }
}

/// Executor das etapas de um workflow.
#[async_trait]
pub trait WorkflowExecutor: Send + Sync {
    /// Executa uma etapa e devolve sua saída.
    async fn execute_step(
        &self,
        step: &WorkflowStep,
        context: &WorkflowContext,
    ) -> Result<StepOutput, TeamError>;
}

/// Estado final de uma etapa.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StepStatus {
    /// Concluída com sucesso.
    Completed,
    /// Falhou após exhausting as tentativas.
    Failed,
    /// Não executada (condição falsa, ramo não escolhido ou dependência
    /// pulada).
    Skipped,
    /// Cancelada.
    Cancelled,
}

/// Relatório de uma etapa.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct StepReport {
    /// Identificador da etapa.
    pub id: String,
    /// Nome da etapa.
    pub name: String,
    /// Estado final.
    pub status: StepStatus,
    /// Tentativas executadas.
    pub attempts: u32,
    /// Saída da etapa, quando concluída.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output: Option<serde_json::Value>,
    /// Mensagem de erro, quando falhou.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// Motivo do descarte, quando pulada.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// Início da etapa.
    pub started_at: DateTime<Utc>,
    /// Fim da etapa.
    pub finished_at: DateTime<Utc>,
}

/// Estado final do workflow.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkflowStatus {
    /// Todas as etapas executáveis concluíram.
    Completed,
    /// Pelo menos uma etapa falhou.
    Failed,
    /// A execução foi cancelada.
    Cancelled,
}

/// Relatório de execução do workflow.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct WorkflowReport {
    /// Nome do workflow.
    pub workflow: String,
    /// Estado final.
    pub status: WorkflowStatus,
    /// Relatório de cada etapa, na ordem topológica.
    pub steps: Vec<StepReport>,
    /// Início da execução.
    pub started_at: DateTime<Utc>,
    /// Fim da execução.
    pub finished_at: DateTime<Utc>,
}

impl WorkflowReport {
    /// Etapa com o identificador informado.
    #[must_use]
    pub fn step(&self, id: &str) -> Option<&StepReport> {
        self.steps.iter().find(|report| report.id == id)
    }

    /// Primeiro erro encontrado no relatório.
    #[must_use]
    pub fn failure(&self) -> Option<&StepReport> {
        self.steps
            .iter()
            .find(|report| report.status == StepStatus::Failed)
    }
}

/// Grafo de etapas executáveis em ordem topológica.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Workflow {
    /// Nome do workflow.
    pub name: String,
    /// Etapas do grafo.
    pub steps: Vec<WorkflowStep>,
}

impl Workflow {
    /// Cria um workflow vazio.
    #[must_use]
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            steps: Vec::new(),
        }
    }

    /// Acrescenta uma etapa; dependências são validadas na adição.
    pub fn add_step(&mut self, step: WorkflowStep) -> Result<(), TeamError> {
        if self.steps.iter().any(|existing| existing.id == step.id) {
            return Err(TeamError::DuplicateStep(step.id));
        }
        for dependency in &step.depends_on {
            if dependency == &step.id {
                return Err(TeamError::WorkflowCycle(vec![step.id.clone()]));
            }
            if !self.steps.iter().any(|existing| &existing.id == dependency) {
                return Err(TeamError::MissingDependency {
                    step: step.id.clone(),
                    dependency: dependency.clone(),
                });
            }
        }
        self.steps.push(step);
        Ok(())
    }

    /// Carrega um workflow a partir de YAML.
    pub fn from_yaml(yaml: &str) -> Result<Workflow, TeamError> {
        let workflow: Workflow = serde_yaml::from_str(yaml)
            .map_err(|error| TeamError::Serialization(error.to_string()))?;
        let mut validated = Workflow {
            name: workflow.name,
            steps: Vec::new(),
        };
        for step in workflow.steps {
            validated.add_step(step)?;
        }
        Ok(validated)
    }

    /// Serializa o workflow para YAML.
    pub fn to_yaml(&self) -> Result<String, TeamError> {
        serde_yaml::to_string(self).map_err(|error| TeamError::Serialization(error.to_string()))
    }

    /// Etapa pelo identificador.
    pub fn step(&self, id: &str) -> Result<&WorkflowStep, TeamError> {
        self.steps
            .iter()
            .find(|step| step.id == id)
            .ok_or_else(|| TeamError::UnknownStep(id.to_string()))
    }

    /// Ordenação topológica estável (ordem de inserção como desempate).
    pub fn topological_order(&self) -> Result<Vec<String>, TeamError> {
        let mut indegree: BTreeMap<&str, usize> = BTreeMap::new();
        let mut dependents: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
        for step in &self.steps {
            indegree.entry(step.id.as_str()).or_insert(0);
            for dependency in &step.depends_on {
                if !self.steps.iter().any(|other| &other.id == dependency) {
                    return Err(TeamError::MissingDependency {
                        step: step.id.clone(),
                        dependency: dependency.clone(),
                    });
                }
                *indegree.entry(step.id.as_str()).or_insert(0) += 1;
                dependents
                    .entry(dependency.as_str())
                    .or_default()
                    .push(step.id.as_str());
            }
        }

        let mut ready: Vec<&str> = self
            .steps
            .iter()
            .filter(|step| indegree.get(step.id.as_str()).copied().unwrap_or(0) == 0)
            .map(|step| step.id.as_str())
            .collect();

        let mut order: Vec<String> = Vec::with_capacity(self.steps.len());
        let mut seen: BTreeSet<&str> = BTreeSet::new();
        while let Some(current) = ready.pop() {
            if !seen.insert(current) {
                continue;
            }
            order.push(current.to_string());
            let mut newly_ready: Vec<&str> = Vec::new();
            if let Some(children) = dependents.get(current) {
                for child in children {
                    if let Some(degree) = indegree.get_mut(*child) {
                        *degree = degree.saturating_sub(1);
                        if *degree == 0 {
                            newly_ready.push(child);
                        }
                    }
                }
            }
            // Mantém a ordem de inserção entre as etapas liberadas.
            newly_ready.sort_by_key(|id| {
                self.steps
                    .iter()
                    .position(|step| step.id.as_str() == *id)
                    .unwrap_or(usize::MAX)
            });
            for id in newly_ready {
                ready.push(id);
            }
            ready.sort_by_key(|id| {
                self.steps
                    .iter()
                    .position(|step| step.id.as_str() == *id)
                    .unwrap_or(usize::MAX)
            });
        }

        if order.len() != self.steps.len() {
            let remaining: Vec<String> = self
                .steps
                .iter()
                .filter(|step| !order.iter().any(|id| id == &step.id))
                .map(|step| step.id.clone())
                .collect();
            return Err(TeamError::WorkflowCycle(remaining));
        }
        Ok(order)
    }

    /// Executa o workflow.
    pub async fn run(
        &self,
        executor: Arc<dyn WorkflowExecutor>,
    ) -> Result<WorkflowReport, TeamError> {
        self.run_with(executor, None).await
    }

    /// Executa o workflow com cancelamento cooperativo.
    pub async fn run_with(
        &self,
        executor: Arc<dyn WorkflowExecutor>,
        cancel: Option<&CancelToken>,
    ) -> Result<WorkflowReport, TeamError> {
        let order = self.topological_order()?;
        let started_at = Utc::now();

        let mut reports: BTreeMap<String, StepReport> = BTreeMap::new();
        let mut context = WorkflowContext::new();
        let mut pending: Vec<String> = order.clone();
        let mut skipped_by_branch: BTreeSet<String> = BTreeSet::new();

        while !pending.is_empty() {
            if cancel.is_some_and(|token| token.is_cancelled()) {
                for id in &pending {
                    let step = self.step(id)?;
                    reports.insert(
                        id.clone(),
                        StepReport {
                            id: step.id.clone(),
                            name: step.name.clone(),
                            status: StepStatus::Cancelled,
                            attempts: 0,
                            output: None,
                            error: None,
                            reason: Some("execução cancelada".into()),
                            started_at: Utc::now(),
                            finished_at: Utc::now(),
                        },
                    );
                }
                pending.clear();
                break;
            }

            // Resolve dependências já puladas/falhas e condições falsas.
            let mut remaining: Vec<String> = Vec::new();
            for id in pending {
                let step = self.step(&id)?.clone();
                let blocked = step.depends_on.iter().any(|dependency| {
                    reports
                        .get(dependency)
                        .is_some_and(|report| report.status != StepStatus::Completed)
                });
                let branch_skipped = skipped_by_branch.contains(&id);
                let condition_false = step
                    .when
                    .as_ref()
                    .is_some_and(|condition| !condition.evaluate(&context));
                if blocked || branch_skipped || condition_false {
                    let reason = if branch_skipped {
                        "ramo não escolhido".to_string()
                    } else if condition_false {
                        "condição não satisfeita".to_string()
                    } else {
                        "dependência não concluída".to_string()
                    };
                    let now = Utc::now();
                    reports.insert(
                        id.clone(),
                        StepReport {
                            id: step.id.clone(),
                            name: step.name.clone(),
                            status: StepStatus::Skipped,
                            attempts: 0,
                            output: None,
                            error: None,
                            reason: Some(reason),
                            started_at: now,
                            finished_at: now,
                        },
                    );
                } else {
                    remaining.push(id);
                }
            }
            pending = remaining;
            if pending.is_empty() {
                break;
            }

            // Etapas prontas: dependências concluídas.
            let mut ready: Vec<String> = Vec::new();
            let mut blocked: Vec<String> = Vec::new();
            for id in &pending {
                let step = self.step(id)?;
                let is_ready = step.depends_on.iter().all(|dependency| {
                    reports
                        .get(dependency)
                        .is_some_and(|report| report.status == StepStatus::Completed)
                });
                if is_ready {
                    ready.push(id.clone());
                } else {
                    blocked.push(id.clone());
                }
            }
            if ready.is_empty() {
                return Err(TeamError::WorkflowCycle(pending));
            }
            pending = blocked;

            let snapshot = context.clone();
            let mut set = JoinSet::new();
            for id in ready {
                let step = self.step(&id)?.clone();
                let executor = Arc::clone(&executor);
                let snapshot = snapshot.clone();
                set.spawn(
                    async move { execute_step_with_retries(&step, executor, snapshot).await },
                );
            }

            let mut batch: Vec<(StepReport, Option<serde_json::Value>, Option<String>)> =
                Vec::new();
            while let Some(joined) = set.join_next().await {
                match joined {
                    Ok(result) => batch.push(result),
                    Err(error) => {
                        return Err(TeamError::Execution(format!(
                            "falha ao executar etapa do workflow: {error}"
                        )));
                    }
                }
            }

            for (report, output, branch_target) in batch {
                if let Some(output) = &output {
                    context.insert(report.id.clone(), output.clone());
                }
                if let Some(target) = branch_target {
                    // Os ramos não escolhidos são pulados; o alvo continua.
                    let step = self.step(&report.id)?;
                    if let StepKind::Branch {
                        cases,
                        default_target,
                    } = &step.kind
                    {
                        for case in cases {
                            if case.target != target {
                                skipped_by_branch.insert(case.target.clone());
                            }
                        }
                        if let Some(default_target) = default_target {
                            if *default_target != target {
                                skipped_by_branch.insert(default_target.clone());
                            }
                        }
                    }
                }
                reports.insert(report.id.clone(), report);
            }
        }

        let steps: Vec<StepReport> = order
            .iter()
            .filter_map(|id| reports.get(id).cloned())
            .collect();
        let status = if cancel.is_some_and(|token| token.is_cancelled()) {
            WorkflowStatus::Cancelled
        } else if steps
            .iter()
            .any(|report| report.status == StepStatus::Failed)
        {
            WorkflowStatus::Failed
        } else {
            WorkflowStatus::Completed
        };

        Ok(WorkflowReport {
            workflow: self.name.clone(),
            status,
            steps,
            started_at,
            finished_at: Utc::now(),
        })
    }
}

async fn execute_step_with_retries(
    step: &WorkflowStep,
    executor: Arc<dyn WorkflowExecutor>,
    context: WorkflowContext,
) -> (StepReport, Option<serde_json::Value>, Option<String>) {
    let max_attempts = step.max_attempts.max(1);
    let mut attempts = 0u32;
    loop {
        attempts += 1;
        let started_at = Utc::now();
        match executor.execute_step(step, &context).await {
            Ok(output) => {
                let branch_target = output.branch_target.clone();
                return (
                    StepReport {
                        id: step.id.clone(),
                        name: step.name.clone(),
                        status: StepStatus::Completed,
                        attempts,
                        output: Some(output.value.clone()),
                        error: None,
                        reason: None,
                        started_at,
                        finished_at: Utc::now(),
                    },
                    Some(output.value),
                    branch_target,
                );
            }
            Err(error) => {
                if attempts >= max_attempts {
                    return (
                        StepReport {
                            id: step.id.clone(),
                            name: step.name.clone(),
                            status: StepStatus::Failed,
                            attempts,
                            output: None,
                            error: Some(error.to_string()),
                            reason: None,
                            started_at,
                            finished_at: Utc::now(),
                        },
                        None,
                        None,
                    );
                }
                if !step.retry_delay.is_zero() {
                    tokio::time::sleep(step.retry_delay).await;
                }
            }
        }
    }
}
