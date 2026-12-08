//! Agendamento de execuções: regras one-shot (instante absoluto ou atraso),
//! recorrentes (intervalo fixo) e cron simplificado, com cancelamento e
//! histórico de execuções.

use std::collections::BTreeMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::{DateTime, Datelike, Duration as ChronoDuration, TimeZone, Utc};
use serde::{Deserialize, Serialize};
use tokio::task::JoinHandle;

use crate::cancel::CancelToken;
use crate::error::TeamError;

/// Identificador de um agendamento.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct ScheduleId(pub String);

impl ScheduleId {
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

impl std::fmt::Display for ScheduleId {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.0)
    }
}

/// Regra que determina os instantes de execução.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ScheduleRule {
    /// Execução única em um instante absoluto (UTC).
    At {
        /// Instante da execução.
        at: DateTime<Utc>,
    },
    /// Execução única depois de um atraso, contado da criação.
    After {
        /// Atraso até a execução.
        delay: Duration,
    },
    /// Execução recorrente de intervalo fixo.
    Every {
        /// Intervalo entre execuções.
        interval: Duration,
        /// Âncora de alinhamento; por padrão, a data de criação.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        start_at: Option<DateTime<Utc>>,
    },
    /// Execução recorrente por cron simplificado (UTC).
    Cron {
        /// Expressão de cinco campos: minuto hora dia mês dia-da-semana.
        expression: String,
    },
}

impl ScheduleRule {
    /// Calcula a próxima ocorrência estritamente posterior a `after`.
    ///
    /// Devolve `None` quando a regra não possui mais ocorrências (evento
    /// único já vencido).
    pub fn next_occurrence(
        &self,
        after: DateTime<Utc>,
        anchor: DateTime<Utc>,
    ) -> Result<Option<DateTime<Utc>>, TeamError> {
        match self {
            ScheduleRule::At { at } => Ok(if *at > after { Some(*at) } else { None }),
            ScheduleRule::After { delay } => {
                let at = anchor
                    + ChronoDuration::from_std(*delay)
                        .map_err(|_| TeamError::InvalidSchedule("atraso muito grande".into()))?;
                Ok(if at > after { Some(at) } else { None })
            }
            ScheduleRule::Every { interval, start_at } => {
                let interval_seconds = i64::try_from(interval.as_secs())
                    .map_err(|_| TeamError::InvalidSchedule("intervalo muito grande".into()))?;
                if interval_seconds <= 0 {
                    return Err(TeamError::InvalidSchedule(
                        "o intervalo de repetição deve ser positivo".into(),
                    ));
                }
                let base = start_at.unwrap_or(anchor);
                let base_seconds = base.timestamp();
                let after_seconds = after.timestamp();
                let step = interval_seconds;
                let elapsed = after_seconds - base_seconds;
                let periods = elapsed.div_euclid(step) + 1;
                let next_seconds = base_seconds + periods * step;
                let next = Utc
                    .timestamp_opt(next_seconds, 0)
                    .single()
                    .ok_or_else(|| TeamError::InvalidSchedule("instante fora do range".into()))?;
                Ok(Some(next))
            }
            ScheduleRule::Cron { expression } => cron_next_occurrence(expression, after),
        }
    }
}

/// Um agendamento persistido.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Schedule {
    /// Identificador do agendamento.
    pub id: ScheduleId,
    /// Nome curto da tarefa agendada.
    pub title: String,
    /// Instrução entregue ao agente quando a execução acontece.
    pub prompt: String,
    /// Regra de recorrência.
    pub rule: ScheduleRule,
    /// Data de criação (âncora dos atrasos e dos intervalos).
    pub created_at: DateTime<Utc>,
    /// Próxima execução comprometida, quando houver.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_run_at: Option<DateTime<Utc>>,
    /// Informa se o agendamento está ativo.
    pub enabled: bool,
}

impl Schedule {
    /// Cria um agendamento e calcula a primeira ocorrência.
    pub fn new(
        id: ScheduleId,
        title: impl Into<String>,
        prompt: impl Into<String>,
        rule: ScheduleRule,
        now: DateTime<Utc>,
    ) -> Result<Self, TeamError> {
        let title = title.into();
        if title.trim().is_empty() {
            return Err(TeamError::InvalidSchedule(
                "o título do agendamento é obrigatório".into(),
            ));
        }
        let next_run_at = rule.next_occurrence(now, now)?;
        Ok(Self {
            id,
            title,
            prompt: prompt.into(),
            rule,
            created_at: now,
            next_run_at,
            enabled: true,
        })
    }

    /// Carrega um agendamento a partir de YAML.
    pub fn from_yaml(yaml: &str) -> Result<Schedule, TeamError> {
        serde_yaml::from_str(yaml).map_err(|error| TeamError::Serialization(error.to_string()))
    }

    /// Serializa o agendamento para YAML.
    pub fn to_yaml(&self) -> Result<String, TeamError> {
        serde_yaml::to_string(self).map_err(|error| TeamError::Serialization(error.to_string()))
    }

    /// Recalcula a próxima ocorrência em relação a `now`.
    pub fn recompute(&mut self, now: DateTime<Utc>) -> Result<(), TeamError> {
        self.next_run_at = self.rule.next_occurrence(now, self.created_at)?;
        if self.next_run_at.is_none() {
            self.enabled = false;
        }
        Ok(())
    }
}

/// Estado final de uma execução agendada.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScheduleRunStatus {
    /// Execução concluída com sucesso.
    Completed,
    /// Execução falhou.
    Failed,
    /// Execução cancelada.
    Cancelled,
}

/// Registro de histórico de uma execução.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ScheduleHistoryEntry {
    /// Agendamento executado.
    pub schedule_id: ScheduleId,
    /// Título da tarefa.
    pub title: String,
    /// Instante comprometido da execução.
    pub scheduled_at: DateTime<Utc>,
    /// Início da execução.
    pub started_at: DateTime<Utc>,
    /// Fim da execução.
    pub finished_at: DateTime<Utc>,
    /// Estado final.
    pub status: ScheduleRunStatus,
    /// Mensagem de erro, quando a execução falhou.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Tarefa executada quando um agendamento vence.
pub type ScheduleJob = Arc<
    dyn Fn(Schedule) -> Pin<Box<dyn Future<Output = Result<(), TeamError>> + Send>> + Send + Sync,
>;

/// Agendador: mantém os agendamentos, dispara as execuções e guarda o
/// histórico.
pub struct Scheduler {
    inner: Arc<Mutex<SchedulerInner>>,
    cancel: CancelToken,
    worker: Mutex<Option<JoinHandle<()>>>,
}

#[derive(Default)]
struct SchedulerInner {
    schedules: BTreeMap<ScheduleId, Schedule>,
    history: Vec<ScheduleHistoryEntry>,
}

impl Default for Scheduler {
    fn default() -> Self {
        Self::new()
    }
}

impl Scheduler {
    /// Cria um agendador sem tarefas registradas.
    #[must_use]
    pub fn new() -> Self {
        Self {
            inner: Arc::new(Mutex::new(SchedulerInner::default())),
            cancel: CancelToken::new(),
            worker: Mutex::new(None),
        }
    }

    /// Registra um agendamento.
    pub fn add(&self, schedule: Schedule) -> Result<(), TeamError> {
        let mut inner = self
            .inner
            .lock()
            .map_err(|_| TeamError::Execution("agendador corrompido".to_string()))?;
        if inner.schedules.contains_key(&schedule.id) {
            return Err(TeamError::InvalidSchedule(format!(
                "agendamento duplicado: {}",
                schedule.id
            )));
        }
        inner.schedules.insert(schedule.id.clone(), schedule);
        Ok(())
    }

    /// Lista os agendamentos registrados.
    #[must_use]
    pub fn schedules(&self) -> Vec<Schedule> {
        self.inner
            .lock()
            .map(|inner| inner.schedules.values().cloned().collect())
            .unwrap_or_default()
    }

    /// Recupera um agendamento.
    #[must_use]
    pub fn get(&self, id: &ScheduleId) -> Option<Schedule> {
        self.inner
            .lock()
            .ok()
            .and_then(|inner| inner.schedules.get(id).cloned())
    }

    /// Cancela e remove um agendamento.
    pub fn cancel(&self, id: &ScheduleId) -> Result<Schedule, TeamError> {
        let mut inner = self
            .inner
            .lock()
            .map_err(|_| TeamError::Execution("agendador corrompido".to_string()))?;
        let schedule = inner
            .schedules
            .remove(id)
            .ok_or_else(|| TeamError::UnknownSchedule(id.to_string()))?;
        Ok(schedule)
    }

    /// Histórico das execuções, do mais recente para o mais antigo.
    #[must_use]
    pub fn history(&self) -> Vec<ScheduleHistoryEntry> {
        let mut history = self
            .inner
            .lock()
            .map(|inner| inner.history.clone())
            .unwrap_or_default();
        history.reverse();
        history
    }

    /// Executa as tarefas vencidas em `now` e devolve o histórico gerado.
    ///
    /// Useful para testes determinísticos e para Engines que controlam o
    /// próprio relógio.
    pub async fn tick(
        &self,
        now: DateTime<Utc>,
        job: ScheduleJob,
    ) -> Result<Vec<ScheduleHistoryEntry>, TeamError> {
        let due: Vec<Schedule> = {
            let inner = self
                .inner
                .lock()
                .map_err(|_| TeamError::Execution("agendador corrompido".to_string()))?;
            inner
                .schedules
                .values()
                .filter(|schedule| {
                    schedule.enabled && schedule.next_run_at.is_some_and(|at| at <= now)
                })
                .cloned()
                .collect()
        };

        let mut entries = Vec::new();
        for schedule in due {
            let entry = self.run_one(schedule.clone(), job.clone()).await;
            {
                let mut inner = self
                    .inner
                    .lock()
                    .map_err(|_| TeamError::Execution("agendador corrompido".to_string()))?;
                inner.history.push(entry.clone());
                if let Some(stored) = inner.schedules.get_mut(&schedule.id) {
                    if stored.recompute(now).is_err() {
                        stored.enabled = false;
                    }
                }
            }
            entries.push(entry);
        }
        entries.reverse();
        Ok(entries)
    }

    /// Inicia o laço contínuo de execução com o intervalo informado.
    ///
    /// O laço é cancelado por [`Scheduler::shutdown`].
    pub fn start(&self, interval: Duration, job: ScheduleJob) -> Result<(), TeamError> {
        let mut worker = self
            .worker
            .lock()
            .map_err(|_| TeamError::Execution("agendador corrompido".to_string()))?;
        if worker.is_some() {
            return Err(TeamError::InvalidSchedule(
                "o agendador já está em execução".into(),
            ));
        }
        let cancel = self.cancel.clone();
        let scheduler = SchedulerCore {
            inner: Arc::clone(&self.inner),
            cancel: cancel.clone(),
        };
        let handle = tokio::spawn(async move {
            let mut ticker = tokio::time::interval(interval);
            ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                tokio::select! {
                    _ = cancel.cancelled() => break,
                    _ = ticker.tick() => {
                        if let Err(error) = scheduler.run_due(Utc::now(), job.clone()).await {
                            tracing::warn!("agendador: falha ao executar tarefa: {error}");
                        }
                    }
                }
            }
        });
        *worker = Some(handle);
        Ok(())
    }

    /// Interrompe o laço contínuo.
    pub fn shutdown(&self) {
        self.cancel.cancel();
        if let Ok(mut worker) = self.worker.lock() {
            if let Some(handle) = worker.take() {
                handle.abort();
            }
        }
    }

    async fn run_one(&self, schedule: Schedule, job: ScheduleJob) -> ScheduleHistoryEntry {
        let started_at = Utc::now();
        let scheduled_at = schedule.next_run_at.unwrap_or(started_at);
        if self.cancel.is_cancelled() {
            return ScheduleHistoryEntry {
                schedule_id: schedule.id,
                title: schedule.title,
                scheduled_at,
                started_at,
                finished_at: started_at,
                status: ScheduleRunStatus::Cancelled,
                error: Some("agendador cancelado".to_string()),
            };
        }
        match job(schedule.clone()).await {
            Ok(()) => ScheduleHistoryEntry {
                schedule_id: schedule.id,
                title: schedule.title,
                scheduled_at,
                started_at,
                finished_at: Utc::now(),
                status: ScheduleRunStatus::Completed,
                error: None,
            },
            Err(error) => ScheduleHistoryEntry {
                schedule_id: schedule.id,
                title: schedule.title,
                scheduled_at,
                started_at,
                finished_at: Utc::now(),
                status: ScheduleRunStatus::Failed,
                error: Some(error.to_string()),
            },
        }
    }
}

/// Núcleo compartilhado com o laço contínuo (não precisa do `Scheduler`
/// completo).
struct SchedulerCore {
    inner: Arc<Mutex<SchedulerInner>>,
    cancel: CancelToken,
}

impl SchedulerCore {
    async fn run_due(&self, now: DateTime<Utc>, job: ScheduleJob) -> Result<(), TeamError> {
        let due: Vec<Schedule> = {
            let inner = self
                .inner
                .lock()
                .map_err(|_| TeamError::Execution("agendador corrompido".to_string()))?;
            inner
                .schedules
                .values()
                .filter(|schedule| {
                    schedule.enabled && schedule.next_run_at.is_some_and(|at| at <= now)
                })
                .cloned()
                .collect()
        };
        for schedule in due {
            let started_at = Utc::now();
            let scheduled_at = schedule.next_run_at.unwrap_or(started_at);
            let entry = if self.cancel.is_cancelled() {
                ScheduleHistoryEntry {
                    schedule_id: schedule.id.clone(),
                    title: schedule.title.clone(),
                    scheduled_at,
                    started_at,
                    finished_at: started_at,
                    status: ScheduleRunStatus::Cancelled,
                    error: Some("agendador cancelado".to_string()),
                }
            } else {
                match job(schedule.clone()).await {
                    Ok(()) => ScheduleHistoryEntry {
                        schedule_id: schedule.id.clone(),
                        title: schedule.title.clone(),
                        scheduled_at,
                        started_at,
                        finished_at: Utc::now(),
                        status: ScheduleRunStatus::Completed,
                        error: None,
                    },
                    Err(error) => ScheduleHistoryEntry {
                        schedule_id: schedule.id.clone(),
                        title: schedule.title.clone(),
                        scheduled_at,
                        started_at,
                        finished_at: Utc::now(),
                        status: ScheduleRunStatus::Failed,
                        error: Some(error.to_string()),
                    },
                }
            };
            let mut inner = self
                .inner
                .lock()
                .map_err(|_| TeamError::Execution("agendador corrompido".to_string()))?;
            inner.history.push(entry);
            if let Some(stored) = inner.schedules.get_mut(&schedule.id) {
                if stored.recompute(now).is_err() {
                    stored.enabled = false;
                }
            }
        }
        Ok(())
    }
}

/// Calcula a próxima ocorrência de uma expressão de cron simplificada.
///
/// Formato: `minuto hora dia-do-mês mês dia-da-semana`, com `*`, listas (`a,b`),
/// intervalos (`a-b`), passos (`*/n` e `a-b/n`). O dia da semana usa 0 e 7 para
/// domingo. A avaliação é feita em UTC.
pub fn cron_next_occurrence(
    expression: &str,
    after: DateTime<Utc>,
) -> Result<Option<DateTime<Utc>>, TeamError> {
    let fields: Vec<&str> = expression.split_whitespace().collect();
    if fields.len() != 5 {
        return Err(TeamError::InvalidCron(format!(
            "a expressão deve ter cinco campos, recebeu {}",
            fields.len()
        )));
    }
    let minutes = parse_cron_field(fields[0], 0, 59, expression)?;
    let hours = parse_cron_field(fields[1], 0, 23, expression)?;
    let days = parse_cron_field(fields[2], 1, 31, expression)?;
    let months = parse_cron_field(fields[3], 1, 12, expression)?;
    let weekdays = parse_cron_field(fields[4], 0, 7, expression)?;

    let mut day = after.date_naive();

    // Busca por até 366 dias (limite de um ano bissexto + folga).
    for _ in 0..=366 {
        let month_ok = months.contains(&day.month());
        let day_matches = days.contains(&day.day());
        let weekday_matches = weekdays.contains(&day.weekday().num_days_from_sunday());
        // Cron: quando dia-do-mês e dia-da-semana estão restringidos, a
        // ocorrência vale se qualquer um dos dois casar.
        let day_restricted = fields[2] != "*";
        let weekday_restricted = fields[4] != "*";
        let day_ok = match (day_restricted, weekday_restricted) {
            (true, true) => day_matches || weekday_matches,
            (true, false) => day_matches,
            (false, true) => weekday_matches,
            (false, false) => true,
        };

        if month_ok && day_ok {
            for hour in &hours {
                for minute in &minutes {
                    let Some(naive) = day.and_hms_opt(*hour, *minute, 0) else {
                        continue;
                    };
                    let candidate = Utc.from_utc_datetime(&naive);
                    if candidate > after {
                        return Ok(Some(candidate));
                    }
                }
            }
        }

        day = day
            .succ_opt()
            .ok_or_else(|| TeamError::InvalidCron("data inválida".into()))?;
    }
    Ok(None)
}

fn parse_cron_field(
    field: &str,
    min: u32,
    max: u32,
    expression: &str,
) -> Result<Vec<u32>, TeamError> {
    let mut values = Vec::new();
    for part in field.split(',') {
        let part = part.trim();
        if part.is_empty() {
            return Err(TeamError::InvalidCron(format!(
                "campo vazio em {expression:?}"
            )));
        }
        let (range_part, step) = match part.split_once('/') {
            Some((range, step)) => {
                let step = step.parse::<u32>().map_err(|_| {
                    TeamError::InvalidCron(format!("passo inválido em {expression:?}"))
                })?;
                if step == 0 {
                    return Err(TeamError::InvalidCron(format!(
                        "passo zero em {expression:?}"
                    )));
                }
                (range, step)
            }
            None => (part, 1),
        };
        let (start, end) = if range_part == "*" {
            (min, max)
        } else if let Some((from, to)) = range_part.split_once('-') {
            let from = from.parse::<u32>().map_err(|_| {
                TeamError::InvalidCron(format!("intervalo inválido em {expression:?}"))
            })?;
            let to = to.parse::<u32>().map_err(|_| {
                TeamError::InvalidCron(format!("intervalo inválido em {expression:?}"))
            })?;
            (from, to)
        } else {
            let value = range_part
                .parse::<u32>()
                .map_err(|_| TeamError::InvalidCron(format!("valor inválido em {expression:?}")))?;
            (value, value)
        };
        if start < min || end > max || start > end {
            return Err(TeamError::InvalidCron(format!(
                "valor fora do intervalo em {expression:?}"
            )));
        }
        let mut current = start;
        while current <= end {
            values.push(current);
            current += step;
        }
    }
    values.sort_unstable();
    values.dedup();
    Ok(values)
}
