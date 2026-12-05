//! Exportação JSON/CSV, consentimento, opt-out e sanitização na exportação.

mod common;

use novidia_telemetry::{
    Aggregator, DeliveryStatus, ExportFormat, Exporter, ExporterConfig, PrivacyMode, SkipReason,
    TelemetryEvent,
};

fn report() -> novidia_telemetry::AggregateReport {
    let events = vec![
        TelemetryEvent::new("s1", "kimi", "nvidia")
            .with_tokens(10, 5)
            .with_latency_ms(120),
        TelemetryEvent::new("s2", "glm", "nvidia")
            .with_tokens(20, 10)
            .with_latency_ms(80),
    ];
    Aggregator::aggregate(&events)
}

#[test]
fn exports_json_and_csv() {
    let exporter = Exporter::new(ExporterConfig::default()).expect("exportador criado");
    let report = report();

    let json = exporter.export_json(&report).expect("export json");
    let parsed: serde_json::Value = serde_json::from_str(&json).expect("json válido");
    assert_eq!(parsed["totals"]["events"], 2);
    assert_eq!(parsed["totals"]["total_tokens"], 45);

    let csv = exporter.export_csv(&report).expect("export csv");
    assert!(csv.starts_with("dimension,key,events"));
    assert!(csv.contains("model,kimi"));
    assert!(csv.contains("provider,nvidia"));
}

#[test]
fn writes_export_to_path() {
    let directory = common::temp_dir("export");
    let exporter = Exporter::new(ExporterConfig::default()).expect("exportador criado");
    let path = directory.join("relatorio.csv");
    exporter
        .write_to_path(&report(), &path, ExportFormat::Csv)
        .expect("arquivo gravado");
    let content = std::fs::read_to_string(&path).expect("leitura do arquivo");
    assert!(content.contains("dimension,key"));
    let _ = std::fs::remove_dir_all(&directory);
}

#[tokio::test]
async fn opt_out_prevents_any_request() {
    let server = common::TestServer::start("200 OK", "{}").await;
    let config = ExporterConfig {
        endpoint: Some(format!("{}/ingest", server.url)),
        consent: true,
        opt_out: true,
        ..ExporterConfig::default()
    };
    let exporter = Exporter::new(config).expect("exportador criado");
    let status = exporter.send(&report()).await.expect("envio");
    assert_eq!(
        status,
        DeliveryStatus::Skipped {
            reason: SkipReason::OptOut
        }
    );
    assert_eq!(server.request_count().await, 0);
}

#[tokio::test]
async fn without_consent_nothing_is_sent() {
    let server = common::TestServer::start("200 OK", "{}").await;
    let config = ExporterConfig {
        endpoint: Some(format!("{}/ingest", server.url)),
        consent: false,
        opt_out: false,
        ..ExporterConfig::default()
    };
    let exporter = Exporter::new(config).expect("exportador criado");
    let status = exporter.send(&report()).await.expect("envio");
    assert_eq!(
        status,
        DeliveryStatus::Skipped {
            reason: SkipReason::NoConsent
        }
    );
    assert_eq!(server.request_count().await, 0);
}

#[tokio::test]
async fn sends_when_consented() {
    let server = common::TestServer::start("200 OK", "{}").await;
    let config = ExporterConfig {
        endpoint: Some(format!("{}/ingest", server.url)),
        consent: true,
        opt_out: false,
        max_retries: 2,
        ..ExporterConfig::default()
    };
    let exporter = Exporter::new(config).expect("exportador criado");
    let status = exporter.send(&report()).await.expect("envio");
    assert!(status.is_delivered());
    assert_eq!(server.request_count().await, 1);
}

#[tokio::test]
async fn anonymizes_sessions_on_export() {
    let exporter = Exporter::new(ExporterConfig {
        privacy: PrivacyMode::Anonymized,
        ..ExporterConfig::default()
    })
    .expect("exportador criado");
    let events = vec![TelemetryEvent::new("session-secreta", "kimi", "nvidia")];
    let json = exporter.export_events_json(&events).expect("export json");
    assert!(!json.contains("session-secreta"));
    assert!(json.contains("anon-"));
}

#[test]
fn sanitizes_credentials_before_export() {
    let exporter = Exporter::new(ExporterConfig::default()).expect("exportador criado");
    let event = TelemetryEvent::new("s1", "kimi", "nvidia")
        .with_error(Some("401"), Some("chave sk-abcdef123456789 recusada"));
    let json = exporter
        .export_events_json(std::slice::from_ref(&event))
        .expect("export json");
    assert!(!json.contains("sk-abcdef123456789"));
}
