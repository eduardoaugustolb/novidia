//! Contrato de serviço de agendamento e implementação sobre o `Scheduler`
//! do `novidia-team`.
//!
//! As tools nunca tocam o `Scheduler` diretamente: elas falam com o trait
//! [`ScheduleService`], de modo que o runtime de produção e os testes possam
//! trocar a implementação sem alterar o código das ferramentas.

use std::sync::Arc;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use novidia_team::TeamError;
use novidia_team::schedule::{Schedule, ScheduleHistoryEntry, ScheduleId, ScheduleRule, Scheduler};

use crate::error::ScheduleServiceError;
use crate::model::{RuleView, SchedulePage, ScheduleRunView, ScheduleStatus, ScheduleView};

/// Tamanho máximo do título de uma tarefa.
pub const MAX_TITLE_LENGTH: usize = 120;

/// Intervalo mínimo, em segundos, entre execuções recorrentes.
pub const MIN_EVERY_INTERVAL_SECONDS: u64 = 60;

/// Tamanho padrão de uma página de listagem.
pub const DEFAULT_LIST_LIMIT: usize = 100;

/// Tamanho máximo de uma página de listagem.
pub const MAX_LIST_LIMIT: usize = 500;

/// Pedido de criação de uma tarefa agendada.
#[derive(Clone, Debug, PartialEq)]
pub struct CreateScheduleRequest {
    /// Nome da tarefa.
    pub title: String,
    /// Instrução entregue ao agente a cada ocorrência.
    pub prompt: String,
    /// Regra de recorrência.
    pub rule: ScheduleRule,
}

/// Filtro e paginação da listagem de tarefas.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ListScheduleQuery {
    /// Quando presente, restringe o resultado a uma situação.
    pub status: Option<ScheduleStatus>,
    /// Tamanho da página.
    pub limit: Option<usize>,
    /// Quantidade de tarefas ignoradas antes da página.
    pub offset: Option<usize>,
}

/// Campos alteráveis de uma tarefa agendada.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SchedulePatch {
    /// Novo título.
    pub title: Option<String>,
    /// Novo prompt.
    pub prompt: Option<String>,
    /// Nova regra de recorrência.
    pub rule: Option<ScheduleRule>,
    /// `Some(false)` pausa a tarefa; `Some(true)` retoma a tarefa.
    pub active: Option<bool>,
}

/// Pedido de edição de uma tarefa agendada.
#[derive(Clone, Debug, PartialEq)]
pub struct EditScheduleRequest {
    /// Identificador da tarefa.
    pub id: String,
    /// Campos a alterar.
    pub patch: SchedulePatch,
}

/// Resultado de uma edição de tarefa.
#[derive(Clone, Debug, PartialEq)]
pub enum EditOutcome {
    /// A tarefa foi alterada.
    Updated(Box<ScheduleView>),
    /// A tarefa foi removida.
    Deleted {
        /// Identificador da tarefa removida.
        id: String,
    },
}

/// Serviço de agendamento usado pelas tools.
///
/// A implementação de produçãoProvided by [`TeamScheduleService`] fala com o
/// `Scheduler` do `novidia-team`; implementações de teste podem manter o
/// estado em memória.
#[async_trait]
pub trait ScheduleService: Send + Sync {
    /// Cria uma tarefa agendada.
    async fn create(
        &self,
        request: CreateScheduleRequest,
    ) -> Result<ScheduleView, ScheduleServiceError>;

    /// Lista as tarefas agendadas, filtradas e paginadas.
    async fn list(&self, query: ListScheduleQuery) -> Result<SchedulePage, ScheduleServiceError>;

    /// Recupera uma tarefa agendada pelo identificador.
    async fn view(&self, id: &str) -> Result<Option<ScheduleView>, ScheduleServiceError>;

    /// Altera ou remove uma tarefa agendada.
    async fn edit(&self, request: EditScheduleRequest)
    -> Result<EditOutcome, ScheduleServiceError>;

    /// Cancela e remove uma tarefa agendada; devolve `false` quando ela não existe.
    async fn cancel(&self, id: &str) -> Result<bool, ScheduleServiceError>;

    /// Executa uma tarefa agendada imediatamente e devolve a execução resultante.
    async fn run_now(&self, id: &str) -> Result<Option<ScheduleRunView>, ScheduleServiceError>;

    /// Lista o histórico de execuções, do mais recente para o mais antigo.
    async fn history(
        &self,
        id: Option<&str>,
        limit: usize,
    ) -> Result<Vec<ScheduleRunView>, ScheduleServiceError>;
}

/// Serviço de agendamento sobre o `Scheduler` do `novidia-team`.
///
/// O `Scheduler` expõe apenas `add`, `get`, `cancel` e `tick`; por isso a
/// edição reescreve a tarefa (cancelamento seguido de nova inserção) e o
/// histórico vem do próprio agendador.
pub struct TeamScheduleService {
    scheduler: Arc<Scheduler>,
    job: Option<novidia_team::schedule::ScheduleJob>,
    clock: Arc<dyn Fn() -> DateTime<Utc> + Send + Sync>,
}

impl TeamScheduleService {
    /// Cria o serviço sobre um agendador, sem executor para execuções manuais.
    #[must_use]
    pub fn new(scheduler: Arc<Scheduler>) -> Self {
        Self {
            scheduler,
            job: None,
            clock: Arc::new(Utc::now),
        }
    }

    /// Cria o serviço sobre um agendador, com o executor usado por
    /// `schedule_run_now` e pelo laço do agendador.
    #[must_use]
    pub fn with_job(scheduler: Arc<Scheduler>, job: novidia_team::schedule::ScheduleJob) -> Self {
        Self {
            scheduler,
            job: Some(job),
            clock: Arc::new(Utc::now),
        }
    }

    /// Cria o serviço com um relógio controlado, para execuções determinísticas.
    #[must_use]
    pub fn with_clock(mut self, clock: Arc<dyn Fn() -> DateTime<Utc> + Send + Sync>) -> Self {
        self.clock = clock;
        self
    }

    fn now(&self) -> DateTime<Utc> {
        (self.clock)()
    }

    /// Substitui a tarefa armazenada por uma versão alterada.
    fn replace(&self, schedule: Schedule) -> Result<(), ScheduleServiceError> {
        let id = schedule.id.clone();
        self.scheduler
            .cancel(&id)
            .map_err(|error| map_team_error(error, id.as_str()))?;
        self.scheduler
            .add(schedule)
            .map_err(|error| map_team_error(error, id.as_str()))
    }

    fn view_of(&self, schedule: &Schedule) -> ScheduleView {
        let last_run = self
            .scheduler
            .history()
            .into_iter()
            .find(|entry| entry.schedule_id == schedule.id)
            .map(|entry| run_view(&entry));
        ScheduleView {
            id: schedule.id.to_string(),
            title: schedule.title.clone(),
            prompt: schedule.prompt.clone(),
            rule: RuleView::from(&schedule.rule),
            scheduled_at: schedule.next_run_at,
            status: status_of(schedule),
            created_at: schedule.created_at,
            last_run,
        }
    }
}

/// Situação de uma tarefa, derivada do estado do agendador.
fn status_of(schedule: &Schedule) -> ScheduleStatus {
    match (schedule.enabled, schedule.next_run_at) {
        (true, Some(_)) => ScheduleStatus::Active,
        (false, Some(_)) => ScheduleStatus::Paused,
        (_, None) => ScheduleStatus::Ended,
    }
}

/// Converte uma entrada de histórico do agendador na visão entregue ao modelo.
fn run_view(entry: &ScheduleHistoryEntry) -> ScheduleRunView {
    ScheduleRunView {
        schedule_id: entry.schedule_id.to_string(),
        title: entry.title.clone(),
        scheduled_at: entry.scheduled_at,
        started_at: entry.started_at,
        finished_at: entry.finished_at,
        status: entry.status,
        error: entry.error.clone(),
    }
}

/// Converte uma falha do `novidia-team` na falha pública do serviço.
fn map_team_error(error: TeamError, id: &str) -> ScheduleServiceError {
    match error {
        TeamError::UnknownSchedule(_) => ScheduleServiceError::NotFound(id.to_owned()),
        TeamError::InvalidSchedule(message) | TeamError::InvalidCron(message) => {
            ScheduleServiceError::InvalidRule(message)
        }
        other => ScheduleServiceError::Internal(other.to_string()),
    }
}

#[async_trait]
impl ScheduleService for TeamScheduleService {
    async fn create(
        &self,
        request: CreateScheduleRequest,
    ) -> Result<ScheduleView, ScheduleServiceError> {
        let title = request.title.trim().to_owned();
        if title.is_empty() {
            return Err(ScheduleServiceError::InvalidPrompt(
                "o título é obrigatório e não pode ser vazio".to_owned(),
            ));
        }
        if title.chars().count() > MAX_TITLE_LENGTH {
            return Err(ScheduleServiceError::InvalidPrompt(format!(
                "o título deve ter no máximo {MAX_TITLE_LENGTH} caracteres"
            )));
        }
        let prompt = request.prompt.trim().to_owned();
        if prompt.is_empty() {
            return Err(ScheduleServiceError::InvalidPrompt(
                "o prompt é obrigatório e não pode ser vazio".to_owned(),
            ));
        }
        if let ScheduleRule::Every { interval, .. } = &request.rule
            && interval.as_secs() < MIN_EVERY_INTERVAL_SECONDS
        {
            return Err(ScheduleServiceError::InvalidRule(format!(
                "every_seconds deve ser um inteiro de pelo menos {MIN_EVERY_INTERVAL_SECONDS}"
            )));
        }

        let now = self.now();
        let id = ScheduleId::new(format!("schedule-{}", uuid::Uuid::new_v4()));
        let schedule = Schedule::new(id, title, prompt, request.rule, now)
            .map_err(|error| map_team_error(error, "novo agendamento"))?;
        if schedule.next_run_at.is_none() {
            return Err(ScheduleServiceError::NotFuture(
                "a regra não possui ocorrência futura".to_owned(),
            ));
        }
        self.scheduler
            .add(schedule.clone())
            .map_err(|error| map_team_error(error, schedule.id.as_str()))?;
        Ok(self.view_of(&schedule))
    }

    async fn list(&self, query: ListScheduleQuery) -> Result<SchedulePage, ScheduleServiceError> {
        let limit = query.limit.unwrap_or(DEFAULT_LIST_LIMIT);
        let offset = query.offset.unwrap_or(0);
        if limit == 0 || limit > MAX_LIST_LIMIT {
            return Err(ScheduleServiceError::InvalidRule(format!(
                "limit deve estar entre 1 e {MAX_LIST_LIMIT}"
            )));
        }
        let mut schedules = self.scheduler.schedules();
        if let Some(status) = query.status {
            schedules.retain(|schedule| status_of(schedule) == status);
        }
        schedules.sort_by(|left, right| {
            let left_active = status_of(left) == ScheduleStatus::Active;
            let right_active = status_of(right) == ScheduleStatus::Active;
            match (left_active, right_active) {
                (true, false) => std::cmp::Ordering::Less,
                (false, true) => std::cmp::Ordering::Greater,
                (true, true) => left
                    .next_run_at
                    .cmp(&right.next_run_at)
                    .then_with(|| left.id.cmp(&right.id)),
                (false, false) => right
                    .created_at
                    .cmp(&left.created_at)
                    .then_with(|| left.id.cmp(&right.id)),
            }
        });
        let total = schedules.len();
        let items = schedules
            .into_iter()
            .skip(offset)
            .take(limit)
            .map(|schedule| self.view_of(&schedule))
            .collect::<Vec<_>>();
        let shown = items.len();
        Ok(SchedulePage {
            items,
            shown,
            total,
            limit,
            offset,
        })
    }

    async fn view(&self, id: &str) -> Result<Option<ScheduleView>, ScheduleServiceError> {
        Ok(self
            .scheduler
            .get(&ScheduleId::new(id))
            .as_ref()
            .map(|schedule| self.view_of(schedule)))
    }

    async fn edit(
        &self,
        request: EditScheduleRequest,
    ) -> Result<EditOutcome, ScheduleServiceError> {
        let id = ScheduleId::new(&request.id);
        let mut schedule = self
            .scheduler
            .get(&id)
            .ok_or_else(|| ScheduleServiceError::NotFound(request.id.clone()))?;
        let now = self.now();

        if let Some(title) = &request.patch.title {
            let title = title.trim().to_owned();
            if title.is_empty() {
                return Err(ScheduleServiceError::InvalidPrompt(
                    "o título é obrigatório e não pode ser vazio".to_owned(),
                ));
            }
            if title.chars().count() > MAX_TITLE_LENGTH {
                return Err(ScheduleServiceError::InvalidPrompt(format!(
                    "o título deve ter no máximo {MAX_TITLE_LENGTH} caracteres"
                )));
            }
            schedule.title = title;
        }
        if let Some(prompt) = &request.patch.prompt {
            let prompt = prompt.trim().to_owned();
            if prompt.is_empty() {
                return Err(ScheduleServiceError::InvalidPrompt(
                    "o prompt é obrigatório e não pode ser vazio".to_owned(),
                ));
            }
            schedule.prompt = prompt;
        }
        if let Some(rule) = &request.patch.rule {
            if let ScheduleRule::Every { interval, .. } = rule
                && interval.as_secs() < MIN_EVERY_INTERVAL_SECONDS
            {
                return Err(ScheduleServiceError::InvalidRule(format!(
                    "every_seconds deve ser um inteiro de pelo menos {MIN_EVERY_INTERVAL_SECONDS}"
                )));
            }
            // O agendador ancora atrasos na data de criação da tarefa; numa
            // edição o atraso passa a contar a partir de agora, por isso a
            // regra vira um instante absoluto equivalente.
            let rule = match rule {
                ScheduleRule::After { delay } => ScheduleRule::At {
                    at: now
                        + chrono::Duration::from_std(*delay).unwrap_or(chrono::Duration::zero()),
                },
                other => other.clone(),
            };
            let next = rule
                .next_occurrence(now, schedule.created_at)
                .map_err(|error| map_team_error(error, &request.id))?;
            if next.is_none() {
                return Err(ScheduleServiceError::NotFuture(
                    "a nova regra não possui ocorrência futura".to_owned(),
                ));
            }
            schedule.rule = rule;
            schedule.next_run_at = next;
        }
        match request.patch.active {
            Some(false) => schedule.enabled = false,
            Some(true) => {
                schedule
                    .recompute(now)
                    .map_err(|error| map_team_error(error, &request.id))?;
                if schedule.next_run_at.is_none() {
                    return Err(ScheduleServiceError::NotFuture(
                        "a tarefa não possui ocorrência futura; informe uma nova regra".to_owned(),
                    ));
                }
                schedule.enabled = true;
            }
            None => {}
        }

        self.replace(schedule.clone())?;
        Ok(EditOutcome::Updated(Box::new(self.view_of(&schedule))))
    }

    async fn cancel(&self, id: &str) -> Result<bool, ScheduleServiceError> {
        match self.scheduler.cancel(&ScheduleId::new(id)) {
            Ok(_) => Ok(true),
            Err(TeamError::UnknownSchedule(_)) => Ok(false),
            Err(error) => Err(map_team_error(error, id)),
        }
    }

    async fn run_now(&self, id: &str) -> Result<Option<ScheduleRunView>, ScheduleServiceError> {
        let Some(job) = self.job.clone() else {
            return Err(ScheduleServiceError::Unsupported(
                "execução imediata exige um executor configurado no serviço".to_owned(),
            ));
        };
        let schedule = self
            .scheduler
            .get(&ScheduleId::new(id))
            .ok_or_else(|| ScheduleServiceError::NotFound(id.to_owned()))?;
        let now = self.now();

        // A execução manual entrega apenas a tarefa pedida: as outras tarefas
        // vencidas ficam suspensas durante o disparo e retomam o estado
        // anterior em seguida.
        let suspended = self
            .scheduler
            .schedules()
            .into_iter()
            .filter(|other| {
                other.id.as_str() != id
                    && other.enabled
                    && other.next_run_at.is_some_and(|at| at <= now)
            })
            .map(|other| (other.id.clone(), other.enabled, other.next_run_at))
            .collect::<Vec<_>>();
        for (other_id, _, next_run_at) in &suspended {
            if let Some(mut other) = self.scheduler.get(other_id) {
                other.enabled = false;
                other.next_run_at = *next_run_at;
                self.replace(other)?;
            }
        }

        let mut due = schedule.clone();
        due.enabled = true;
        due.next_run_at = Some(now);
        self.replace(due)?;

        let entries = self
            .scheduler
            .tick(now, job)
            .await
            .map_err(|error| map_team_error(error, id));
        let entry = entries.as_ref().ok().and_then(|entries| {
            entries
                .iter()
                .find(|entry| entry.schedule_id.as_str() == id)
                .cloned()
        });

        // A entrega manual não consome nem move a ocorrência planejada.
        if let Some(mut stored) = self.scheduler.get(&ScheduleId::new(id)) {
            stored.next_run_at = schedule.next_run_at;
            stored.enabled = schedule.enabled;
            self.replace(stored)?;
        }
        for (other_id, enabled, next_run_at) in suspended {
            if let Some(mut other) = self.scheduler.get(&other_id) {
                other.enabled = enabled;
                other.next_run_at = next_run_at;
                self.replace(other)?;
            }
        }

        entries?;
        Ok(entry.map(|entry| run_view(&entry)))
    }

    async fn history(
        &self,
        id: Option<&str>,
        limit: usize,
    ) -> Result<Vec<ScheduleRunView>, ScheduleServiceError> {
        if limit == 0 || limit > MAX_LIST_LIMIT {
            return Err(ScheduleServiceError::InvalidRule(format!(
                "limit deve estar entre 1 e {MAX_LIST_LIMIT}"
            )));
        }
        Ok(self
            .scheduler
            .history()
            .into_iter()
            .filter(|entry| id.is_none_or(|wanted| wanted == entry.schedule_id.as_str()))
            .take(limit)
            .map(|entry| run_view(&entry))
            .collect())
    }
}
