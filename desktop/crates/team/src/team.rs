//! Equipe de agentes: papéis, modelo, escopo de acesso, distribuição de
//! tarefas e agregação de resultados.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use tokio::task::JoinSet;

use crate::context::ContextItem;
use crate::error::TeamError;
use crate::subagent::{AgentExecutor, AgentId, AgentOutput, AgentRequest};

/// Escopo de acesso concedido a um agente.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AccessScope {
    /// Apenas leitura.
    ReadOnly,
    /// Escrita dentro de um conjunto de caminhos.
    Write {
        /// Caminhos graváveis.
        paths: Vec<PathBuf>,
    },
    /// Execução de um conjunto de comandos.
    Execute {
        /// Comandos permitidos (padrões globais).
        commands: Vec<String>,
    },
    /// Acesso total.
    Full,
}

impl AccessScope {
    /// Informa se o agente pode gravar no caminho informado.
    #[must_use]
    pub fn allows_write(&self, path: &Path) -> bool {
        match self {
            AccessScope::ReadOnly => false,
            AccessScope::Write { paths } => paths.iter().any(|root| path_is_within(path, root)),
            AccessScope::Execute { .. } => false,
            AccessScope::Full => true,
        }
    }

    /// Informa se o agente pode executar o comando informado.
    #[must_use]
    pub fn allows_command(&self, command: &str) -> bool {
        match self {
            AccessScope::ReadOnly => false,
            AccessScope::Write { .. } => false,
            AccessScope::Execute { commands } => commands
                .iter()
                .any(|pattern| crate::guard::glob_match(pattern, command)),
            AccessScope::Full => true,
        }
    }

    /// Representação textual do escopo, usada nas mensagens de erro.
    #[must_use]
    pub fn describe(&self) -> String {
        match self {
            AccessScope::ReadOnly => "somente leitura".to_string(),
            AccessScope::Write { paths } => format!(
                "escrita em {}",
                paths
                    .iter()
                    .map(|path| path.to_string_lossy().to_string())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            AccessScope::Execute { commands } => format!(
                "execução de {}",
                commands
                    .iter()
                    .map(|pattern| pattern.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            AccessScope::Full => "acesso total".to_string(),
        }
    }
}

/// Verifica se `path` está dentro de `root` (ou é o próprio `root`).
#[must_use]
pub fn path_is_within(path: &Path, root: &Path) -> bool {
    let path = path.to_string_lossy().replace('\\', "/");
    let root = root.to_string_lossy().replace('\\', "/");
    if path == root {
        return true;
    }
    let root = root.trim_end_matches('/');
    path.starts_with(&format!("{root}/"))
}

/// Definição de um agente da equipe.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AgentSpec {
    /// Identificador do agente.
    pub id: AgentId,
    /// Nome legível.
    pub name: String,
    /// Papel do agente (por exemplo, `reviewer`).
    pub role: String,
    /// Modelo preferido.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Descrição das responsabilidades.
    #[serde(default)]
    pub description: String,
    /// Escopo de acesso.
    pub scope: AccessScope,
    /// Skills disponíveis para o agente.
    #[serde(default)]
    pub skills: Vec<String>,
    /// Quantidade de tarefas simultâneas.
    #[serde(default = "default_parallelism")]
    pub max_parallel_tasks: usize,
}

fn default_parallelism() -> usize {
    1
}

impl AgentSpec {
    /// Cria um agente com papel e escopo somente leitura.
    #[must_use]
    pub fn new(id: AgentId, name: impl Into<String>, role: impl Into<String>) -> Self {
        let name = name.into();
        Self {
            id,
            name,
            role: role.into(),
            model: None,
            description: String::new(),
            scope: AccessScope::ReadOnly,
            skills: Vec::new(),
            max_parallel_tasks: default_parallelism(),
        }
    }

    /// Define o modelo do agente.
    #[must_use]
    pub fn with_model(mut self, model: impl Into<String>) -> Self {
        self.model = Some(model.into());
        self
    }

    /// Define a descrição do agente.
    #[must_use]
    pub fn with_description(mut self, description: impl Into<String>) -> Self {
        self.description = description.into();
        self
    }

    /// Define o escopo de acesso.
    #[must_use]
    pub fn with_scope(mut self, scope: AccessScope) -> Self {
        self.scope = scope;
        self
    }

    /// Define o paralelismo do agente.
    #[must_use]
    pub fn with_parallelism(mut self, parallelism: usize) -> Self {
        self.max_parallel_tasks = parallelism.max(1);
        self
    }
}

/// Estado de uma tarefa do quadro da equipe.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskStatus {
    /// Aguardando execução.
    Pending,
    /// Em execução.
    InProgress,
    /// Concluída com sucesso.
    Completed,
    /// Falhou.
    Failed,
    /// Cancelada.
    Cancelled,
}

/// Tarefa do quadro compartilhado da equipe.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TeamTask {
    /// Identificador da tarefa.
    pub id: String,
    /// Título curto.
    pub subject: String,
    /// Descrição longa.
    #[serde(default)]
    pub description: String,
    /// Estado atual.
    pub status: TaskStatus,
    /// Agente responsável.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner: Option<AgentId>,
    /// Tarefas que precisam terminar antes desta.
    #[serde(default)]
    pub blocked_by: Vec<String>,
    /// Escopos de escrita exigidos.
    #[serde(default)]
    pub write_scopes: Vec<String>,
    /// Revisão da tarefa (incrementa a cada mutação).
    pub revision: u64,
}

impl TeamTask {
    /// Cria uma tarefa pendente.
    #[must_use]
    pub fn new(
        id: impl Into<String>,
        subject: impl Into<String>,
        description: impl Into<String>,
    ) -> Self {
        let id = id.into();
        Self {
            id,
            subject: subject.into(),
            description: description.into(),
            status: TaskStatus::Pending,
            owner: None,
            blocked_by: Vec::new(),
            write_scopes: Vec::new(),
            revision: 0,
        }
    }
}

/// Solicitação de distribuição de tarefa.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TaskRequest {
    /// Identificador da tarefa.
    pub id: String,
    /// Título curto.
    pub subject: String,
    /// Descrição longa.
    #[serde(default)]
    pub description: String,
    /// Papel desejado (opcional).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preferred_role: Option<String>,
    /// Escopos de escrita exigidos.
    #[serde(default)]
    pub required_write_scopes: Vec<String>,
    /// Dependências entre tarefas.
    #[serde(default)]
    pub blocked_by: Vec<String>,
}

impl TaskRequest {
    /// Cria um pedido de tarefa.
    #[must_use]
    pub fn new(id: impl Into<String>, subject: impl Into<String>) -> Self {
        let id = id.into();
        Self {
            subject: subject.into(),
            description: String::new(),
            id,
            preferred_role: None,
            required_write_scopes: Vec::new(),
            blocked_by: Vec::new(),
        }
    }

    /// Define o papel desejado.
    #[must_use]
    pub fn with_role(mut self, role: impl Into<String>) -> Self {
        self.preferred_role = Some(role.into());
        self
    }

    /// Define as dependências.
    #[must_use]
    pub fn with_dependencies(mut self, dependencies: Vec<String>) -> Self {
        self.blocked_by = dependencies;
        self
    }

    /// Define os escopos de escrita exigidos.
    #[must_use]
    pub fn with_write_scopes(mut self, scopes: Vec<String>) -> Self {
        self.required_write_scopes = scopes;
        self
    }
}

/// Distribuição de uma tarefa para um agente.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TaskAssignment {
    /// Tarefa distribuída.
    pub task_id: String,
    /// Agente responsável.
    pub agent_id: AgentId,
    /// Papel do agente.
    pub role: String,
    /// Modelo do agente.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
}

/// Resultado de uma tarefa executada por um agente.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AgentTaskResult {
    /// Tarefa executada.
    pub task_id: String,
    /// Agente executor.
    pub agent_id: AgentId,
    /// Saída do agente.
    pub output: AgentOutput,
    /// Mensagem de erro, quando a tarefa falhou.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// Início da tarefa.
    pub started_at: DateTime<Utc>,
    /// Fim da tarefa.
    pub finished_at: DateTime<Utc>,
}

/// Relatório agregado da equipe.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TeamReport {
    /// Nome da equipe.
    pub team: String,
    /// Resultados por tarefa.
    pub results: Vec<AgentTaskResult>,
    /// Quantidade de tarefas concluídas.
    pub successes: usize,
    /// Quantidade de tarefas com falha.
    pub failures: usize,
    /// Saídas agrupadas por agente.
    pub by_agent: BTreeMap<String, Vec<String>>,
    /// Resumo textual concatenado.
    pub summary: String,
}

/// Uma equipe de agentes.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Team {
    /// Nome da equipe.
    pub name: String,
    /// Agentes da equipe.
    pub agents: Vec<AgentSpec>,
    /// Quadro de tarefas compartilhadas.
    pub tasks: BTreeMap<String, TeamTask>,
}

impl Team {
    /// Cria uma equipe vazia.
    #[must_use]
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            agents: Vec::new(),
            tasks: BTreeMap::new(),
        }
    }

    /// Acrescenta um agente; identificadores duplicados são recusados.
    pub fn add_agent(&mut self, agent: AgentSpec) -> Result<(), TeamError> {
        if self.agents.iter().any(|existing| existing.id == agent.id) {
            return Err(TeamError::DuplicateAgent(agent.id.to_string()));
        }
        self.agents.push(agent);
        Ok(())
    }

    /// Carrega uma equipe a partir de YAML.
    pub fn from_yaml(yaml: &str) -> Result<Team, TeamError> {
        let team: Team = serde_yaml::from_str(yaml)
            .map_err(|error| TeamError::Serialization(error.to_string()))?;
        let mut validated = Team {
            name: team.name,
            agents: Vec::new(),
            tasks: team.tasks,
        };
        for agent in team.agents {
            validated.add_agent(agent)?;
        }
        Ok(validated)
    }

    /// Serializa a equipe para YAML.
    pub fn to_yaml(&self) -> Result<String, TeamError> {
        serde_yaml::to_string(self).map_err(|error| TeamError::Serialization(error.to_string()))
    }

    /// Agente pelo identificador.
    #[must_use]
    pub fn agent(&self, id: &AgentId) -> Option<&AgentSpec> {
        self.agents.iter().find(|agent| &agent.id == id)
    }

    /// Agentes com um papel específico.
    #[must_use]
    pub fn agents_with_role(&self, role: &str) -> Vec<&AgentSpec> {
        self.agents
            .iter()
            .filter(|agent| agent.role == role)
            .collect()
    }

    /// Acrescenta uma tarefa ao quadro compartilhado.
    pub fn add_task(&mut self, task: TeamTask) -> Result<(), TeamError> {
        if self.tasks.contains_key(&task.id) {
            return Err(TeamError::DuplicateTask(task.id));
        }
        for dependency in &task.blocked_by {
            if !self.tasks.contains_key(dependency) {
                return Err(TeamError::MissingDependency {
                    step: task.id.clone(),
                    dependency: dependency.clone(),
                });
            }
        }
        self.tasks.insert(task.id.clone(), task);
        Ok(())
    }

    /// Distribui tarefas entre os agentes da equipe.
    ///
    /// A escolha considera o papel pedido, o escopo de acesso exigido e a
    /// carga atual de cada agente (o agente menos carregado vence).
    pub fn distribute(&mut self, tasks: &[TaskRequest]) -> Result<Vec<TaskAssignment>, TeamError> {
        let mut load: BTreeMap<String, usize> = BTreeMap::new();
        for agent in &self.agents {
            load.insert(agent.id.to_string(), 0);
        }
        let mut assignments = Vec::new();

        for request in tasks {
            if self.tasks.contains_key(&request.id) {
                return Err(TeamError::DuplicateTask(request.id.clone()));
            }
            for dependency in &request.blocked_by {
                if !self.tasks.contains_key(dependency) {
                    return Err(TeamError::MissingDependency {
                        step: request.id.clone(),
                        dependency: dependency.clone(),
                    });
                }
            }

            let candidates: Vec<&AgentSpec> = match &request.preferred_role {
                Some(role) => self.agents_with_role(role),
                None => self.agents.iter().collect(),
            };
            if candidates.is_empty() {
                return Err(TeamError::NoAgentAvailable {
                    task: request.id.clone(),
                });
            }

            let selected = candidates
                .iter()
                .filter(|agent| self.scope_satisfies(agent, request))
                .min_by_key(|agent| {
                    (
                        load.get(&agent.id.to_string()).copied().unwrap_or(0),
                        agent.id.to_string(),
                    )
                })
                .copied();

            let Some(agent) = selected else {
                let role = request.preferred_role.clone().unwrap_or_default();
                return Err(TeamError::ScopeDenied {
                    agent: role,
                    scope: request.required_write_scopes.join(", "),
                });
            };

            *load.entry(agent.id.to_string()).or_insert(0) += 1;

            let assignment = TaskAssignment {
                task_id: request.id.clone(),
                agent_id: agent.id.clone(),
                role: agent.role.clone(),
                model: agent.model.clone(),
            };
            assignments.push(assignment);

            let mut task = TeamTask::new(
                request.id.clone(),
                request.subject.clone(),
                request.description.clone(),
            );
            task.owner = Some(agent.id.clone());
            task.blocked_by = request.blocked_by.clone();
            task.write_scopes = request.required_write_scopes.clone();
            task.status = TaskStatus::InProgress;
            self.tasks.insert(task.id.clone(), task);
        }

        Ok(assignments)
    }

    fn scope_satisfies(&self, agent: &AgentSpec, request: &TaskRequest) -> bool {
        request.required_write_scopes.iter().all(|scope| {
            agent.scope.allows_write(Path::new(scope)) || agent.scope == AccessScope::Full
        })
    }

    /// Executa as tarefas distribuídas em paralelo e agrega os resultados.
    pub async fn execute(
        &mut self,
        executor: Arc<dyn AgentExecutor>,
        tasks: &[TaskRequest],
        context: Vec<ContextItem>,
    ) -> Result<TeamReport, TeamError> {
        let assignments = self.distribute(tasks)?;
        let mut set = JoinSet::new();

        for assignment in assignments {
            let Some(agent) = self.agent(&assignment.agent_id).cloned() else {
                return Err(TeamError::UnknownAgent(assignment.agent_id.to_string()));
            };
            let Some(task) = self.tasks.get(&assignment.task_id).cloned() else {
                return Err(TeamError::UnknownTask(assignment.task_id.clone()));
            };
            let executor = Arc::clone(&executor);
            let context = context.clone();
            set.spawn(async move {
                let started_at = Utc::now();
                let request = AgentRequest {
                    agent_id: agent.id.clone(),
                    role: agent.role.clone(),
                    model: agent.model.clone(),
                    task: task.subject.clone(),
                    description: task.description.clone(),
                    context,
                    output_schema: None,
                    required_write_scopes: task.write_scopes.clone(),
                };
                let outcome = executor.execute(request).await;
                let finished_at = Utc::now();
                match outcome {
                    Ok(output) => AgentTaskResult {
                        task_id: task.id.clone(),
                        agent_id: agent.id.clone(),
                        output,
                        error: None,
                        started_at,
                        finished_at,
                    },
                    Err(error) => AgentTaskResult {
                        task_id: task.id.clone(),
                        agent_id: agent.id.clone(),
                        output: AgentOutput::default(),
                        error: Some(error.to_string()),
                        started_at,
                        finished_at,
                    },
                }
            });
        }

        let mut results: Vec<AgentTaskResult> = Vec::new();
        while let Some(joined) = set.join_next().await {
            match joined {
                Ok(result) => results.push(result),
                Err(error) => {
                    return Err(TeamError::Execution(format!(
                        "falha ao executar tarefa da equipe: {error}"
                    )));
                }
            }
        }
        results.sort_by(|left, right| left.task_id.cmp(&right.task_id));

        for result in &results {
            if let Some(task) = self.tasks.get_mut(&result.task_id) {
                task.status = if result.error.is_some() {
                    TaskStatus::Failed
                } else {
                    TaskStatus::Completed
                };
                task.revision += 1;
            }
        }

        Ok(self.aggregate(results))
    }

    /// Agrega os resultados das tarefas em um relatório de equipe.
    #[must_use]
    pub fn aggregate(&self, results: Vec<AgentTaskResult>) -> TeamReport {
        let mut successes = 0usize;
        let mut failures = 0usize;
        let mut by_agent: BTreeMap<String, Vec<String>> = BTreeMap::new();
        let mut summary_parts = Vec::new();

        for result in &results {
            if result.error.is_some() {
                failures += 1;
            } else {
                successes += 1;
            }
            by_agent
                .entry(result.agent_id.to_string())
                .or_default()
                .push(result.output.text.clone());
            summary_parts.push(format!(
                "[{}] {}: {}",
                result.agent_id,
                result.task_id,
                result
                    .error
                    .clone()
                    .unwrap_or_else(|| result.output.text.clone())
            ));
        }

        TeamReport {
            team: self.name.clone(),
            results,
            successes,
            failures,
            by_agent,
            summary: summary_parts.join("\n"),
        }
    }

    /// Marca uma tarefa como concluída, respeitando a revisão esperada.
    pub fn complete_task(
        &mut self,
        task_id: &str,
        expected_revision: u64,
        status: TaskStatus,
    ) -> Result<(), TeamError> {
        let task = self
            .tasks
            .get_mut(task_id)
            .ok_or_else(|| TeamError::UnknownTask(task_id.to_string()))?;
        if task.revision != expected_revision {
            return Err(TeamError::TaskRevisionMismatch {
                task: task_id.to_string(),
                expected: expected_revision,
                actual: task.revision,
            });
        }
        task.status = status;
        task.revision += 1;
        Ok(())
    }

    /// Informa se a tarefa pode ser assumida (sem dependências pendentes).
    #[must_use]
    pub fn is_ready(&self, task_id: &str) -> bool {
        let Some(task) = self.tasks.get(task_id) else {
            return false;
        };
        task.blocked_by.iter().all(|dependency| {
            self.tasks
                .get(dependency)
                .is_some_and(|other| other.status == TaskStatus::Completed)
        })
    }
}
