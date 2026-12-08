use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::{DateTime, Utc};
use rusqlite::{Connection, OptionalExtension, params};

use crate::error::{Result, SessionError};
use crate::model::{
    CreateSessionOptions, Message, MessageBlock, MessageRole, Session, SessionEvent,
    SessionEventKind, SessionState, TokenUsage, UpdateSessionOptions,
};
use crate::projection::SessionSummary;

/// SQLite application id used to recognize databases owned by this crate.
pub const APPLICATION_ID: i64 = 0x4E56_5345;

/// Schema version understood by this build.
pub const SCHEMA_VERSION: u32 = 3;

/// Ordered list of schema migrations. Index `i` migrates to version `i + 1`.
pub const SCHEMA_MIGRATIONS: &[&str] = &[MIGRATION_V1, MIGRATION_V2, MIGRATION_V3];

const MIGRATION_V1: &str = r#"
CREATE TABLE sessions (
  id                TEXT PRIMARY KEY,
  title             TEXT,
  working_directory TEXT,
  state             TEXT NOT NULL,
  created_at        INTEGER NOT NULL,
  updated_at        INTEGER NOT NULL
) STRICT;

CREATE TABLE messages (
  id            TEXT PRIMARY KEY,
  session_id    TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
  role          TEXT NOT NULL,
  created_at    INTEGER NOT NULL,
  ordinal       INTEGER NOT NULL,
  input_tokens  INTEGER NOT NULL DEFAULT 0,
  output_tokens INTEGER NOT NULL DEFAULT 0,
  UNIQUE(session_id, ordinal)
) STRICT;

CREATE TABLE message_blocks (
  message_id TEXT NOT NULL REFERENCES messages(id) ON DELETE CASCADE,
  ordinal    INTEGER NOT NULL,
  kind       TEXT NOT NULL,
  content    TEXT NOT NULL,
  PRIMARY KEY (message_id, ordinal)
) STRICT;

CREATE TABLE session_events (
  session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
  seq        INTEGER NOT NULL,
  type       TEXT NOT NULL,
  payload    TEXT NOT NULL,
  created_at INTEGER NOT NULL,
  PRIMARY KEY (session_id, seq)
) STRICT;

CREATE INDEX idx_messages_session ON messages(session_id, created_at);
CREATE INDEX idx_message_blocks_message ON message_blocks(message_id);
CREATE INDEX idx_events_session_time ON session_events(session_id, created_at);
CREATE INDEX idx_sessions_updated_at ON sessions(updated_at DESC);
"#;

const MIGRATION_V2: &str = r#"
ALTER TABLE sessions ADD COLUMN model TEXT;
CREATE INDEX idx_sessions_created_at ON sessions(created_at DESC);
"#;

const MIGRATION_V3: &str = r#"
ALTER TABLE sessions ADD COLUMN pinned INTEGER NOT NULL DEFAULT 0;
ALTER TABLE sessions ADD COLUMN archived INTEGER NOT NULL DEFAULT 0;
"#;

/// One search hit over message content.
#[derive(Debug, Clone, PartialEq)]
pub struct SearchHit {
    pub session_id: String,
    pub message_id: String,
    pub role: MessageRole,
    pub snippet: String,
    pub created_at: DateTime<Utc>,
}

/// Persistent, thread-safe session store backed by SQLite.
///
/// Every public method is asynchronous; SQLite work runs in
/// `tokio::task::spawn_blocking`, so the store never blocks the async runtime.
#[derive(Clone)]
pub struct SessionStore {
    connection: Arc<Mutex<Connection>>,
    path: Option<PathBuf>,
}

impl SessionStore {
    /// Opens (creating it when needed) the database at `path` and applies migrations.
    pub async fn open(path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref().to_path_buf();
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent)?;
        }
        Self::open_blocking(Some(path)).await
    }

    /// Opens a private in-memory database, mostly useful for tests.
    pub async fn open_in_memory() -> Result<Self> {
        Self::open_blocking(None).await
    }

    async fn open_blocking(path: Option<PathBuf>) -> Result<Self> {
        let path_for_task = path.clone();
        let connection = tokio::task::spawn_blocking(move || -> Result<Connection> {
            let connection = match &path_for_task {
                Some(path) => Connection::open(path)?,
                None => Connection::open_in_memory()?,
            };
            connection.busy_timeout(Duration::from_secs(5))?;
            connection.pragma_update(None, "foreign_keys", "ON")?;
            if path_for_task.is_some() {
                // WAL keeps readers from blocking writers; failure is not fatal.
                let _ = connection.query_row("PRAGMA journal_mode = WAL", [], |row| {
                    row.get::<_, String>(0)
                });
            }
            prepare_connection(&connection)?;
            Ok(connection)
        })
        .await
        .map_err(|error| SessionError::InvalidValue(format!("database task failed: {error}")))??;

        Ok(Self {
            connection: Arc::new(Mutex::new(connection)),
            path,
        })
    }

    /// Filesystem path of the database, when it is not an in-memory one.
    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    /// Current schema version stored in the database.
    pub async fn schema_version(&self) -> Result<u32> {
        self.with_connection(|connection| {
            let version: u32 =
                connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
            Ok(version)
        })
        .await
    }

    /// Creates and persists a new session.
    pub async fn create_session(&self, options: CreateSessionOptions) -> Result<Session> {
        let now = Utc::now();
        let id = options
            .id
            .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
        let state = options.state.unwrap_or(SessionState::Active);
        let title = options.title.clone();
        let working_directory = options
            .working_directory
            .as_ref()
            .map(|path| path.to_string_lossy().into_owned());
        let model = options.model.clone();

        let id_for_store = id.clone();
        self.with_connection(move |connection| {
            let id = id_for_store.clone();
            connection.execute(
                "INSERT INTO sessions (id, title, working_directory, state, created_at, updated_at, model)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![
                    id,
                    title,
                    working_directory,
                    state.as_str(),
                    to_millis(now),
                    to_millis(now),
                    model,
                ],
            )?;
            Ok(())
        })
        .await?;

        Ok(Session {
            id,
            title: options.title,
            working_directory: options.working_directory,
            model: options.model,
            state,
            pinned: false,
            archived: false,
            created_at: now,
            updated_at: now,
            messages: Vec::new(),
            events: Vec::new(),
        })
    }

    /// Lists every session, most recently updated first.
    pub async fn list_sessions(&self) -> Result<Vec<SessionSummary>> {
        self.with_connection(|connection| {
            let mut statement = connection.prepare(
                "SELECT s.id, s.title, s.working_directory, s.model, s.state, s.pinned, s.archived, s.created_at, s.updated_at,
                        (SELECT COUNT(*) FROM messages m WHERE m.session_id = s.id) AS message_count,
                        (SELECT COUNT(*) FROM session_events e WHERE e.session_id = s.id) AS event_count,
                        (SELECT COALESCE(SUM(m.input_tokens), 0) FROM messages m WHERE m.session_id = s.id) AS input_tokens,
                        (SELECT COALESCE(SUM(m.output_tokens), 0) FROM messages m WHERE m.session_id = s.id) AS output_tokens,
                        COALESCE((SELECT MAX(e.created_at) FROM session_events e WHERE e.session_id = s.id), s.updated_at) AS last_activity_at
                 FROM sessions s
                 ORDER BY s.pinned DESC, s.updated_at DESC, s.id ASC",
            )?;
            let rows = statement.query_map([], |row| {
                let state: String = row.get("state")?;
                let pinned: i64 = row.get("pinned")?;
                let archived: i64 = row.get("archived")?;
                Ok((
                    row.get::<_, String>("id")?,
                    row.get::<_, Option<String>>("title")?,
                    row.get::<_, Option<String>>("working_directory")?,
                    row.get::<_, Option<String>>("model")?,
                    state,
                    pinned != 0,
                    archived != 0,
                    row.get::<_, i64>("message_count")?,
                    row.get::<_, i64>("event_count")?,
                    row.get::<_, i64>("input_tokens")?,
                    row.get::<_, i64>("output_tokens")?,
                    row.get::<_, i64>("created_at")?,
                    row.get::<_, i64>("updated_at")?,
                    row.get::<_, i64>("last_activity_at")?,
                ))
            })?;

            let mut summaries = Vec::new();
            for row in rows {
                let (
                    id,
                    title,
                    working_directory,
                    model,
                    state,
                    pinned,
                    archived,
                    message_count,
                    event_count,
                    input_tokens,
                    output_tokens,
                    created_at,
                    updated_at,
                    last_activity_at,
                ) = row?;
                let state = SessionState::from_str_lossy(&state).unwrap_or(SessionState::Idle);
                summaries.push(SessionSummary {
                    id,
                    title,
                    working_directory: working_directory.map(PathBuf::from),
                    model,
                    status: state,
                    state,
                    pinned,
                    archived,
                    message_count: message_count as usize,
                    event_count: event_count as usize,
                    token_usage: TokenUsage {
                        input_tokens: input_tokens as u64,
                        output_tokens: output_tokens as u64,
                    },
                    created_at: from_millis(created_at)?,
                    updated_at: from_millis(updated_at)?,
                    last_activity_at: from_millis(last_activity_at)?,
                });
            }
            Ok(summaries)
        })
        .await
    }

    /// Opens a session with all its messages and events.
    pub async fn open_session(&self, id: &str) -> Result<Session> {
        let id = id.to_owned();
        self.with_connection(move |connection| load_session(connection, &id))
            .await
    }

    /// Derives the UI projection of a persisted session.
    pub async fn project_session(&self, id: &str) -> Result<crate::projection::SessionProjection> {
        let session = self.open_session(id).await?;
        Ok(crate::projection::project(&session))
    }

    /// Renames a session.
    pub async fn rename_session(&self, id: &str, title: impl Into<String>) -> Result<()> {
        let id = id.to_owned();
        let title = title.into();
        self.with_connection(move |connection| {
            ensure_session_exists(connection, &id)?;
            connection.execute(
                "UPDATE sessions SET title = ?2, updated_at = ?3 WHERE id = ?1",
                params![id, title, to_millis(Utc::now())],
            )?;
            Ok(())
        })
        .await
    }

    /// Updates mutable metadata fields (`title`, `working_directory`, `pinned`, `archived`) of a session.
    pub async fn update_session(&self, id: &str, options: UpdateSessionOptions) -> Result<Session> {
        let id = id.to_owned();
        self.with_connection(move |connection| {
            ensure_session_exists(connection, &id)?;
            let now = to_millis(Utc::now());
            if let Some(title) = options.title {
                connection.execute(
                    "UPDATE sessions SET title = ?2, updated_at = ?3 WHERE id = ?1",
                    params![id, title, now],
                )?;
            }
            if let Some(working_directory) = options.working_directory {
                let dir = working_directory.map(|p| p.to_string_lossy().into_owned());
                connection.execute(
                    "UPDATE sessions SET working_directory = ?2, updated_at = ?3 WHERE id = ?1",
                    params![id, dir, now],
                )?;
            }
            if let Some(pinned) = options.pinned {
                connection.execute(
                    "UPDATE sessions SET pinned = ?2, updated_at = ?3 WHERE id = ?1",
                    params![id, i64::from(pinned), now],
                )?;
            }
            if let Some(archived) = options.archived {
                connection.execute(
                    "UPDATE sessions SET archived = ?2, updated_at = ?3 WHERE id = ?1",
                    params![id, i64::from(archived), now],
                )?;
            }
            load_session(connection, &id)
        })
        .await
    }

    /// Deletes a session and everything attached to it.
    pub async fn delete_session(&self, id: &str) -> Result<bool> {
        let id = id.to_owned();
        self.with_connection(move |connection| {
            ensure_session_exists(connection, &id)?;
            connection.execute("DELETE FROM sessions WHERE id = ?1", params![id])?;
            Ok(true)
        })
        .await
    }

    /// Appends a message to a session and records a `MessageCreated` event.
    pub async fn append_message(&self, session_id: &str, message: Message) -> Result<Message> {
        let session_id = session_id.to_owned();
        let message_id = message.id.clone();
        let role = message.role;
        let message_for_store = message.clone();

        self.with_connection(move |connection| {
            ensure_session_exists(connection, &session_id)?;
            let ordinal: i64 = connection.query_row(
                "SELECT COUNT(*) FROM messages WHERE session_id = ?1",
                params![session_id],
                |row| row.get(0),
            )?;
            let usage = message_for_store.usage.unwrap_or_default();
            connection.execute(
                "INSERT INTO messages (id, session_id, role, created_at, ordinal, input_tokens, output_tokens)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![
                    message_for_store.id,
                    session_id,
                    role.as_str(),
                    to_millis(message_for_store.created_at),
                    ordinal,
                    usage.input_tokens as i64,
                    usage.output_tokens as i64,
                ],
            )?;
            for (index, block) in message_for_store.blocks.iter().enumerate() {
                let kind = block_kind(block);
                let content = serde_json::to_string(block)?;
                connection.execute(
                    "INSERT INTO message_blocks (message_id, ordinal, kind, content)
                     VALUES (?1, ?2, ?3, ?4)",
                    params![message_for_store.id, index as i64, kind, content],
                )?;
            }
            touch_session(connection, &session_id)?;
            insert_event(
                connection,
                &session_id,
                &SessionEventKind::MessageCreated {
                    message_id: message_id.clone(),
                    role,
                },
            )?;
            Ok(())
        })
        .await?;

        Ok(message)
    }

    /// Appends an event to the session log, assigning the next sequence number.
    pub async fn append_event(
        &self,
        session_id: &str,
        kind: SessionEventKind,
    ) -> Result<SessionEvent> {
        let session_id = session_id.to_owned();
        self.with_connection(move |connection| {
            ensure_session_exists(connection, &session_id)?;
            let event = insert_event(connection, &session_id, &kind)?;
            touch_session(connection, &session_id)?;
            Ok(event)
        })
        .await
    }

    /// Changes the session state and records a `StateChanged` event.
    pub async fn set_state(&self, session_id: &str, state: SessionState) -> Result<()> {
        let session_id = session_id.to_owned();
        self.with_connection(move |connection| {
            let current = read_state(connection, &session_id)?;
            if current == state {
                return Ok(());
            }
            connection.execute(
                "UPDATE sessions SET state = ?2, updated_at = ?3 WHERE id = ?1",
                params![session_id, state.as_str(), to_millis(Utc::now())],
            )?;
            insert_event(
                connection,
                &session_id,
                &SessionEventKind::StateChanged {
                    from: current,
                    to: state,
                },
            )?;
            Ok(())
        })
        .await
    }

    /// Searches message content with a case-insensitive `LIKE` scan.
    pub async fn search(&self, query: &str, limit: usize) -> Result<Vec<SearchHit>> {
        let query = query.trim().to_owned();
        if query.is_empty() {
            return Ok(Vec::new());
        }
        let limit = limit.max(1) as i64;
        self.with_connection(move |connection| {
            let pattern = format!("%{}%", escape_like(&query));
            let mut statement = connection.prepare(
                "SELECT m.session_id, m.id, m.role, m.created_at, b.content
                 FROM messages m
                 JOIN message_blocks b ON b.message_id = m.id
                 WHERE b.kind IN ('text', 'reasoning', 'tool_result')
                   AND b.content LIKE ?1 ESCAPE '\\'
                 ORDER BY m.created_at DESC, m.id ASC
                 LIMIT ?2",
            )?;
            let rows = statement.query_map(params![pattern, limit], |row| {
                let role: String = row.get("role")?;
                let content: String = row.get("content")?;
                Ok((
                    row.get::<_, String>("session_id")?,
                    row.get::<_, String>("id")?,
                    role,
                    content,
                    row.get::<_, i64>("created_at")?,
                ))
            })?;

            let mut hits = Vec::new();
            for row in rows {
                let (session_id, message_id, role, content, created_at) = row?;
                let block: MessageBlock =
                    serde_json::from_str(&content).unwrap_or(MessageBlock::Text { text: content });
                let text = block.text().unwrap_or_default().to_owned();
                hits.push(SearchHit {
                    session_id,
                    message_id,
                    role: MessageRole::from_str_lossy(&role).unwrap_or(MessageRole::User),
                    snippet: snippet(&text, &query),
                    created_at: from_millis(created_at)?,
                });
            }
            Ok(hits)
        })
        .await
    }

    async fn with_connection<T, F>(&self, operation: F) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce(&Connection) -> Result<T> + Send + 'static,
    {
        let connection = Arc::clone(&self.connection);
        tokio::task::spawn_blocking(move || {
            let guard = connection
                .lock()
                .map_err(|_| SessionError::InvalidValue("database lock poisoned".to_owned()))?;
            operation(&guard)
        })
        .await
        .map_err(|error| SessionError::InvalidValue(format!("database task failed: {error}")))?
    }
}

fn prepare_connection(connection: &Connection) -> Result<()> {
    let application_id: i64 =
        connection.pragma_query_value(None, "application_id", |row| row.get(0))?;
    if application_id != 0 && application_id != APPLICATION_ID {
        return Err(SessionError::InvalidValue(
            "database belongs to another application".to_owned(),
        ));
    }
    connection.pragma_update(None, "application_id", APPLICATION_ID)?;
    migrate(connection)
}

fn migrate(connection: &Connection) -> Result<()> {
    let current: u32 = connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
    if current > SCHEMA_VERSION {
        return Err(SessionError::UnsupportedSchema {
            found: current,
            supported: SCHEMA_VERSION,
        });
    }
    for (index, migration) in SCHEMA_MIGRATIONS.iter().enumerate() {
        let target = index as u32 + 1;
        if target <= current {
            continue;
        }
        connection.execute_batch("BEGIN IMMEDIATE;")?;
        match connection.execute_batch(migration) {
            Ok(()) => {}
            Err(error) => {
                let _ = connection.execute_batch("ROLLBACK;");
                return Err(SessionError::Database(error));
            }
        }
        connection.pragma_update(None, "user_version", target)?;
        connection.execute_batch("COMMIT;")?;
    }
    Ok(())
}

fn ensure_session_exists(connection: &Connection, id: &str) -> Result<()> {
    let found: Option<String> = connection
        .query_row(
            "SELECT id FROM sessions WHERE id = ?1",
            params![id],
            |row| row.get(0),
        )
        .optional()?;
    match found {
        Some(_) => Ok(()),
        None => Err(SessionError::SessionNotFound(id.to_owned())),
    }
}

fn read_state(connection: &Connection, id: &str) -> Result<SessionState> {
    let state: Option<String> = connection
        .query_row(
            "SELECT state FROM sessions WHERE id = ?1",
            params![id],
            |row| row.get(0),
        )
        .optional()?;
    match state {
        Some(state) => Ok(SessionState::from_str_lossy(&state).unwrap_or(SessionState::Idle)),
        None => Err(SessionError::SessionNotFound(id.to_owned())),
    }
}

fn touch_session(connection: &Connection, id: &str) -> Result<()> {
    connection.execute(
        "UPDATE sessions SET updated_at = ?2 WHERE id = ?1",
        params![id, to_millis(Utc::now())],
    )?;
    Ok(())
}

fn insert_event(
    connection: &Connection,
    session_id: &str,
    kind: &SessionEventKind,
) -> Result<SessionEvent> {
    let seq: i64 = connection.query_row(
        "SELECT COALESCE(MAX(seq), -1) + 1 FROM session_events WHERE session_id = ?1",
        params![session_id],
        |row| row.get(0),
    )?;
    let now = Utc::now();
    let payload = serde_json::to_string(kind)?;
    let event_type = event_type(kind);
    connection.execute(
        "INSERT INTO session_events (session_id, seq, type, payload, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5)",
        params![session_id, seq, event_type, payload, to_millis(now)],
    )?;
    Ok(SessionEvent {
        seq,
        kind: kind.clone(),
        created_at: now,
    })
}

fn event_type(kind: &SessionEventKind) -> &'static str {
    match kind {
        SessionEventKind::MessageCreated { .. } => "message_created",
        SessionEventKind::TextDelta { .. } => "text_delta",
        SessionEventKind::ToolCalled { .. } => "tool_called",
        SessionEventKind::ApprovalRequested { .. } => "approval_requested",
        SessionEventKind::StateChanged { .. } => "state_changed",
        SessionEventKind::Error { .. } => "error",
        SessionEventKind::Terminated { .. } => "terminated",
    }
}

fn block_kind(block: &MessageBlock) -> &'static str {
    match block {
        MessageBlock::Text { .. } => "text",
        MessageBlock::ToolCall { .. } => "tool_call",
        MessageBlock::ToolResult { .. } => "tool_result",
        MessageBlock::Reasoning { .. } => "reasoning",
    }
}

fn load_session(connection: &Connection, id: &str) -> Result<Session> {
    let session = connection
        .query_row(
            "SELECT id, title, working_directory, model, state, pinned, archived, created_at, updated_at
             FROM sessions WHERE id = ?1",
            params![id],
            |row| {
                let pinned: i64 = row.get("pinned")?;
                let archived: i64 = row.get("archived")?;
                Ok((
                    row.get::<_, String>("id")?,
                    row.get::<_, Option<String>>("title")?,
                    row.get::<_, Option<String>>("working_directory")?,
                    row.get::<_, Option<String>>("model")?,
                    row.get::<_, String>("state")?,
                    pinned != 0,
                    archived != 0,
                    row.get::<_, i64>("created_at")?,
                    row.get::<_, i64>("updated_at")?,
                ))
            },
        )
        .optional()?
        .ok_or_else(|| SessionError::SessionNotFound(id.to_owned()))?;

    let (
        session_id,
        title,
        working_directory,
        model,
        state,
        pinned,
        archived,
        created_at,
        updated_at,
    ) = session;
    let session = Session {
        id: session_id,
        title,
        working_directory: working_directory.map(PathBuf::from),
        model,
        state: SessionState::from_str_lossy(&state).unwrap_or(SessionState::Idle),
        pinned,
        archived,
        created_at: from_millis(created_at)?,
        updated_at: from_millis(updated_at)?,
        messages: Vec::new(),
        events: Vec::new(),
    };

    let messages = load_messages(connection, id)?;
    let events = load_events(connection, id)?;

    Ok(Session {
        messages,
        events,
        ..session
    })
}

fn load_messages(connection: &Connection, session_id: &str) -> Result<Vec<Message>> {
    let mut statement = connection.prepare(
        "SELECT id, role, created_at, input_tokens, output_tokens
         FROM messages WHERE session_id = ?1 ORDER BY ordinal ASC",
    )?;
    let rows = statement.query_map(params![session_id], |row| {
        let role: String = row.get("role")?;
        let input_tokens: i64 = row.get("input_tokens")?;
        let output_tokens: i64 = row.get("output_tokens")?;
        Ok((
            row.get::<_, String>("id")?,
            role,
            row.get::<_, i64>("created_at")?,
            input_tokens,
            output_tokens,
        ))
    })?;

    let mut messages = Vec::new();
    for row in rows {
        let (id, role, created_at, input_tokens, output_tokens) = row?;
        let blocks = load_blocks(connection, &id)?;
        let role = MessageRole::from_str_lossy(&role)
            .ok_or_else(|| SessionError::InvalidValue(format!("unknown message role: {role}")))?;
        messages.push(Message {
            id,
            role,
            blocks,
            created_at: from_millis(created_at)?,
            usage: if input_tokens == 0 && output_tokens == 0 {
                None
            } else {
                Some(TokenUsage {
                    input_tokens: input_tokens as u64,
                    output_tokens: output_tokens as u64,
                })
            },
        });
    }
    Ok(messages)
}

fn load_blocks(connection: &Connection, message_id: &str) -> Result<Vec<MessageBlock>> {
    let mut statement = connection
        .prepare("SELECT content FROM message_blocks WHERE message_id = ?1 ORDER BY ordinal ASC")?;
    let rows = statement.query_map(params![message_id], |row| row.get::<_, String>(0))?;
    let mut blocks = Vec::new();
    for row in rows {
        let content: String = row?;
        let block: MessageBlock = serde_json::from_str(&content)?;
        blocks.push(block);
    }
    Ok(blocks)
}

fn load_events(connection: &Connection, session_id: &str) -> Result<Vec<SessionEvent>> {
    let mut statement = connection.prepare(
        "SELECT seq, payload, created_at FROM session_events WHERE session_id = ?1 ORDER BY seq ASC",
    )?;
    let rows = statement.query_map(params![session_id], |row| {
        Ok((
            row.get::<_, i64>("seq")?,
            row.get::<_, String>("payload")?,
            row.get::<_, i64>("created_at")?,
        ))
    })?;

    let mut events = Vec::new();
    for row in rows {
        let (seq, payload, created_at) = row?;
        let kind: SessionEventKind = serde_json::from_str(&payload)?;
        events.push(SessionEvent {
            seq,
            kind,
            created_at: from_millis(created_at)?,
        });
    }
    Ok(events)
}

fn to_millis(time: DateTime<Utc>) -> i64 {
    time.timestamp_millis()
}

fn from_millis(millis: i64) -> Result<DateTime<Utc>> {
    DateTime::from_timestamp_millis(millis)
        .ok_or_else(|| SessionError::InvalidValue(format!("invalid timestamp: {millis}")))
}

fn escape_like(value: &str) -> String {
    value
        .replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_")
}

fn snippet(text: &str, query: &str) -> String {
    const WINDOW: usize = 120;
    let lower_text = text.to_lowercase();
    let position = lower_text.find(&query.to_lowercase());
    match position {
        Some(position) => {
            let start = position.saturating_sub(WINDOW / 2);
            let end = (position + query.len() + WINDOW / 2).min(text.len());
            let start = floor_char_boundary(text, start);
            let end = floor_char_boundary(text, end);
            text[start..end].trim().to_owned()
        }
        None => text.chars().take(WINDOW).collect(),
    }
}

fn floor_char_boundary(text: &str, mut index: usize) -> usize {
    while index > 0 && !text.is_char_boundary(index) {
        index -= 1;
    }
    index
}
