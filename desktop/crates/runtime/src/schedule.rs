//! Integração das tools de agendamento com o runtime do harness.
//!
//! O runtime mantém um único [`Scheduler`] do `novidia-team`, compartilhado
//! por todas as sessões. Cada sessão registra as sete tools de
//! `novidia-schedule-tools` sobre um serviço que vincula cada tarefa criada
//! à sessão que a criou. Quando a tarefa vence, o agendador chama o job do
//! runtime, que entrega o prompt como mensagem de usuário na sessão alvo e
//! inicia um novo turno do agente.

use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use async_trait::async_trait;
use chrono::{DateTime, SecondsFormat, Utc};
use novidia_agent::ToolRegistry;
use novidia_host::{
    CreateScheduleInput, EventPublisher, HostError, ScheduleItem, ScheduleProvider, ScheduleRule,
    ScheduleRuleKind, ScheduleStatus,
};
use novidia_schedule_tools::{
    CreateScheduleRequest, EditOutcome, EditScheduleRequest, ListScheduleQuery, SchedulePage,
    SchedulePatch, ScheduleRunView, ScheduleService, ScheduleServiceError, ScheduleToolError,
    ScheduleTools, ScheduleView, TeamScheduleService,
};
use novidia_session::{MessageBlock, MessageRole, SessionStore};
use novidia_team::TeamError;
use novidia_team::schedule::{Schedule, ScheduleJob, ScheduleRule as TeamScheduleRule, Scheduler};

/// Intervalo padrão do laço contínuo do agendador.
pub const DEFAULT_SCHEDULE_TICK: Duration = Duration::from_secs(1);

/// Destino de entrega das tarefas agendadas.
///
/// O runtime entrega a tarefa agendada como uma nova mensagem de usuário na
/// sessão alvo e inicia um turno do agente naquela sessão.
#[async_trait]
pub trait ScheduleDeliveryTarget: Send + Sync + 'static {
    /// Entrega o texto da tarefa agendada à sessão informada.
    async fn deliver(&self, session_id: &str, text: &str) -> Result<(), HostError>;
}

/// Vínculo entre a tarefa agendada e a sessão que a criou.
#[derive(Default)]
pub struct ScheduleSessionRegistry {
    inner: Mutex<HashMap<String, String>>,
}

impl ScheduleSessionRegistry {
    /// Cria um registro vazio.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Vincula uma tarefa à sessão que a criou.
    pub fn bind(&self, schedule_id: &str, session_id: &str) {
        if let Ok(mut guard) = self.inner.lock() {
            guard.insert(schedule_id.to_owned(), session_id.to_owned());
        }
    }

    /// Remove o vínculo de uma tarefa.
    pub fn unbind(&self, schedule_id: &str) {
        if let Ok(mut guard) = self.inner.lock() {
            guard.remove(schedule_id);
        }
    }

    /// Sessão alvo de uma tarefa.
    #[must_use]
    pub fn session_for(&self, schedule_id: &str) -> Option<String> {
        self.inner
            .lock()
            .ok()
            .and_then(|guard| guard.get(schedule_id).cloned())
    }
}

/// Serviço de agendamento que vincula as tarefas criadas à sessão que pediu.
pub struct SessionScheduleService {
    inner: TeamScheduleService,
    sessions: Arc<ScheduleSessionRegistry>,
    session_id: String,
}

#[async_trait]
impl ScheduleService for SessionScheduleService {
    async fn create(
        &self,
        request: CreateScheduleRequest,
    ) -> Result<ScheduleView, ScheduleServiceError> {
        let view = self.inner.create(request).await?;
        self.sessions.bind(&view.id, &self.session_id);
        Ok(view)
    }

    async fn list(&self, query: ListScheduleQuery) -> Result<SchedulePage, ScheduleServiceError> {
        self.inner.list(query).await
    }

    async fn view(&self, id: &str) -> Result<Option<ScheduleView>, ScheduleServiceError> {
        self.inner.view(id).await
    }

    async fn edit(
        &self,
        request: EditScheduleRequest,
    ) -> Result<EditOutcome, ScheduleServiceError> {
        let outcome = self.inner.edit(request).await?;
        if let EditOutcome::Deleted { id } = &outcome {
            self.sessions.unbind(id);
        }
        Ok(outcome)
    }

    async fn cancel(&self, id: &str) -> Result<bool, ScheduleServiceError> {
        let removed = self.inner.cancel(id).await?;
        if removed {
            self.sessions.unbind(id);
        }
        Ok(removed)
    }

    async fn run_now(&self, id: &str) -> Result<Option<ScheduleRunView>, ScheduleServiceError> {
        self.inner.run_now(id).await
    }

    async fn history(
        &self,
        id: Option<&str>,
        limit: usize,
    ) -> Result<Vec<ScheduleRunView>, ScheduleServiceError> {
        self.inner.history(id, limit).await
    }
}

/// Runtime de agendamento: agendador, vínculos de sessão e job de entrega.
pub struct ScheduleRuntime {
    scheduler: Arc<Scheduler>,
    sessions: Arc<ScheduleSessionRegistry>,
    job: ScheduleJob,
    target: Mutex<Option<Weak<dyn ScheduleDeliveryTarget>>>,
}

impl ScheduleRuntime {
    /// Cria o runtime de agendamento com um agendador novo.
    ///
    /// O job de entrega é ligado ao próprio runtime por referência fraca,
    /// evitando ciclos entre o agendador e o launcher que executa o agente.
    #[must_use]
    pub fn new() -> Arc<Self> {
        let slot: Arc<Mutex<Option<Weak<ScheduleRuntime>>>> = Arc::new(Mutex::new(None));
        let job_slot = Arc::clone(&slot);
        let job: ScheduleJob = Arc::new(
            move |schedule: Schedule| -> Pin<Box<dyn Future<Output = Result<(), TeamError>> + Send>> {
                let slot = Arc::clone(&job_slot);
                Box::pin(async move {
                    let runtime = slot
                        .lock()
                        .ok()
                        .and_then(|guard| guard.clone())
                        .and_then(|weak| weak.upgrade())
                        .ok_or_else(|| {
                            TeamError::Execution(
                                "o runtime de agendamento foi encerrado".to_owned(),
                            )
                        })?;
                    runtime.dispatch(schedule).await
                })
            },
        );
        let runtime = Arc::new(Self {
            scheduler: Arc::new(Scheduler::new()),
            sessions: Arc::new(ScheduleSessionRegistry::new()),
            job,
            target: Mutex::new(None),
        });
        if let Ok(mut guard) = slot.lock() {
            *guard = Some(Arc::downgrade(&runtime));
        }
        runtime
    }

    /// Agendador compartilhado pelas sessões.
    #[must_use]
    pub fn scheduler(&self) -> &Arc<Scheduler> {
        &self.scheduler
    }

    /// Vínculos entre tarefas e sessões.
    #[must_use]
    pub fn sessions(&self) -> &Arc<ScheduleSessionRegistry> {
        &self.sessions
    }

    /// Job de entrega usado pelo agendador e pela tool `schedule_run_now`.
    #[must_use]
    pub fn job(&self) -> ScheduleJob {
        Arc::clone(&self.job)
    }

    /// Define o destino de entrega das tarefas agendadas.
    pub fn attach_target(&self, target: Arc<dyn ScheduleDeliveryTarget>) {
        if let Ok(mut guard) = self.target.lock() {
            *guard = Some(Arc::downgrade(&target));
        }
    }

    /// Inicia o laço contínuo do agendador.
    pub fn start(&self, interval: Duration) -> Result<(), TeamError> {
        self.scheduler.start(interval, self.job())
    }

    /// Interrompe o laço contínuo do agendador.
    pub fn shutdown(&self) {
        self.scheduler.shutdown();
    }

    /// Serviço de agendamento vinculado a uma sessão.
    #[must_use]
    pub fn service_for_session(&self, session_id: &str) -> Arc<dyn ScheduleService> {
        Arc::new(SessionScheduleService {
            inner: TeamScheduleService::with_job(Arc::clone(&self.scheduler), self.job()),
            sessions: Arc::clone(&self.sessions),
            session_id: session_id.to_owned(),
        })
    }

    /// Conjunto de tools de agendamento vinculado a uma sessão.
    #[must_use]
    pub fn tools_for_session(&self, session_id: &str) -> ScheduleTools {
        ScheduleTools::new(self.service_for_session(session_id))
    }

    /// Entrega a tarefa vencida à sessão que a criou.
    async fn dispatch(&self, schedule: Schedule) -> Result<(), TeamError> {
        let target = self
            .target
            .lock()
            .ok()
            .and_then(|guard| guard.as_ref().and_then(Weak::upgrade));
        let Some(target) = target else {
            return Err(TeamError::Execution(
                "nenhum destino de entrega configurado para as tarefas agendadas".to_owned(),
            ));
        };
        let Some(session_id) = self.sessions.session_for(schedule.id.as_str()) else {
            return Err(TeamError::Execution(format!(
                "a tarefa agendada {} não está vinculada a uma sessão",
                schedule.id
            )));
        };
        let text = scheduled_message(&schedule);
        target
            .deliver(&session_id, &text)
            .await
            .map_err(|error| TeamError::Execution(error.to_string()))
    }
}

/// Provider das tarefas agendadas exposto por `GET /schedules`.
///
/// Ele lê o agendador compartilhado pelo runtime e usa o registro de sessões
/// para expor a sessão que criou cada tarefa.
pub struct RuntimeScheduleProvider {
    schedule: Arc<ScheduleRuntime>,
}

impl RuntimeScheduleProvider {
    /// Cria o provider sobre o runtime de agendamento informado.
    #[must_use]
    pub fn new(schedule: Arc<ScheduleRuntime>) -> Self {
        Self { schedule }
    }
}

#[async_trait]
impl ScheduleProvider for RuntimeScheduleProvider {
    async fn list(&self) -> Result<Vec<ScheduleItem>, HostError> {
        Ok(self
            .schedule
            .scheduler()
            .schedules()
            .into_iter()
            .map(|schedule| {
                let session_id = self.schedule.sessions().session_for(schedule.id.as_str());
                schedule_item(&schedule, session_id)
            })
            .collect())
    }

    async fn create(&self, input: CreateScheduleInput) -> Result<ScheduleItem, HostError> {
        let prompt = input.prompt.trim().to_string();
        if prompt.is_empty() {
            return Err(HostError::Invalid(
                "o prompt da tarefa não pode ser vazio".to_string(),
            ));
        }
        let title = input
            .title
            .as_deref()
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| derive_session_title(&prompt));
        let rule = parse_team_rule(&input.rule)?;
        let service = TeamScheduleService::new(Arc::clone(self.schedule.scheduler()));
        let view = service
            .create(CreateScheduleRequest {
                title,
                prompt,
                rule,
            })
            .await
            .map_err(|err| HostError::Invalid(err.to_string()))?;

        if let Some(session_id) = input.session_id.as_deref().filter(|s| !s.trim().is_empty()) {
            self.schedule.sessions().bind(&view.id, session_id);
        }

        let created = self
            .schedule
            .scheduler()
            .schedules()
            .into_iter()
            .find(|s| s.id.as_str() == view.id)
            .ok_or_else(|| HostError::NotFound(view.id.clone()))?;
        let bound_session = self.schedule.sessions().session_for(created.id.as_str());
        Ok(schedule_item(&created, bound_session))
    }

    async fn cancel(&self, id: &str) -> Result<(), HostError> {
        let service = TeamScheduleService::new(Arc::clone(self.schedule.scheduler()));
        let removed = service
            .cancel(id)
            .await
            .map_err(|err| HostError::Invalid(err.to_string()))?;
        if !removed {
            return Err(HostError::NotFound(id.to_string()));
        }
        self.schedule.sessions().unbind(id);
        Ok(())
    }

    async fn toggle_pause(&self, id: &str, paused: bool) -> Result<(), HostError> {
        let service = TeamScheduleService::new(Arc::clone(self.schedule.scheduler()));
        service
            .edit(EditScheduleRequest {
                id: id.to_string(),
                patch: SchedulePatch {
                    title: None,
                    prompt: None,
                    rule: None,
                    active: Some(!paused),
                },
            })
            .await
            .map_err(|err| HostError::Invalid(err.to_string()))?;
        Ok(())
    }

    async fn run_now(&self, id: &str) -> Result<(), HostError> {
        let service = TeamScheduleService::new(Arc::clone(self.schedule.scheduler()));
        let run = service
            .run_now(id)
            .await
            .map_err(|err| HostError::Invalid(err.to_string()))?;
        if run.is_none() {
            return Err(HostError::NotFound(id.to_string()));
        }
        Ok(())
    }
}

fn parse_team_rule(rule: &ScheduleRule) -> Result<TeamScheduleRule, HostError> {
    match rule.kind {
        ScheduleRuleKind::Every => {
            let secs = rule.every_seconds.unwrap_or(0);
            if secs < 60 {
                return Err(HostError::Invalid(
                    "intervalo mínimo para recorrência é de 60 segundos (1 minuto)".to_string(),
                ));
            }
            Ok(TeamScheduleRule::Every {
                interval: Duration::from_secs(secs),
                start_at: Some(Utc::now()),
            })
        }
        ScheduleRuleKind::After => {
            let secs = rule.after_seconds.unwrap_or(0);
            if secs < 1 {
                return Err(HostError::Invalid(
                    "atraso deve ser de pelo menos 1 segundo".to_string(),
                ));
            }
            Ok(TeamScheduleRule::After {
                delay: Duration::from_secs(secs),
            })
        }
        ScheduleRuleKind::At => {
            let raw = rule
                .at
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| {
                    HostError::Invalid(
                        "informe a data/hora no formato RFC3339 ou HH:MM".to_string(),
                    )
                })?;
            if let Ok(dt) = DateTime::parse_from_rfc3339(raw) {
                return Ok(TeamScheduleRule::At {
                    at: dt.with_timezone(&Utc),
                });
            }
            if let Some((hh, mm)) = raw.split_once(':')
                && let (Ok(h), Ok(m)) = (hh.parse::<u32>(), mm.parse::<u32>())
                && h < 24
                && m < 60
            {
                let now_local = chrono::Local::now();
                let target_today = now_local
                    .date_naive()
                    .and_hms_opt(h, m, 0)
                    .and_then(|naive| naive.and_local_timezone(chrono::Local).single());
                if let Some(dt) = target_today {
                    let target = if dt <= now_local {
                        dt + chrono::Duration::days(1)
                    } else {
                        dt
                    };
                    return Ok(TeamScheduleRule::At {
                        at: target.with_timezone(&Utc),
                    });
                }
            }
            Err(HostError::Invalid(
                "horário inválido (use HH:MM ou RFC3339)".to_string(),
            ))
        }
        ScheduleRuleKind::Cron => {
            let expr = rule
                .expression
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| HostError::Invalid("expressão cron não informada".to_string()))?;
            Ok(TeamScheduleRule::Cron {
                expression: expr.to_string(),
            })
        }
    }
}

fn derive_session_title(text: &str) -> String {
    let first = text
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("Tarefa agendada");
    const MAX: usize = 48;
    if first.chars().count() <= MAX {
        first.to_string()
    } else {
        let prefix: String = first.chars().take(MAX - 1).collect();
        format!("{}…", prefix.trim_end())
    }
}

/// Converte um agendamento do runtime na projeção exposta pelo host.
fn schedule_item(schedule: &Schedule, session_id: Option<String>) -> ScheduleItem {
    ScheduleItem {
        id: schedule.id.to_string(),
        title: schedule.title.clone(),
        prompt: schedule.prompt.clone(),
        status: schedule_status(schedule),
        rule: schedule_rule(&schedule.rule),
        scheduled_at: schedule.next_run_at.map(format_timestamp),
        created_at: Some(format_timestamp(schedule.created_at)),
        session_id,
    }
}

/// Situação da tarefa, derivada do estado do agendador.
fn schedule_status(schedule: &Schedule) -> ScheduleStatus {
    match (schedule.enabled, schedule.next_run_at) {
        (true, Some(_)) => ScheduleStatus::Active,
        (false, Some(_)) => ScheduleStatus::Paused,
        (_, None) => ScheduleStatus::Ended,
    }
}

/// Regra de recorrência na projeção exposta pelo host.
fn schedule_rule(rule: &TeamScheduleRule) -> ScheduleRule {
    match rule {
        TeamScheduleRule::At { at } => ScheduleRule {
            kind: ScheduleRuleKind::At,
            at: Some(format_timestamp(*at)),
            after_seconds: None,
            every_seconds: None,
            expression: None,
        },
        TeamScheduleRule::After { delay } => ScheduleRule {
            kind: ScheduleRuleKind::After,
            at: None,
            after_seconds: Some(delay.as_secs()),
            every_seconds: None,
            expression: None,
        },
        TeamScheduleRule::Every { interval, .. } => ScheduleRule {
            kind: ScheduleRuleKind::Every,
            at: None,
            after_seconds: None,
            every_seconds: Some(interval.as_secs()),
            expression: None,
        },
        TeamScheduleRule::Cron { expression } => ScheduleRule {
            kind: ScheduleRuleKind::Cron,
            at: None,
            after_seconds: None,
            every_seconds: None,
            expression: Some(expression.clone()),
        },
    }
}

/// Formata um instante em RFC 3339 (UTC).
fn format_timestamp(value: DateTime<Utc>) -> String {
    value.to_rfc3339_opts(SecondsFormat::Secs, true)
}

/// Registra as sete tools de agendamento no registro da sessão.
///
/// Devolve a quantidade de tools registradas.
pub fn register_schedule_tools(
    tools: &ToolRegistry,
    schedule: &ScheduleRuntime,
    session_id: &str,
) -> Result<usize, ScheduleToolError> {
    schedule.tools_for_session(session_id).register_tools(tools)
}

/// Registra a mensagem de usuário da tarefa agendada na sessão alvo.
///
/// A mensagem é persistida antes do turno do agente, para que o agente
/// enxergue a tarefa no histórico da sessão.
pub async fn append_scheduled_message(
    store: &SessionStore,
    publisher: &dyn EventPublisher,
    session_id: &str,
    message_id: &str,
    text: &str,
) -> Result<(), HostError> {
    store
        .append_message(
            session_id,
            novidia_session::Message::new(
                message_id,
                MessageRole::User,
                vec![MessageBlock::Text {
                    text: text.to_owned(),
                }],
            ),
        )
        .await
        .map_err(|error| HostError::Internal(error.to_string()))?;
    publisher
        .publish(
            session_id,
            "schedule.delivered",
            serde_json::json!({ "messageId": message_id }),
        )
        .await?;
    Ok(())
}

/// Texto entregue ao agente quando a tarefa agendada vence.
fn scheduled_message(schedule: &Schedule) -> String {
    format!(
        "Tarefa agendada ({title}):\n\n{prompt}",
        title = schedule.title,
        prompt = schedule.prompt
    )
}
