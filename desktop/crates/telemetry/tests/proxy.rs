//! Cliente da telemetria do proxy NVIDIA local.

mod common;

use novidia_telemetry::ProxyTelemetryClient;

const PAYLOAD: &str = r#"{
    "totals": { "events": 2, "input_tokens": 30, "output_tokens": 5, "total_tokens": 35 },
    "models": [
        { "model": "kimi-k3", "events": 2, "input_tokens": 30, "output_tokens": 5, "total_tokens": 35, "duration_ms": 240 }
    ],
    "daily": [ { "day": "2026-01-02", "model": "kimi-k3", "events": 2, "input_tokens": 30, "output_tokens": 5, "total_tokens": 35 } ],
    "items": [], "runs": [],
    "events": [
        { "id": 1, "at": "2026-01-02T03:04:05.000Z", "model": "kimi-k3", "duration_ms": 120, "input_tokens": 30, "output_tokens": 5, "total_tokens": 35, "measured": true }
    ]
}"#;

#[tokio::test]
async fn reads_proxy_telemetry_contract() {
    let server = common::TestServer::start("200 OK", PAYLOAD).await;
    let client = ProxyTelemetryClient::new(&server.url).expect("cliente criado");
    assert!(client.endpoint().ends_with("/dashboard/telemetry"));

    let snapshot = client.fetch().await.expect("instantâneo lido");
    assert_eq!(snapshot.totals.events, 2);

    let usage = client.model_token_usage().await.expect("uso por modelo");
    assert_eq!(usage.len(), 1);
    assert_eq!(usage[0].model, "kimi-k3");
    assert_eq!(usage[0].input_tokens, 30);
    assert_eq!(usage[0].output_tokens, 5);
    assert_eq!(usage[0].total_tokens, 35);

    let events = client.telemetry_events().await.expect("eventos derivados");
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].model, "kimi-k3");
    assert_eq!(events[0].latency_ms, 120);
    assert_eq!(events[0].total_tokens(), 35);
}
