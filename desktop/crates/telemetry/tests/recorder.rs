//! Recording, flush e rotação do arquivo JSONL.

mod common;

use std::time::Duration;

use novidia_telemetry::{RecorderConfig, TelemetryEvent, TelemetryRecorder};

fn event(index: u64) -> TelemetryEvent {
    TelemetryEvent::new(format!("sess-{index}"), "kimi-k3", "nvidia")
        .with_tokens(100 + index, 20)
        .with_latency_ms(120 + index)
        .with_tools(["Read"])
}

#[tokio::test]
async fn records_and_flushes_events() {
    let directory = common::temp_dir("record");
    let config = RecorderConfig {
        directory: directory.clone(),
        max_file_bytes: 1024 * 1024,
        max_files: 3,
        flush_interval: Duration::from_secs(60),
        buffer_capacity: 16,
        max_batch_size: 32,
        ..RecorderConfig::default()
    };
    let recorder = TelemetryRecorder::new(config)
        .await
        .expect("recorder criado");

    recorder.record(event(1)).await.expect("evento aceito");
    recorder.record(event(2)).await.expect("evento aceito");
    recorder.flush().await.expect("flush concluído");

    let events = recorder.read_events().await.expect("leitura de eventos");
    assert_eq!(events.len(), 2);
    assert_eq!(events[0].model, "kimi-k3");
    assert_eq!(events[0].total_tokens(), 121);

    recorder.shutdown().await.expect("shutdown");
    let _ = std::fs::remove_dir_all(&directory);
}

#[tokio::test]
async fn rotates_files_and_keeps_limit() {
    let directory = common::temp_dir("rotate");
    let config = RecorderConfig {
        directory: directory.clone(),
        max_file_bytes: 400,
        max_files: 2,
        flush_interval: Duration::from_secs(60),
        buffer_capacity: 64,
        max_batch_size: 1,
        ..RecorderConfig::default()
    };
    let recorder = TelemetryRecorder::new(config)
        .await
        .expect("recorder criado");

    for index in 0..12 {
        recorder.record(event(index)).await.expect("evento aceito");
        recorder.flush().await.expect("flush concluído");
    }
    let config = recorder.config().clone();
    recorder.shutdown().await.expect("shutdown");

    let mut files: Vec<String> = std::fs::read_dir(&directory)
        .expect("diretório legível")
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.file_name().to_string_lossy().to_string())
        .filter(|name| name.ends_with(".jsonl"))
        .collect();
    files.sort();
    assert!(files.len() >= 2, "esperava arquivo rotacionado: {files:?}");
    assert!(files.len() <= 2, "limite de arquivos excedido: {files:?}");

    let events = novidia_telemetry::recorder::read_events(&config)
        .await
        .expect("leitura de eventos");
    assert!(!events.is_empty());

    let _ = std::fs::remove_dir_all(&directory);
}

#[tokio::test]
async fn skips_malformed_lines() {
    let directory = common::temp_dir("malformed");
    let config = RecorderConfig::with_directory(directory.clone());
    std::fs::create_dir_all(&directory).expect("diretório criado");
    std::fs::write(config.current_path(), "{\"nao\": \"e evento\"}\n")
        .expect("linha inválida gravada");

    let recorder = TelemetryRecorder::new(config)
        .await
        .expect("recorder criado");
    let (events, skipped) = recorder
        .read_events_with_errors()
        .await
        .expect("leitura com erros");
    assert!(events.is_empty());
    assert_eq!(skipped, 1);

    recorder.shutdown().await.expect("shutdown");
    let _ = std::fs::remove_dir_all(&directory);
}

#[tokio::test]
async fn rejects_event_without_model() {
    let directory = common::temp_dir("invalid");
    let recorder = TelemetryRecorder::new(RecorderConfig::with_directory(directory.clone()))
        .await
        .expect("recorder criado");
    let mut invalid = TelemetryEvent::new("s1", "   ", "nvidia");
    invalid.session_id = "s1".to_owned();
    assert!(recorder.record(invalid).await.is_err());

    recorder.shutdown().await.expect("shutdown");
    let _ = std::fs::remove_dir_all(&directory);
}
