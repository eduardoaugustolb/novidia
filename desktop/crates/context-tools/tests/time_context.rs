use chrono::{DateTime, FixedOffset, Local, NaiveDate};
use novidia_context_tools::{ContextRuntime, format_duration, format_timestamp};

/// Constrói um `DateTime<Local>` com deslocamento fixo a partir do horário
/// local de parede desejado.
fn fixed_local(wall: chrono::NaiveDateTime, offset_hours: i32) -> DateTime<Local> {
    let offset = FixedOffset::east_opt(offset_hours * 3600).expect("offset válido");
    let utc = wall - chrono::Duration::hours(i64::from(offset_hours));
    DateTime::<Local>::from_naive_utc_and_offset(utc, offset)
}

#[tokio::test]
async fn formata_data_hora_com_offset_e_fuso() {
    let naive = NaiveDate::from_ymd_opt(2026, 12, 4)
        .expect("data válida")
        .and_hms_opt(14, 5, 6)
        .expect("hora válida");
    let now = fixed_local(naive, -3);

    let text = format_timestamp(now, "America/Sao_Paulo");

    assert_eq!(text, "2026-12-04T14:05:06-03:00[America/Sao_Paulo]");
}

#[tokio::test]
async fn bloco_de_tempo_mostra_fuso_e_duracao_da_sessao() {
    let naive = NaiveDate::from_ymd_opt(2026, 12, 4)
        .expect("data válida")
        .and_hms_opt(10, 0, 0)
        .expect("hora válida");
    let now = fixed_local(naive, 0);
    let started = fixed_local(naive - chrono::Duration::minutes(2), 0);

    let runtime = ContextRuntime::new(std::env::temp_dir())
        .with_session_started_at(started)
        .with_time_config(novidia_context_tools::TimeContextConfig {
            time_zone: Some("UTC".to_owned()),
        });

    let block = runtime.time_context(now).await;

    assert!(block.content.contains("2026-12-04T10:00:00+00:00[UTC]"));
    assert!(block.content.contains("Time zone: UTC+00:00"));
    assert!(
        block
            .content
            .contains("Elapsed since session start: 2m 0s.")
    );
    assert_eq!(block.label.as_deref(), Some("time-context"));
}

#[tokio::test]
async fn duracao_negativa_e_tratada_como_zero() {
    let elapsed = chrono::Duration::seconds(-90);
    assert_eq!(format_duration(elapsed), "0s");
}

#[tokio::test]
async fn duracao_e_formatada_em_unidades_compactas() {
    let elapsed = chrono::Duration::seconds(90_061);
    assert_eq!(format_duration(elapsed), "1d 1h 1m 1s");
}
