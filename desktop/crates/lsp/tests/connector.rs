use novidia_lsp::{Connector, ConnectorRequest, LocalFileConnector, Redactor};
use serde_json::json;
use tempfile::tempdir;

#[test]
fn redacts_secrets_and_sensitive_fields() {
    let redactor = Redactor::new(["super-secret-token"]);
    let value = json!({
        "message": "authorization uses super-secret-token",
        "api_key": "another-secret",
        "nested": {"password": "hidden", "safe": "visible"}
    });
    let redacted = redactor.redact_value(&value);
    assert_eq!(redacted["message"], "authorization uses [REDACTED]");
    assert_eq!(redacted["api_key"], "[REDACTED]");
    assert_eq!(redacted["nested"]["password"], "[REDACTED]");
    assert_eq!(redacted["nested"]["safe"], "visible");
}

#[tokio::test]
async fn local_connector_returns_paginated_results_and_redacts_them() {
    let root = tempdir().expect("temporary connector root");
    let path = root.path().join("items.txt");
    std::fs::write(&path, "alpha\nsecret-value\nbeta\n").expect("write connector data");
    let connector =
        LocalFileConnector::new("items", path).with_redactor(Redactor::new(["secret-value"]));
    let first = connector
        .fetch(ConnectorRequest {
            page_size: Some(2),
            ..ConnectorRequest::default()
        })
        .await
        .expect("first page");
    assert_eq!(first.items.len(), 2);
    assert_eq!(first.items[1], json!("[REDACTED]"));
    assert_eq!(first.next_cursor.as_deref(), Some("2"));
    let second = connector
        .fetch(ConnectorRequest {
            cursor: first.next_cursor,
            page_size: Some(2),
            ..ConnectorRequest::default()
        })
        .await
        .expect("second page");
    assert_eq!(second.items, vec![json!("beta")]);
    assert_eq!(second.next_cursor, None);
}
