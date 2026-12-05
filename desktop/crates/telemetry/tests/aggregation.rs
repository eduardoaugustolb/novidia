//! Agregação por modelo, provider, dia e ferramenta.

use novidia_telemetry::{Aggregator, Dimension, TelemetryEvent};

fn event(
    session: &str,
    model: &str,
    provider: &str,
    latency: u64,
    tools: &[&str],
    failed: bool,
) -> TelemetryEvent {
    let mut event = TelemetryEvent::new(session, model, provider)
        .with_tokens(10, 5)
        .with_latency_ms(latency)
        .with_tools(tools.iter().copied());
    if failed {
        event = event.with_error(Some("500"), Some("falha interna"));
    }
    event
}

#[test]
fn aggregates_groups_and_percentiles() {
    let events = vec![
        event("s1", "kimi", "nvidia", 10, &["Read"], false),
        event("s1", "kimi", "nvidia", 20, &["Read"], false),
        event("s2", "kimi", "nvidia", 30, &["Write"], false),
        event("s2", "glm", "nvidia", 40, &[], false),
        event("s3", "glm", "nvidia", 100, &[], true),
    ];
    let report = Aggregator::aggregate(&events);

    assert_eq!(report.totals.events, 5);
    assert_eq!(report.totals.sessions, 3);
    assert_eq!(report.totals.input_tokens, 50);
    assert_eq!(report.totals.output_tokens, 25);
    assert_eq!(report.totals.total_tokens, 75);
    assert_eq!(report.totals.latency_p50_ms, 30);
    assert_eq!(report.totals.latency_p95_ms, 100);
    assert_eq!(report.totals.errors, 1);
    assert!((report.totals.error_rate - 0.2).abs() < 1e-9);

    assert_eq!(report.by_model.len(), 2);
    let kimi = report
        .by_model
        .iter()
        .find(|group| group.key == "kimi")
        .expect("grupo do modelo");
    assert_eq!(kimi.events, 3);
    assert_eq!(kimi.sessions, 2);
    assert_eq!(kimi.latency_p50_ms, 20);
    assert_eq!(kimi.latency_p95_ms, 30);
    assert_eq!(kimi.tool_calls, 3);

    assert_eq!(report.by_provider.len(), 1);
    assert_eq!(report.by_day.len(), 1);
    assert_eq!(report.by_tool.len(), 3);

    let glm = report
        .by_model
        .iter()
        .find(|group| group.key == "glm")
        .expect("grupo do modelo");
    assert_eq!(glm.errors, 1);
    assert!((glm.error_rate - 0.5).abs() < 1e-9);
}

#[test]
fn aggregates_single_dimension() {
    let events = vec![event("s1", "kimi", "nvidia", 10, &[], false)];
    let by_model = Aggregator::by_dimension(&events, Dimension::Model);
    assert_eq!(by_model.len(), 1);
    assert_eq!(by_model[0].key, "kimi");
}

#[test]
fn empty_report_is_safe() {
    let report = Aggregator::aggregate(&[]);
    assert_eq!(report.totals.events, 0);
    assert_eq!(report.totals.latency_p95_ms, 0);
    assert!(report.by_model.is_empty());
}
