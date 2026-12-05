use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use chrono::{DateTime, TimeZone, Utc};
use novidia_team::{
    Schedule, ScheduleId, ScheduleJob, ScheduleRule, ScheduleRunStatus, Scheduler,
    cron_next_occurrence,
};

fn job(counter: Arc<AtomicU32>) -> ScheduleJob {
    Arc::new(move |_schedule| {
        let counter = Arc::clone(&counter);
        Box::pin(async move {
            counter.fetch_add(1, Ordering::SeqCst);
            Ok(())
        })
    })
}

fn failing_job() -> ScheduleJob {
    Arc::new(|_schedule| {
        Box::pin(async { Err(novidia_team::TeamError::Execution("falhou".into())) })
    })
}

#[test]
fn one_shot_at_is_not_rescheduled() {
    let now = Utc.with_ymd_and_hms(2026, 1, 1, 12, 0, 0).unwrap();
    let rule = ScheduleRule::At {
        at: now + chrono::Duration::minutes(5),
    };
    let next = rule.next_occurrence(now, now).expect("próxima ocorrência");
    assert_eq!(next, Some(now + chrono::Duration::minutes(5)));

    let after = now + chrono::Duration::minutes(10);
    assert_eq!(
        rule.next_occurrence(after, now).expect("sem ocorrência"),
        None
    );
}

#[test]
fn every_rule_aligns_to_the_anchor() {
    let now = Utc.with_ymd_and_hms(2026, 1, 1, 12, 0, 0).unwrap();
    let rule = ScheduleRule::Every {
        interval: Duration::from_secs(900),
        start_at: None,
    };
    let next = rule.next_occurrence(now, now).expect("próxima ocorrência");
    assert_eq!(next, Some(now + chrono::Duration::seconds(900)));
}

#[test]
fn cron_computes_the_next_occurrence() {
    let now = Utc.with_ymd_and_hms(2026, 1, 1, 12, 30, 0).unwrap();
    let next = cron_next_occurrence("0 * * * *", now).expect("cron válido");
    assert_eq!(
        next,
        Some(Utc.with_ymd_and_hms(2026, 1, 1, 13, 0, 0).unwrap())
    );

    let daily = cron_next_occurrence("30 9 * * *", now).expect("cron diário");
    assert_eq!(
        daily,
        Some(Utc.with_ymd_and_hms(2026, 1, 2, 9, 30, 0).unwrap())
    );

    let weekday = cron_next_occurrence("0 8 * * 1", now).expect("cron semanal");
    assert_eq!(
        weekday,
        Some(Utc.with_ymd_and_hms(2026, 1, 5, 8, 0, 0).unwrap())
    );
}

#[test]
fn invalid_cron_is_rejected() {
    let error = cron_next_occurrence("0 * *", Utc::now()).expect_err("cron inválido");
    assert!(matches!(error, novidia_team::TeamError::InvalidCron(_)));
}

#[tokio::test]
async fn scheduler_runs_due_schedules_and_records_history() {
    let now = Utc.with_ymd_and_hms(2026, 5, 1, 9, 0, 0).unwrap();
    let scheduler = Scheduler::new();
    // Criado uma hora antes: a primeira ocorrência (uma hora depois da criação)
    // vence exatamente em `now`.
    let schedule = Schedule::new(
        ScheduleId::new("s1"),
        "relatório",
        "gere o relatório",
        ScheduleRule::Every {
            interval: Duration::from_secs(3600),
            start_at: None,
        },
        now - chrono::Duration::seconds(3600),
    )
    .expect("agendamento");
    assert_eq!(schedule.next_run_at, Some(now));

    scheduler.add(schedule).expect("agendamento registrado");
    assert_eq!(scheduler.schedules().len(), 1);

    let counter = Arc::new(AtomicU32::new(0));
    let entries = scheduler
        .tick(now, job(Arc::clone(&counter)))
        .await
        .expect("execução");
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].status, ScheduleRunStatus::Completed);
    assert_eq!(counter.load(Ordering::SeqCst), 1);

    let history = scheduler.history();
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].title, "relatório");

    // O próximo disparo é um intervalo à frente; nada vence agora.
    let entries = scheduler
        .tick(now, job(Arc::clone(&counter)))
        .await
        .expect("execução");
    assert!(entries.is_empty());
    assert_eq!(counter.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn failing_job_is_recorded_in_history() {
    let now = Utc.with_ymd_and_hms(2026, 5, 1, 9, 0, 0).unwrap();
    let scheduler = Scheduler::new();
    scheduler
        .add(
            Schedule::new(
                ScheduleId::new("s2"),
                "falha",
                "prompt",
                ScheduleRule::At { at: now },
                now - chrono::Duration::minutes(1),
            )
            .expect("agendamento"),
        )
        .expect("registro");

    let entries = scheduler.tick(now, failing_job()).await.expect("execução");
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].status, ScheduleRunStatus::Failed);
    assert!(entries[0].error.is_some());
}

#[tokio::test]
async fn cancelled_schedule_is_removed() {
    let now = Utc.with_ymd_and_hms(2026, 5, 1, 9, 0, 0).unwrap();
    let scheduler = Scheduler::new();
    let id = ScheduleId::new("s3");
    scheduler
        .add(
            Schedule::new(
                id.clone(),
                "tarefa",
                "prompt",
                ScheduleRule::At { at: now },
                now,
            )
            .expect("agendamento"),
        )
        .expect("registro");

    let removed = scheduler.cancel(&id).expect("cancelamento");
    assert_eq!(removed.id, id);
    assert!(scheduler.schedules().is_empty());

    let error = scheduler.cancel(&id).expect_err("já cancelado");
    assert!(matches!(error, novidia_team::TeamError::UnknownSchedule(_)));
}

#[tokio::test]
async fn one_shot_schedule_is_disabled_after_running() {
    let now: DateTime<Utc> = Utc.with_ymd_and_hms(2026, 5, 1, 9, 0, 0).unwrap();
    let scheduler = Scheduler::new();
    let id = ScheduleId::new("s4");
    scheduler
        .add(
            Schedule::new(
                id.clone(),
                "única",
                "prompt",
                ScheduleRule::At { at: now },
                now - chrono::Duration::minutes(1),
            )
            .expect("agendamento"),
        )
        .expect("registro");

    let counter = Arc::new(AtomicU32::new(0));
    scheduler
        .tick(now, job(Arc::clone(&counter)))
        .await
        .expect("execução");
    assert_eq!(counter.load(Ordering::SeqCst), 1);

    let schedule = scheduler.get(&id).expect("agendamento");
    assert!(!schedule.enabled);
    assert!(schedule.next_run_at.is_none());

    scheduler
        .tick(now + chrono::Duration::hours(1), job(Arc::clone(&counter)))
        .await
        .expect("execução");
    assert_eq!(counter.load(Ordering::SeqCst), 1);
}
