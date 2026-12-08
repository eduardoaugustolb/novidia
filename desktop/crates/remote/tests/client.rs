//! Testes do cliente HTTP contra um servidor local.

use std::convert::Infallible;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use axum::extract::{Query, State};
use axum::response::sse::{Event, Sse};
use axum::routing::{get, post};
use axum::{Json, Router};
use futures::stream::Stream;
use novidia_remote::client::{ReconnectPolicy, RemoteClient};
use novidia_remote::protocol::{RemoteEvent, RemoteRequest, RemoteResponse};
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio::sync::mpsc;

type EventStream = Sse<Pin<Box<dyn Stream<Item = Result<Event, Infallible>> + Send>>>;

#[derive(Clone)]
struct ServerState {
    connections: Arc<AtomicUsize>,
}

async fn call_handler(
    State(state): State<ServerState>,
    headers: axum::http::HeaderMap,
    Json(request): Json<RemoteRequest>,
) -> Json<RemoteResponse> {
    let _ = &state;
    let credential = headers
        .get("x-novidia-host-token")
        .and_then(|value| value.to_str().ok());
    if credential != Some("secret-token") {
        return Json(RemoteResponse::error(
            request.id,
            novidia_remote::RemoteError::new("auth/missing", "the credential header is missing"),
        ));
    }
    if request.method == "boom" {
        return Json(RemoteResponse::error(
            request.id,
            novidia_remote::RemoteError::new("demo/boom", "the method exploded"),
        ));
    }
    Json(RemoteResponse::ok(
        request.id,
        json!({ "echo": request.params, "namespace": request.namespace }),
    ))
}

async fn events_handler(
    State(state): State<ServerState>,
    Query(query): Query<std::collections::HashMap<String, String>>,
) -> EventStream {
    let namespace = query
        .get("namespace")
        .cloned()
        .unwrap_or_else(|| "session".to_string());
    let attempt = state.connections.fetch_add(1, Ordering::SeqCst);

    if attempt >= 2 {
        // The third connection stays open without events, so the client stops
        // reconnecting and the test does not spin.
        return Sse::new(Box::pin(futures::stream::pending::<
            Result<Event, Infallible>,
        >()));
    }

    let (sender, receiver) = mpsc::channel::<Event>(4);
    let payload = json!({ "namespace": namespace, "attempt": attempt });
    tokio::spawn(async move {
        let event = Event::default()
            .event("session/added")
            .data(payload.to_string());
        let _ = sender.send(event).await;
    });

    let stream = futures::stream::unfold(receiver, |mut receiver| async move {
        receiver.recv().await.map(|event| (Ok(event), receiver))
    });
    Sse::new(Box::pin(stream))
}

async fn start_server() -> (String, ServerState) {
    let state = ServerState {
        connections: Arc::new(AtomicUsize::new(0)),
    };
    let app = Router::new()
        .route("/remote/call", post(call_handler))
        .route("/remote/events", get(events_handler))
        .with_state(state.clone());
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("test server binds an ephemeral port");
    let address = listener.local_addr().expect("local address");
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (format!("http://{address}"), state)
}

#[tokio::test]
async fn calls_a_remote_namespace() {
    let (base_url, _state) = start_server().await;
    let client = RemoteClient::new(base_url, "secret-token").expect("client builds");

    let result = client
        .call("demo", "echo", json!({ "value": 1 }))
        .await
        .expect("call succeeds");

    assert_eq!(result["echo"], json!({ "value": 1 }));
    assert_eq!(result["namespace"], json!("demo"));
}

#[tokio::test]
async fn surfaces_a_remote_failure() {
    let (base_url, _state) = start_server().await;
    let client = RemoteClient::new(base_url, "secret-token").expect("client builds");

    let error = client
        .call("demo", "boom", json!({}))
        .await
        .expect_err("the remote host refuses the call");

    assert_eq!(error.code, "demo/boom");
    assert!(!error.retryable);
}

#[tokio::test]
async fn reports_an_unreachable_host() {
    let client = RemoteClient::new("http://127.0.0.1:1", "secret-token").expect("client builds");
    let error = client
        .call("demo", "echo", json!({}))
        .await
        .expect_err("the host is unreachable");
    assert_eq!(error.code, "client/unreachable");
    assert!(error.retryable);
}

#[tokio::test]
async fn subscribes_and_reconnects_to_the_event_stream() {
    let (base_url, state) = start_server().await;
    let client =
        RemoteClient::with_reconnect(base_url, "secret-token", ReconnectPolicy::immediate())
            .expect("client builds");

    let mut events = client.subscribe("session");

    let first = tokio::time::timeout(std::time::Duration::from_secs(5), events.recv())
        .await
        .expect("the first event arrives")
        .expect("the stream stays open");
    match first {
        RemoteEvent::Notification {
            namespace,
            event,
            data,
            ..
        } => {
            assert_eq!(namespace, "session");
            assert_eq!(event, "session/added");
            assert_eq!(data["attempt"], json!(0));
        }
        other => panic!("unexpected event: {other:?}"),
    }

    let second = tokio::time::timeout(std::time::Duration::from_secs(5), events.recv())
        .await
        .expect("the reconnected stream delivers the next event")
        .expect("the stream stays open");
    match second {
        RemoteEvent::Notification { data, .. } => {
            assert_eq!(data["attempt"], json!(1));
        }
        other => panic!("unexpected event: {other:?}"),
    }

    assert!(state.connections.load(Ordering::SeqCst) >= 2);
}

#[tokio::test]
async fn remote_access_opens_and_lists_sessions() {
    let (base_url, _state) = start_server().await;
    let access =
        novidia_remote::RemoteAccess::connect(base_url, "secret-token").expect("access builds");

    let opened = access
        .open_session(json!({ "title": "Uma sessao" }))
        .await
        .expect("session opens");
    assert_eq!(opened["echo"]["title"], json!("Uma sessao"));

    let listed = access.list_sessions().await;
    assert!(
        listed.is_err(),
        "the test host does not answer session/list"
    );
    let error = listed.expect_err("session/list is not implemented by the test host");
    assert_eq!(error.code, "access/invalid-response");
}

#[tokio::test]
async fn sends_the_credential_header() {
    let (base_url, _state) = start_server().await;
    let client = RemoteClient::new(base_url, "secret-token").expect("client builds");
    let request = novidia_remote::RemoteRequest::new("id-1", "demo", "echo", json!({}));
    let response = client.send(request).await.expect("call succeeds");
    assert_eq!(response.id, "id-1");
    let result: Value = response.result.expect("result payload");
    assert_eq!(result["namespace"], json!("demo"));
}
