use std::time::Duration;

use novidia_lsp::{LspClient, LspClientOptions};
use serde_json::Value;
use tempfile::tempdir;

#[tokio::test]
async fn initializes_opens_documents_and_queries_the_server() {
    let root = tempdir().expect("temporary workspace");
    let document = root.path().join("main.rs");
    std::fs::write(&document, "fn main() {}\n").expect("write document");
    let client = LspClient::start(
        env!("CARGO_BIN_EXE_fake-lsp-server"),
        &[],
        root.path(),
        LspClientOptions::default(),
    )
    .await
    .expect("start fake server");

    let mut diagnostics = client.subscribe_diagnostics();
    client
        .did_open(&document, "rust", "fn main() {}\n".into())
        .await
        .expect("didOpen");
    let published = tokio::time::timeout(Duration::from_secs(2), diagnostics.recv())
        .await
        .expect("diagnostics timeout")
        .expect("diagnostics channel");
    assert_eq!(published.diagnostics.len(), 1);
    assert_eq!(published.diagnostics[0].message, "fake diagnostic");

    let hover = client
        .hover(&document, lsp_types::Position::new(0, 3))
        .await
        .expect("hover");
    let hover = hover.expect("hover content");
    assert!(format!("{hover:?}").contains("fake hover"));

    let definition = client
        .definition(&document, lsp_types::Position::new(0, 3))
        .await
        .expect("definition");
    assert!(matches!(
        definition,
        lsp_types::GotoDefinitionResponse::Scalar(_)
    ));

    let completion = client
        .completion(&document, lsp_types::Position::new(0, 3))
        .await
        .expect("completion");
    assert!(matches!(completion, lsp_types::CompletionResponse::List(_)));

    let diagnostic_report = client
        .request_diagnostics(&document)
        .await
        .expect("pull diagnostics");
    assert_eq!(
        diagnostic_report.get("kind").and_then(Value::as_str),
        Some("full")
    );
    client.shutdown().await.expect("shutdown");
}
