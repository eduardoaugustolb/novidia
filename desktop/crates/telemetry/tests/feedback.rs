//! Envio de feedback: consentimento, opt-out, retry e sanitização.

mod common;

use novidia_telemetry::{
    Feedback, FeedbackAttachment, FeedbackCategory, FeedbackCollector, FeedbackCollectorConfig,
    FeedbackDeliveryStatus, FeedbackSkipReason,
};

fn feedback() -> Feedback {
    Feedback::new("o modelo ignorou a instrução de formato")
        .with_session("sess-1")
        .with_category(FeedbackCategory::InstructionFollowing)
}

#[tokio::test]
async fn opt_out_skips_delivery() {
    let server = common::TestServer::start("200 OK", "{}").await;
    let collector = FeedbackCollector::new(FeedbackCollectorConfig {
        endpoint: Some(format!("{}/feedback", server.url)),
        consent: true,
        opt_out: true,
        ..FeedbackCollectorConfig::default()
    })
    .expect("coletor criado");
    let status = collector.submit(feedback()).await.expect("envio");
    assert_eq!(
        status,
        FeedbackDeliveryStatus::Skipped {
            reason: FeedbackSkipReason::OptOut
        }
    );
    assert_eq!(server.request_count().await, 0);
}

#[tokio::test]
async fn without_consent_skips_delivery() {
    let server = common::TestServer::start("200 OK", "{}").await;
    let collector = FeedbackCollector::new(FeedbackCollectorConfig {
        endpoint: Some(format!("{}/feedback", server.url)),
        consent: false,
        ..FeedbackCollectorConfig::default()
    })
    .expect("coletor criado");
    let status = collector.submit(feedback()).await.expect("envio");
    assert_eq!(
        status,
        FeedbackDeliveryStatus::Skipped {
            reason: FeedbackSkipReason::NoConsent
        }
    );
    assert_eq!(server.request_count().await, 0);
}

#[tokio::test]
async fn delivers_feedback_with_consent() {
    let server = common::TestServer::start("200 OK", "{}").await;
    let collector = FeedbackCollector::new(FeedbackCollectorConfig {
        endpoint: Some(format!("{}/feedback", server.url)),
        consent: true,
        max_attempts: 2,
        backoff_ms: 1,
        ..FeedbackCollectorConfig::default()
    })
    .expect("coletor criado");
    let status = collector.submit(feedback()).await.expect("envio");
    assert!(status.is_delivered());
    assert_eq!(server.request_count().await, 1);
}

#[tokio::test]
async fn retries_and_reports_failure() {
    let server = common::TestServer::start("500 Internal Server Error", "{}").await;
    let collector = FeedbackCollector::new(FeedbackCollectorConfig {
        endpoint: Some(format!("{}/feedback", server.url)),
        consent: true,
        max_attempts: 3,
        backoff_ms: 1,
        ..FeedbackCollectorConfig::default()
    })
    .expect("coletor criado");
    let status = collector.submit(feedback()).await.expect("envio");
    match status {
        FeedbackDeliveryStatus::Failed { attempts, .. } => assert_eq!(attempts, 3),
        other => panic!("status inesperado: {other:?}"),
    }
    assert_eq!(server.request_count().await, 3);
}

#[tokio::test]
async fn rejects_empty_message() {
    let collector = FeedbackCollector::new(FeedbackCollectorConfig {
        consent: true,
        ..FeedbackCollectorConfig::default()
    })
    .expect("coletor criado");
    let error = collector
        .submit(Feedback::new("   "))
        .await
        .expect_err("mensagem vazia deve falhar");
    assert!(error.to_string().contains("feedback inválido"));
}

#[tokio::test]
async fn sanitizes_feedback_before_sending() {
    let server = common::TestServer::start("200 OK", "{}").await;
    let collector = FeedbackCollector::new(FeedbackCollectorConfig {
        endpoint: Some(format!("{}/feedback", server.url)),
        consent: true,
        ..FeedbackCollectorConfig::default()
    })
    .expect("coletor criado");
    let attachment = FeedbackAttachment::from_bytes("nota.txt", "text/plain", b"conteudo")
        .expect("anexo válido");
    let message = Feedback::new("falhou com sk-abcdef123456789")
        .with_attachment(attachment)
        .expect("anexo aceito");
    collector.submit(message).await.expect("envio");

    let requests = server.requests.lock().await;
    let body = requests.first().cloned().unwrap_or_default();
    assert!(!body.contains("sk-abcdef123456789"));
    assert!(body.contains("[REDACTED]"));
}
