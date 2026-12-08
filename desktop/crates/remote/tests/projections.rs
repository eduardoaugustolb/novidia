//! Testes das projeções de estado observável.

use novidia_remote::projections::{JobProjection, ProjectionRegistry, SessionProjection};
use serde_json::json;

#[test]
fn publishes_and_snapshots_a_value() {
    let mut registry = ProjectionRegistry::new();
    registry.set("job", "job-1", json!({ "status": "running" }));

    assert_eq!(
        registry.snapshot("job"),
        Some(json!({ "job-1": { "status": "running" } }))
    );
    assert_eq!(
        registry.get("job", "job-1"),
        Some(&json!({ "status": "running" }))
    );
    assert_eq!(registry.keys("job"), vec!["job-1".to_string()]);
}

#[test]
fn an_unknown_namespace_has_no_snapshot() {
    let registry = ProjectionRegistry::new();
    assert!(registry.snapshot("missing").is_none());
}

#[test]
fn replaces_and_removes_values() {
    let mut registry = ProjectionRegistry::new();
    registry.set("session", "s-1", json!({ "state": "idle" }));
    registry.set("session", "s-1", json!({ "state": "running" }));
    assert_eq!(
        registry.snapshot("session"),
        Some(json!({ "s-1": { "state": "running" } }))
    );

    let removed = registry.remove("session", "s-1");
    assert_eq!(removed, Some(json!({ "state": "running" })));
    assert_eq!(registry.snapshot("session"), Some(json!({})));
}

#[test]
fn publishes_typed_session_and_job_projections() {
    let mut registry = ProjectionRegistry::new();

    let session = SessionProjection::new("s-1")
        .with_state("running")
        .with_title("Uma sessao");
    registry.set_session(&session);

    let job = JobProjection::new("j-1", "running").with_session_id("s-1");
    registry.set_job(&job);

    let session_snapshot = registry.snapshot("session").expect("session snapshot");
    assert_eq!(session_snapshot["s-1"]["state"], json!("running"));

    let job_snapshot = registry.snapshot("job").expect("job snapshot");
    assert_eq!(job_snapshot["j-1"]["sessionId"], json!("s-1"));

    let restored = SessionProjection::from_value(&session_snapshot["s-1"])
        .expect("session projection round-trips");
    assert_eq!(restored, session);
}
