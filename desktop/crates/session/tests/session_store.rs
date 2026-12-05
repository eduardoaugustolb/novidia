use std::path::PathBuf;

use novidia_session::{
    CreateSessionOptions, Message, MessageBlock, MessageRole, SCHEMA_MIGRATIONS, SCHEMA_VERSION,
    SessionError, SessionEventKind, SessionState, TokenUsage, project,
};
use tokio::task::JoinSet;

fn temp_db(name: &str) -> PathBuf {
    let mut path = std::env::temp_dir();
    path.push(format!(
        "novidia-session-{}-{}.db",
        name,
        uuid::Uuid::new_v4()
    ));
    path
}

fn text_message(id: &str, text: &str) -> Message {
    Message::new(
        id,
        MessageRole::User,
        vec![MessageBlock::Text {
            text: text.to_owned(),
        }],
    )
}

#[tokio::test]
async fn creates_and_uses_a_session() {
    let store = novidia_session::SessionStore::open_in_memory()
        .await
        .expect("open store");
    let session = store
        .create_session(CreateSessionOptions {
            title: Some("Primeira sessão".to_owned()),
            working_directory: Some(PathBuf::from("/tmp/work")),
            model: Some("nvidia/test-model".to_owned()),
            state: Some(SessionState::Active),
            id: None,
        })
        .await
        .expect("create session");

    assert!(!session.id.is_empty());
    assert_eq!(session.state, SessionState::Active);

    let mut message = text_message("msg-1", "olá harness");
    message.usage = Some(TokenUsage {
        input_tokens: 12,
        output_tokens: 4,
    });
    store
        .append_message(&session.id, message)
        .await
        .expect("append message");

    store
        .append_event(
            &session.id,
            SessionEventKind::TextDelta {
                message_id: "msg-1".to_owned(),
                delta: "olá".to_owned(),
            },
        )
        .await
        .expect("append event");

    store
        .set_state(&session.id, SessionState::AwaitingApproval)
        .await
        .expect("set state");

    store
        .append_event(
            &session.id,
            SessionEventKind::ApprovalRequested {
                call_id: "call-1".to_owned(),
                tool_name: "shell".to_owned(),
                reason: Some("comando perigoso".to_owned()),
            },
        )
        .await
        .expect("append approval event");

    let awaiting = store.open_session(&session.id).await.expect("open session");
    let awaiting_projection = project(&awaiting);
    assert_eq!(awaiting_projection.pending_approval_count, 1);
    assert_eq!(awaiting_projection.status, SessionState::AwaitingApproval);

    store
        .append_event(
            &session.id,
            SessionEventKind::ToolCalled {
                call_id: "call-1".to_owned(),
                name: "shell".to_owned(),
                arguments: serde_json::json!({ "command": "ls" }),
            },
        )
        .await
        .expect("append tool call event");

    let reopened = store.open_session(&session.id).await.expect("open session");
    assert_eq!(reopened.messages.len(), 1);
    assert_eq!(reopened.messages[0].blocks.len(), 1);
    assert_eq!(
        reopened.messages[0].usage,
        Some(TokenUsage {
            input_tokens: 12,
            output_tokens: 4
        })
    );
    assert_eq!(reopened.events.len(), 5);
    assert_eq!(reopened.state, SessionState::AwaitingApproval);
    assert!(matches!(
        reopened.events[0].kind,
        SessionEventKind::MessageCreated { .. }
    ));
    assert!(matches!(
        reopened.events[2].kind,
        SessionEventKind::StateChanged { .. }
    ));

    let projection = project(&reopened);
    assert_eq!(projection.message_count, 1);
    assert_eq!(projection.event_count, 5);
    assert_eq!(projection.token_usage.total(), 16);
    assert_eq!(projection.status, SessionState::AwaitingApproval);
    assert_eq!(projection.pending_approval_count, 0);
    assert_eq!(projection.tool_call_count, 0);

    store
        .rename_session(&session.id, "Sessão renomeada")
        .await
        .expect("rename session");
    let renamed = store.open_session(&session.id).await.expect("open session");
    assert_eq!(renamed.title.as_deref(), Some("Sessão renomeada"));

    let summaries = store.list_sessions().await.expect("list sessions");
    assert_eq!(summaries.len(), 1);
    assert_eq!(summaries[0].message_count, 1);
    assert_eq!(summaries[0].event_count, 5);
    assert_eq!(summaries[0].token_usage.total(), 16);
    assert_eq!(summaries[0].status, SessionState::AwaitingApproval);
    assert!(summaries[0].last_activity_at >= summaries[0].created_at);

    let projection = store
        .project_session(&session.id)
        .await
        .expect("project session");
    assert_eq!(projection.pending_approval_count, 0);
    assert_eq!(projection.tool_call_count, 0);

    assert!(
        store
            .delete_session(&session.id)
            .await
            .expect("delete session")
    );
    let missing = store.open_session(&session.id).await;
    assert!(matches!(missing, Err(SessionError::SessionNotFound(_))));
}

#[tokio::test]
async fn persists_sessions_across_reopen() {
    let path = temp_db("persist");
    let store = novidia_session::SessionStore::open(&path)
        .await
        .expect("open store");
    let session = store
        .create_session(CreateSessionOptions {
            title: Some("Persistente".to_owned()),
            working_directory: None,
            model: Some("model-a".to_owned()),
            state: None,
            id: Some("session-fixed".to_owned()),
        })
        .await
        .expect("create session");
    store
        .append_message(&session.id, text_message("msg-persist", "conteúdo durável"))
        .await
        .expect("append message");
    drop(store);

    let reopened = novidia_session::SessionStore::open(&path)
        .await
        .expect("reopen store");
    let loaded = reopened
        .open_session("session-fixed")
        .await
        .expect("open session");
    assert_eq!(loaded.title.as_deref(), Some("Persistente"));
    assert_eq!(loaded.model.as_deref(), Some("model-a"));
    assert_eq!(loaded.messages.len(), 1);
    assert_eq!(loaded.messages[0].id, "msg-persist");
    assert_eq!(loaded.events.len(), 1);

    let _ = std::fs::remove_file(&path);
}

#[tokio::test]
async fn migrates_older_schema() {
    let path = temp_db("migrate");
    {
        let connection = rusqlite::Connection::open(&path).expect("open raw database");
        connection
            .execute_batch(SCHEMA_MIGRATIONS[0])
            .expect("apply v1 migration");
        connection
            .pragma_update(None, "user_version", 1i64)
            .expect("stamp v1");
    }

    let store = novidia_session::SessionStore::open(&path)
        .await
        .expect("open store");
    assert_eq!(
        store.schema_version().await.expect("schema version"),
        SCHEMA_VERSION
    );

    store
        .create_session(CreateSessionOptions {
            title: None,
            working_directory: None,
            model: Some("model-after-migration".to_owned()),
            state: None,
            id: Some("migrated".to_owned()),
        })
        .await
        .expect("create session");
    let loaded = store.open_session("migrated").await.expect("open session");
    assert_eq!(loaded.model.as_deref(), Some("model-after-migration"));

    let _ = std::fs::remove_file(&path);
}

#[tokio::test]
async fn searches_message_content() {
    let store = novidia_session::SessionStore::open_in_memory()
        .await
        .expect("open store");
    let session = store
        .create_session(CreateSessionOptions::default())
        .await
        .expect("create session");
    store
        .append_message(
            &session.id,
            text_message("msg-search", "Rust e SQLite fazem uma boa dupla"),
        )
        .await
        .expect("append message");
    store
        .append_message(&session.id, text_message("msg-other", "nada a ver"))
        .await
        .expect("append message");

    let hits = store.search("sqlite", 10).await.expect("search");
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].message_id, "msg-search");
    assert_eq!(hits[0].session_id, session.id);
    assert!(hits[0].snippet.to_lowercase().contains("sqlite"));

    let case_insensitive = store.search("SQLITE", 10).await.expect("search");
    assert_eq!(case_insensitive.len(), 1);

    let empty = store.search("   ", 10).await.expect("search");
    assert!(empty.is_empty());
}

#[tokio::test]
async fn supports_concurrent_access() {
    let store = novidia_session::SessionStore::open_in_memory()
        .await
        .expect("open store");
    let session = store
        .create_session(CreateSessionOptions::default())
        .await
        .expect("create session");

    let mut tasks = JoinSet::new();
    for index in 0..4 {
        let store = store.clone();
        let session_id = session.id.clone();
        tasks.spawn(async move {
            store
                .append_message(
                    &session_id,
                    text_message(&format!("msg-{index}"), &format!("mensagem {index}")),
                )
                .await
        });
    }
    while let Some(result) = tasks.join_next().await {
        result.expect("task joins").expect("append message");
    }

    let loaded = store.open_session(&session.id).await.expect("open session");
    assert_eq!(loaded.messages.len(), 4);
    assert_eq!(loaded.events.len(), 4);
}
