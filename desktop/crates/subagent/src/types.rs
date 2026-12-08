//! Vocabulário compartilhado do subsistema de subagentes.

use serde::{Deserialize, Serialize};

/// Estado de um filho no catálogo do manager.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SubagentStatus {
    /// O filho está executando um turno.
    Running,
    /// O filho concluiu o turno com sucesso.
    Completed,
    /// O filho terminou com erro.
    Failed,
    /// O filho foi cancelado sem pedido explícito de interrupção.
    Cancelled,
    /// O filho foi interrompido por um pedido explícito.
    Interrupted,
}

impl SubagentStatus {
    /// Whether the status is a terminal one.
    pub fn is_terminal(self) -> bool {
        !matches!(self, SubagentStatus::Running)
    }
}

/// Resultado terminal de uma execução de subagente.
///
/// O pai recebe apenas este resultado: o histórico interno do filho nunca é
/// compartilhado com o agente pai.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubagentResult {
    /// Identificador do filho.
    pub child_id: String,
    /// Rótulo curto da tarefa delegada.
    pub label: String,
    /// Texto final produzido pelo filho.
    pub output: String,
    /// Estado final do turno.
    pub status: SubagentStatus,
    /// Duração do turno em milissegundos.
    pub duration_ms: u64,
    /// Detalhe da falha, quando houver.
    pub error: Option<String>,
}

/// Linha de catálogo de um filho direto.
///
/// Equivale ao `SubagentCatalogEntry` do harness original: identidade, rótulo,
/// nome, estado e marcas temporais.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubagentCatalogEntry {
    /// Identificador do filho.
    pub id: String,
    /// Rótulo curto da tarefa delegada.
    pub label: String,
    /// Nome do filho entre os irmãos (`agent-1`, `agent-2`, ...).
    pub name: String,
    /// Estado atual do filho.
    pub status: SubagentStatus,
    /// Nome do provider que executa o filho.
    pub provider: String,
    /// Profundidade do filho na árvore de delegação (1 para filhos diretos).
    pub depth: usize,
    /// Momento de criação, em milissegundos desde a época Unix.
    pub created_at_ms: u64,
    /// Momento de conclusão, quando o filho terminou.
    pub finished_at_ms: Option<u64>,
    /// Duração observada, quando o filho terminou.
    pub duration_ms: Option<u64>,
}

/// Opções de criação de um subagente.
#[derive(Debug, Clone, Default)]
pub struct SubagentOptions {
    /// Rótulo curto da tarefa; quando ausente, o nome do filho é usado.
    pub label: Option<String>,
    /// Modelo pedido para o filho; quando ausente, o provider decide.
    pub model: Option<String>,
    /// Provider registrado pelo nome; quando ausente, o provider padrão é usado.
    pub provider: Option<String>,
    /// Profundidade do pai, quando o pai não está registrado neste manager.
    pub parent_depth: Option<usize>,
    /// Tarefa inicial do filho; ausente deixa o filho ocioso à espera de mensagens.
    pub task: Option<String>,
}

impl SubagentOptions {
    /// Cria opções vazias.
    pub fn new() -> Self {
        Self::default()
    }

    /// Define o rótulo da tarefa.
    pub fn with_label(mut self, label: impl Into<String>) -> Self {
        self.label = Some(label.into());
        self
    }

    /// Define o modelo pedido para o filho.
    pub fn with_model(mut self, model: impl Into<String>) -> Self {
        self.model = Some(model.into());
        self
    }

    /// Define o provider pelo nome registrado.
    pub fn with_provider(mut self, provider: impl Into<String>) -> Self {
        self.provider = Some(provider.into());
        self
    }

    /// Define a profundidade conhecida do pai.
    pub fn with_parent_depth(mut self, depth: usize) -> Self {
        self.parent_depth = Some(depth);
        self
    }

    /// Define a tarefa inicial do filho.
    pub fn with_task(mut self, task: impl Into<String>) -> Self {
        self.task = Some(task.into());
        self
    }
}

/// Identificador devolvido por [`crate::SubagentManager::spawn_child`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChildHandle {
    /// Identificador do filho.
    pub child_id: String,
    /// Rótulo curto da tarefa delegada.
    pub label: String,
    /// Nome do filho entre os irmãos.
    pub name: String,
    /// Identificador do pai que delegou.
    pub parent_id: String,
    /// Profundidade do filho na árvore de delegação.
    pub depth: usize,
}
