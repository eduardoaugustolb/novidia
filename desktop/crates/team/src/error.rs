//! Erros compartilhados do crate `novidia-team`.
//!
//! Todos os módulos públicos devolvem [`TeamError`]; a biblioteca nunca usa
//! `unwrap()`/`expect()` e sempre propaga a causa original.

use thiserror::Error;

/// Falha qualquer operação de orquestração (equipe, subagente, workflow,
/// agendamento, guarda, contexto ou interação).
#[derive(Debug, Error)]
pub enum TeamError {
    /// O agente solicitado não existe na equipe.
    #[error("agente desconhecido: {0}")]
    UnknownAgent(String),

    /// Já existe um agente com o mesmo identificador.
    #[error("agente duplicado: {0}")]
    DuplicateAgent(String),

    /// Nenhum agente da equipe pode executar a tarefa pedida.
    #[error("nenhum agente disponível para a tarefa {task}")]
    NoAgentAvailable {
        /// Identificador da tarefa sem atendente.
        task: String,
    },

    /// O agente não possui o escopo de acesso exigido pela tarefa.
    #[error("escopo negado para o agente {agent}: {scope}")]
    ScopeDenied {
        /// Agente que tentou a operação.
        agent: String,
        /// Escopo exigido e não concedido.
        scope: String,
    },

    /// Tarefa inexistente no quadro da equipe.
    #[error("tarefa desconhecida: {0}")]
    UnknownTask(String),

    /// Tarefa já existente no quadro da equipe.
    #[error("tarefa duplicada: {0}")]
    DuplicateTask(String),

    /// Revisão esperada não confere com a revisão atual da tarefa.
    #[error("revisão divergente da tarefa {task}: esperada {expected}, atual {actual}")]
    TaskRevisionMismatch {
        /// Tarefa alvo da comparação.
        task: String,
        /// Revisão informada pelo cliente.
        expected: u64,
        /// Revisão armazenada.
        actual: u64,
    },

    /// A tarefa ainda tem dependências pendentes.
    #[error("tarefa {task} bloqueada por {blocking:?}")]
    TaskBlocked {
        /// Tarefa bloqueada.
        task: String,
        /// Dependências ainda não concluídas.
        blocking: Vec<String>,
    },

    /// Etapa de workflow inexistente.
    #[error("etapa desconhecida: {0}")]
    UnknownStep(String),

    /// Etapa de workflow duplicada.
    #[error("etapa duplicada: {0}")]
    DuplicateStep(String),

    /// Dependência de etapa inexistente.
    #[error("dependência inexistente {dependency} da etapa {step}")]
    MissingDependency {
        /// Etapa que declara a dependência.
        step: String,
        /// Dependência ausente.
        dependency: String,
    },

    /// O grafo do workflow contém ciclo.
    #[error("ciclo de dependências no workflow: {0:?}")]
    WorkflowCycle(Vec<String>),

    /// Falha na execução de uma etapa, agente ou subagente.
    #[error("falha na execução: {0}")]
    Execution(String),

    /// Operação cancelada explicitamente.
    #[error("operação cancelada")]
    Cancelled,

    /// Regra de agendamento inválida.
    #[error("agendamento inválido: {0}")]
    InvalidSchedule(String),

    /// Agendamento inexistente.
    #[error("agendamento desconhecido: {0}")]
    UnknownSchedule(String),

    /// Regra de cron inválida.
    #[error("expressão de cron inválida: {0}")]
    InvalidCron(String),

    /// Uma política bloqueou a operação.
    #[error("operação bloqueada pela política: {0}")]
    PolicyDenied(String),

    /// Configuração de contexto inválida.
    #[error("contexto inválido: {0}")]
    InvalidContext(String),

    /// A saída estruturada do subagente não casa com o schema declarado.
    #[error("saída estruturada inválida: {0}")]
    InvalidStructuredOutput(String),

    /// Nenhum aprovador respondeu à solicitação de aprovação.
    #[error("aprovação indisponível")]
    ApprovalUnavailable,

    /// Aprovação explicitamente negada.
    #[error("aprovação negada")]
    ApprovalDenied,

    /// Limite de capacidade ou de orçamento estourado.
    #[error("limite estourado: {0}")]
    LimitExceeded(String),

    /// Falha de (de)serialização.
    #[error("falha de serialização: {0}")]
    Serialization(String),
}
