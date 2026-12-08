//! Modelo de dados exposto pelas tools de agendamento.
//!
//! Os tipos reutilizam o vocabulário de `novidia_team::schedule`
//! (`ScheduleRule`, `ScheduleRunStatus`) e acrescentam apenas as visões
//! serializáveis entregues ao modelo.

use chrono::{DateTime, Utc};
use novidia_team::schedule::{ScheduleRule, ScheduleRunStatus};
use serde::Serialize;

/// Situação de uma tarefa agendada.
///
/// - `active`: a tarefa está habilitada e possui próxima ocorrência.
/// - `paused`: a tarefa foi pausada e conserva a ocorrência planejada.
/// - `ended`: a tarefa não possui mais ocorrências futuras.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ScheduleStatus {
    /// Habilitada, com próxima ocorrência conhecida.
    Active,
    /// Pausada pelo usuário.
    Paused,
    /// Encerrada, sem nova ocorrência.
    Ended,
}

/// Família da regra de recorrência serializada para o modelo.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RuleKind {
    /// Execução única em um instante absoluto (UTC).
    At,
    /// Execução única depois de um atraso, contado da criação.
    After,
    /// Execução recorrente de intervalo fixo.
    Every,
    /// Execução recorrente por cron simplificado (UTC).
    Cron,
}

/// Regra de recorrência serializada para o modelo.
///
/// Os campos são achatados no JSON da tarefa, de modo que `kind` e o
/// parâmetro próprio da regra apareçam no mesmo nível, como no harness
/// original.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct RuleView {
    /// Família da regra.
    pub kind: RuleKind,
    /// Instante da execução, para a regra `at`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub at: Option<DateTime<Utc>>,
    /// Atraso até a execução, para a regra `after`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub after_seconds: Option<u64>,
    /// Intervalo entre execuções, para a regra `every`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub every_seconds: Option<u64>,
    /// Expressão cron, para a regra `cron`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expression: Option<String>,
}

impl From<&ScheduleRule> for RuleView {
    fn from(rule: &ScheduleRule) -> Self {
        match rule {
            ScheduleRule::At { at } => RuleView {
                kind: RuleKind::At,
                at: Some(*at),
                after_seconds: None,
                every_seconds: None,
                expression: None,
            },
            ScheduleRule::After { delay } => RuleView {
                kind: RuleKind::After,
                at: None,
                after_seconds: Some(delay.as_secs()),
                every_seconds: None,
                expression: None,
            },
            ScheduleRule::Every { interval, .. } => RuleView {
                kind: RuleKind::Every,
                at: None,
                after_seconds: None,
                every_seconds: Some(interval.as_secs()),
                expression: None,
            },
            ScheduleRule::Cron { expression } => RuleView {
                kind: RuleKind::Cron,
                at: None,
                after_seconds: None,
                every_seconds: None,
                expression: Some(expression.clone()),
            },
        }
    }
}

/// Execução de uma tarefa, entregue ao modelo.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ScheduleRunView {
    /// Tarefa executada.
    pub schedule_id: String,
    /// Título da tarefa.
    pub title: String,
    /// Instante comprometido da execução.
    pub scheduled_at: DateTime<Utc>,
    /// Início da execução.
    pub started_at: DateTime<Utc>,
    /// Fim da execução.
    pub finished_at: DateTime<Utc>,
    /// Estado final da execução.
    pub status: ScheduleRunStatus,
    /// Mensagem de erro, quando a execução falhou.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Tarefa agendada, entregue ao modelo.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ScheduleView {
    /// Identificador da tarefa.
    pub id: String,
    /// Nome da tarefa.
    pub title: String,
    /// Instrução entregue ao agente a cada ocorrência.
    pub prompt: String,
    /// Regra de recorrência, achatada no JSON entregue ao modelo.
    #[serde(flatten)]
    pub rule: RuleView,
    /// Próxima ocorrência, quando houver.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scheduled_at: Option<DateTime<Utc>>,
    /// Situação da tarefa.
    pub status: ScheduleStatus,
    /// Instante de criação.
    pub created_at: DateTime<Utc>,
    /// Última execução conhecida.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_run: Option<ScheduleRunView>,
}

/// Página de tarefas agendadas.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct SchedulePage {
    /// Tarefas da página.
    pub items: Vec<ScheduleView>,
    /// Quantidade de tarefas exibidas.
    pub shown: usize,
    /// Total de tarefas que atendem ao filtro.
    pub total: usize,
    /// Tamanho da página.
    pub limit: usize,
    /// Quantidade de tarefas ignoradas antes da página.
    pub offset: usize,
}
