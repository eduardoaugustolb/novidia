//! Estado persistido do dashboard (SQLite) — port de
//! `backend/dashboard-state.ts`, dividido por responsabilidade.

pub mod outcomes;
pub mod projects;
pub mod telemetry_store;
pub mod timings;
pub mod types;

pub use projects::lexical_resolve;
pub use telemetry_store::TelemetryItemInput;
pub use types::*;

use rusqlite::Connection;
use serde_json::Value;
use std::path::Path;
use std::sync::Mutex;

const SCHEMA: &str = r#"
    CREATE TABLE IF NOT EXISTS usage (
      day TEXT NOT NULL, model TEXT NOT NULL, calls INTEGER NOT NULL,
      tokens INTEGER NOT NULL, measured INTEGER NOT NULL, longest INTEGER NOT NULL,
      PRIMARY KEY (day, model)
    );
    CREATE TABLE IF NOT EXISTS mascots (id TEXT PRIMARY KEY, name TEXT, shape TEXT, color TEXT);
    CREATE TABLE IF NOT EXISTS proxy_settings (id INTEGER PRIMARY KEY CHECK (id = 1), value TEXT NOT NULL);
    CREATE TABLE IF NOT EXISTS usage_by_account (
      day TEXT NOT NULL, model TEXT NOT NULL, account TEXT NOT NULL,
      calls INTEGER NOT NULL, tokens INTEGER NOT NULL, measured INTEGER NOT NULL, longest INTEGER NOT NULL,
      PRIMARY KEY (day, model, account)
    );
    CREATE TABLE IF NOT EXISTS telemetry_events (
      id INTEGER PRIMARY KEY AUTOINCREMENT,
      at TEXT NOT NULL, day TEXT NOT NULL, model TEXT NOT NULL, account TEXT NOT NULL,
      transport TEXT NOT NULL, duration_ms INTEGER NOT NULL, measured INTEGER NOT NULL,
      input_tokens INTEGER NOT NULL, output_tokens INTEGER NOT NULL, total_tokens INTEGER NOT NULL,
      prompt_tokens INTEGER NOT NULL, tool_tokens INTEGER NOT NULL,
      skill_tokens INTEGER NOT NULL, mcp_tokens INTEGER NOT NULL,
      declared_tools INTEGER NOT NULL, declared_mcps INTEGER NOT NULL, declared_skills INTEGER NOT NULL,
      tool_calls INTEGER NOT NULL, mcp_calls INTEGER NOT NULL, skill_calls INTEGER NOT NULL
    );
    CREATE TABLE IF NOT EXISTS telemetry_items (
      day TEXT NOT NULL, model TEXT NOT NULL, kind TEXT NOT NULL, name TEXT NOT NULL,
      calls INTEGER NOT NULL DEFAULT 0, tokens INTEGER NOT NULL DEFAULT 0,
      duration_ms INTEGER NOT NULL DEFAULT 0, measured INTEGER NOT NULL DEFAULT 0,
      PRIMARY KEY (day, model, kind, name)
    );
    CREATE TABLE IF NOT EXISTS telemetry_runs (
      id INTEGER PRIMARY KEY AUTOINCREMENT,
      at TEXT NOT NULL, model TEXT NOT NULL, account TEXT, kind TEXT NOT NULL, name TEXT NOT NULL,
      duration_ms INTEGER NOT NULL DEFAULT 0, tokens INTEGER NOT NULL DEFAULT 0, source TEXT NOT NULL
    );
    CREATE TABLE IF NOT EXISTS orchestrator_config (
      id INTEGER PRIMARY KEY CHECK (id = 1),
      value TEXT NOT NULL
    );
    CREATE TABLE IF NOT EXISTS orchestrator_outcomes (
      id INTEGER PRIMARY KEY AUTOINCREMENT,
      at TEXT NOT NULL, day TEXT NOT NULL, model TEXT NOT NULL, account TEXT, transport TEXT,
      source TEXT NOT NULL, decision_reason TEXT, task_kind TEXT,
      ok INTEGER NOT NULL, timed_out INTEGER NOT NULL DEFAULT 0, failure_kind TEXT,
      ttft_ms INTEGER, duration_ms INTEGER NOT NULL, output_tokens INTEGER NOT NULL DEFAULT 0,
      tokens_per_sec REAL, failover_from TEXT
    );
    CREATE TABLE IF NOT EXISTS projects (
      id TEXT PRIMARY KEY,
      name TEXT NOT NULL,
      path TEXT NOT NULL UNIQUE,
      last_opened_at TEXT NOT NULL,
      created_at TEXT NOT NULL
    );
    CREATE INDEX IF NOT EXISTS projects_last_opened ON projects(last_opened_at DESC);
    CREATE TABLE IF NOT EXISTS vision_config (
      id INTEGER PRIMARY KEY CHECK (id = 1),
      value TEXT NOT NULL
    );
    CREATE TABLE IF NOT EXISTS vision_outcomes (
      id INTEGER PRIMARY KEY AUTOINCREMENT,
      at TEXT NOT NULL, day TEXT NOT NULL, vision_model TEXT NOT NULL, target_model TEXT,
      account TEXT, transport TEXT, source TEXT NOT NULL, decision_reason TEXT,
      ok INTEGER NOT NULL, timed_out INTEGER NOT NULL DEFAULT 0, cache_hit INTEGER NOT NULL DEFAULT 0,
      failure_kind TEXT, ttft_ms INTEGER, duration_ms INTEGER NOT NULL,
      image_bytes INTEGER, output_chars INTEGER NOT NULL DEFAULT 0, failover_from TEXT
    );
    CREATE INDEX IF NOT EXISTS telemetry_events_day ON telemetry_events(day);
    CREATE INDEX IF NOT EXISTS telemetry_items_name ON telemetry_items(kind, name);
    CREATE INDEX IF NOT EXISTS telemetry_runs_at ON telemetry_runs(at);
    CREATE INDEX IF NOT EXISTS orchestrator_outcomes_model_id ON orchestrator_outcomes(model, id DESC);
    CREATE INDEX IF NOT EXISTS orchestrator_outcomes_at ON orchestrator_outcomes(at);
    CREATE INDEX IF NOT EXISTS vision_outcomes_model_id ON vision_outcomes(vision_model, id DESC);
    CREATE INDEX IF NOT EXISTS vision_outcomes_at ON vision_outcomes(at);
    CREATE TABLE IF NOT EXISTS request_timings (
      id INTEGER PRIMARY KEY AUTOINCREMENT,
      at TEXT NOT NULL,
      day TEXT NOT NULL,
      source TEXT NOT NULL,
      model TEXT NOT NULL,
      account TEXT,
      transport TEXT NOT NULL,
      page_mode TEXT,
      ok INTEGER NOT NULL,
      failure_kind TEXT,
      http_status INTEGER,
      queue_ms INTEGER,
      page_prep_ms INTEGER,
      submit_ms INTEGER,
      dispatch_ms INTEGER,
      upstream_wait_ms INTEGER,
      stream_ms INTEGER,
      first_byte_ms INTEGER,
      total_ms INTEGER NOT NULL,
      output_tokens INTEGER NOT NULL DEFAULT 0,
      tokens_per_sec REAL
    );
    CREATE INDEX IF NOT EXISTS request_timings_at ON request_timings(at);
    CREATE INDEX IF NOT EXISTS request_timings_model_at ON request_timings(model, at DESC);
"#;

pub struct DashboardState {
    pub(crate) conn: Mutex<Connection>,
}

fn read_settings_conn(conn: &Connection) -> DashboardSettings {
    let row: Result<String, _> = conn.query_row("SELECT value FROM proxy_settings WHERE id = 1", [], |r| r.get(0));
    match row {
        Ok(text) => serde_json::from_str::<Value>(&text)
            .ok()
            .and_then(|v| if let Value::Object(m) = v { Some(m) } else { None })
            .unwrap_or_default(),
        Err(_) => Default::default(),
    }
}

/// Lê apenas as settings, sem abrir para escrita (equivalente a
/// `loadDashboardSettings`).
pub fn load_dashboard_settings(path: &Path) -> DashboardSettings {
    if !path.exists() {
        return Default::default();
    }
    let conn = match Connection::open_with_flags(
        path,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    ) {
        Ok(c) => c,
        Err(_) => return Default::default(),
    };
    let _ = conn.pragma_update(None, "busy_timeout", 3000);
    let exists: Result<i64, _> = conn.query_row(
        "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'proxy_settings'",
        [],
        |r| r.get(0),
    );
    if exists.is_err() {
        return Default::default();
    }
    read_settings_conn(&conn)
}

pub fn open_dashboard_state(path: &Path) -> DashboardState {
    let conn = Connection::open(path).expect("abrir dashboard.sqlite");
    let _ = conn.pragma_update(None, "busy_timeout", 3000);
    conn.execute_batch(SCHEMA).expect("criar schema do dashboard");
    // Migração: coluna task_kind em bancos antigos.
    let has_task_kind: bool = conn
        .prepare("PRAGMA table_info(orchestrator_outcomes)")
        .and_then(|mut stmt| {
            let cols = stmt.query_map([], |row| row.get::<_, String>(1))?.collect::<Result<Vec<_>, _>>()?;
            Ok(cols.iter().any(|c| c == "task_kind"))
        })
        .unwrap_or(true);
    if !has_task_kind {
        let _ = conn.execute("ALTER TABLE orchestrator_outcomes ADD COLUMN task_kind TEXT", []);
    }
    DashboardState { conn: Mutex::new(conn) }
}

impl DashboardState {
    pub fn settings(&self) -> DashboardSettings {
        let conn = self.conn.lock().unwrap();
        read_settings_conn(&conn)
    }

    pub fn save_settings(&self, value: &DashboardSettings) {
        let conn = self.conn.lock().unwrap();
        let text = serde_json::to_string(&Value::Object(value.clone())).unwrap_or_default();
        let _ = conn.execute("INSERT OR REPLACE INTO proxy_settings VALUES (1, ?1)", rusqlite::params![text]);
    }

    pub fn record(&self, model: &str, account: &str, tokens: Option<i64>, elapsed_ms: i64) {
        let conn = self.conn.lock().unwrap();
        let day = now_iso()[..10].to_string();
        let _ = conn.execute(
            "INSERT INTO usage_by_account VALUES (?1, ?2, ?3, 1, ?4, ?5, ?6)
             ON CONFLICT(day, model, account) DO UPDATE SET calls = calls + 1,
               tokens = tokens + excluded.tokens, measured = measured + excluded.measured,
               longest = MAX(longest, excluded.longest)",
            rusqlite::params![
                day,
                model,
                account,
                tokens.unwrap_or(0),
                if tokens.is_none() { 0 } else { 1 },
                elapsed_ms
            ],
        );
    }

    pub fn usage(&self) -> Vec<Value> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn
            .prepare(
                "SELECT day, model, NULL AS account, calls, tokens, measured, longest FROM usage
                 UNION ALL SELECT day, model, account, calls, tokens, measured, longest FROM usage_by_account
                 ORDER BY day, model, account",
            )
            .unwrap();
        let rows = stmt
            .query_map([], |row| {
                Ok(serde_json::json!({
                    "day": row.get::<_, String>(0)?,
                    "model": row.get::<_, String>(1)?,
                    "account": row.get::<_, Option<String>>(2)?,
                    "calls": row.get::<_, i64>(3)?,
                    "tokens": row.get::<_, i64>(4)?,
                    "measured": row.get::<_, i64>(5)?,
                    "longest": row.get::<_, i64>(6)?,
                }))
            })
            .unwrap()
            .filter_map(|r| r.ok())
            .collect();
        rows
    }

    pub fn mascots(&self) -> Vec<Value> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare("SELECT id, name, shape, color FROM mascots").unwrap();
        stmt.query_map([], |row| {
            Ok(serde_json::json!({
                "id": row.get::<_, Option<String>>(0)?,
                "name": row.get::<_, Option<String>>(1)?,
                "shape": row.get::<_, Option<String>>(2)?,
                "color": row.get::<_, Option<String>>(3)?,
            }))
        })
        .unwrap()
        .filter_map(|r| r.ok())
        .collect()
    }

    pub fn mascot(&self, id: &str, name: &str, shape: &str, color: &str) {
        let conn = self.conn.lock().unwrap();
        let _ = conn.execute(
            "INSERT OR REPLACE INTO mascots VALUES (?1, ?2, ?3, ?4)",
            rusqlite::params![id, name, shape, color],
        );
    }

    pub fn rename(&self, from: &str, to: &str) {
        if from == to {
            return;
        }
        let mut conn = self.conn.lock().unwrap();
        let tx = conn.transaction().unwrap();
        let _ = tx.execute("DELETE FROM mascots WHERE id = ?1", rusqlite::params![to]);
        let _ = tx.execute("UPDATE mascots SET id = ?1 WHERE id = ?2", rusqlite::params![to, from]);
        let _ = tx.execute(
            "INSERT INTO usage_by_account SELECT day, model, ?1, calls, tokens, measured, longest FROM usage_by_account
             WHERE account = ?2
             ON CONFLICT(day, model, account) DO UPDATE SET calls = calls + excluded.calls,
               tokens = tokens + excluded.tokens, measured = excluded.measured, longest = MAX(longest, excluded.longest)",
            rusqlite::params![to, from],
        );
        let _ = tx.execute("DELETE FROM usage_by_account WHERE account = ?1", rusqlite::params![from]);
        let _ = tx.commit();
    }

    pub fn remove(&self, id: &str) {
        let conn = self.conn.lock().unwrap();
        let _ = conn.execute("DELETE FROM mascots WHERE id = ?1", rusqlite::params![id]);
    }

    pub fn close(&self) {
        // rusqlite fecha ao dropar a conexão; nada a fazer aqui.
    }
}
