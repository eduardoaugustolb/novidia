use std::sync::Arc;

use novidia_jobs::JobRegistry;
use novidia_remote::{RemoteRegistry, RemoteRequest};
use novidia_runtime::remote::remote_registry;
use novidia_runtime::session::{CancellationRegistry, StoreSessionProvider};
use novidia_session::SessionStore;
use serde_json::json;

#[tokio::test]
async fn o_namespace_de_sessoes_lista_e_cria_sessoes() {
    let temp = tempfile::tempdir().expect("diretório temporário");
    let store = SessionStore::open(temp.path().join("sessions.db"))
        .await
        .expect("o store abre");
    let provider = Arc::new(StoreSessionProvider::new(
        store,
        CancellationRegistry::default(),
    ));
    let registry =
        remote_registry(provider, Arc::new(JobRegistry::new())).expect("o registry monta");

    let list = registry
        .dispatch(RemoteRequest::new("1", "session", "list", json!({})))
        .await;
    assert!(list.ok, "a listagem responde: {list:?}");
    assert_eq!(
        list.result
            .expect("resultado")
            .get("sessions")
            .expect("sessões"),
        &json!([])
    );

    let created = registry
        .dispatch(RemoteRequest::new(
            "2",
            "session",
            "create",
            json!({ "title": "Sessão de teste" }),
        ))
        .await;
    assert!(created.ok, "a criação responde: {created:?}");
    let session = created
        .result
        .expect("resultado")
        .get("session")
        .expect("sessão")
        .clone();
    let id = session
        .get("id")
        .and_then(|value| value.as_str())
        .expect("id da sessão")
        .to_owned();

    let listed = registry
        .dispatch(RemoteRequest::new("3", "session", "list", json!({})))
        .await;
    let sessions = listed
        .result
        .expect("resultado")
        .get("sessions")
        .expect("sessões")
        .as_array()
        .expect("lista")
        .clone();
    assert_eq!(sessions.len(), 1);
    assert_eq!(
        sessions[0].get("id").and_then(|v| v.as_str()),
        Some(id.as_str())
    );

    let fetched = registry
        .dispatch(RemoteRequest::new(
            "4",
            "session",
            "get",
            json!({ "id": id }),
        ))
        .await;
    assert!(fetched.ok, "a leitura da sessão responde: {fetched:?}");
}

#[tokio::test]
async fn o_namespace_de_jobs_lista_e_rejeita_metodos_desconhecidos() {
    let temp = tempfile::tempdir().expect("diretório temporário");
    let store = SessionStore::open(temp.path().join("sessions.db"))
        .await
        .expect("o store abre");
    let provider = Arc::new(StoreSessionProvider::new(
        store,
        CancellationRegistry::default(),
    ));
    let registry: Arc<RemoteRegistry> =
        remote_registry(provider, Arc::new(JobRegistry::new())).expect("o registry monta");

    let list = registry
        .dispatch(RemoteRequest::new("1", "job", "list", json!({})))
        .await;
    assert!(list.ok, "a listagem de jobs responde: {list:?}");
    assert_eq!(
        list.result.expect("resultado").get("jobs").expect("jobs"),
        &json!([])
    );

    let unknown = registry
        .dispatch(RemoteRequest::new("2", "job", "inexistente", json!({})))
        .await;
    assert!(!unknown.ok, "um método desconhecido falha");
    let error = unknown.error.expect("erro");
    assert_eq!(error.code, "method/not-found");
    assert!(!error.retryable);

    let missing = registry
        .dispatch(RemoteRequest::new("3", "job", "get", json!({})))
        .await;
    assert!(!missing.ok, "params inválidos falham");
    assert_eq!(missing.error.expect("erro").code, "params/invalid");

    let no_namespace = registry
        .dispatch(RemoteRequest::new("4", "inexistente", "list", json!({})))
        .await;
    assert!(!no_namespace.ok, "um namespace desconhecido falha");
    assert_eq!(
        no_namespace.error.expect("erro").code,
        "namespace/not-found"
    );
}
