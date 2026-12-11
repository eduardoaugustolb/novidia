//! Telemetria persistida — port de `recordTelemetry`/`recordRun`/`telemetry`.

use super::types::{day_of, js_round_i64, now_iso};
use super::DashboardState;
use crate::telemetry::{NamedItem, TelemetryEvent, TelemetryRun};
use serde_json::{json, Value};

/// Item com contagem de chamadas (NamedItem & { calls? } no TS).
#[derive(Debug, Clone, PartialEq)]
pub struct TelemetryItemInput {
    pub item: NamedItem,
    pub calls: Option<i64>,
}

fn kind_str(kind: &crate::telemetry::NamedKind) -> &'static str {
    kind.as_str()
}

impl DashboardState {
    pub fn record_telemetry(&self, event: &TelemetryEvent, items: &[TelemetryItemInput]) {
        let at = event.at.clone().unwrap_or_else(now_iso);
        let day = day_of(&at);
        let mut conn = self.conn.lock().unwrap();
        let tx = conn.transaction().unwrap();
        let _ = tx.execute(
            "INSERT INTO telemetry_events (
              at, day, model, account, transport, duration_ms, measured,
              input_tokens, output_tokens, total_tokens, prompt_tokens, tool_tokens, skill_tokens, mcp_tokens,
              declared_tools, declared_mcps, declared_skills, tool_calls, mcp_calls, skill_calls
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20)",
            rusqlite::params![
                at, day, event.model, event.account, event.transport,
                js_round_i64(event.duration_ms as f64).max(0),
                if event.measured { 1 } else { 0 },
                event.input_tokens, event.output_tokens, event.total_tokens,
                event.prompt_tokens, event.tool_tokens, event.skill_tokens, event.mcp_tokens,
                event.declared_tools, event.declared_mcps, event.declared_skills,
                event.tool_calls, event.mcp_calls, event.skill_calls
            ],
        );
        for entry in items {
            let _ = tx.execute(
                "INSERT INTO telemetry_items (day, model, kind, name, calls, tokens, duration_ms, measured)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, 0, ?7)
                 ON CONFLICT(day, model, kind, name) DO UPDATE SET calls = calls + excluded.calls,
                   tokens = tokens + excluded.tokens, duration_ms = duration_ms + excluded.duration_ms,
                   measured = MAX(measured, excluded.measured)",
                rusqlite::params![
                    day, event.model, kind_str(&entry.item.kind), entry.item.name,
                    entry.calls.unwrap_or(1), entry.item.tokens,
                    if event.measured { 1 } else { 0 }
                ],
            );
        }
        let _ = tx.commit();
    }

    pub fn record_run(&self, run: &TelemetryRun) {
        let at = run.at.clone().unwrap_or_else(now_iso);
        let day = day_of(&at);
        let mut conn = self.conn.lock().unwrap();
        let tx = conn.transaction().unwrap();
        let tokens = js_round_i64(run.tokens as f64).max(0);
        let duration = js_round_i64(run.duration_ms as f64).max(0);
        let _ = tx.execute(
            "INSERT INTO telemetry_runs (at, model, account, kind, name, duration_ms, tokens, source)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            rusqlite::params![at, run.model, run.account, run.kind.as_str(), run.name, duration, tokens, run.source],
        );
        let _ = tx.execute(
            "INSERT INTO telemetry_items (day, model, kind, name, calls, tokens, duration_ms, measured)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 0)
             ON CONFLICT(day, model, kind, name) DO UPDATE SET calls = calls + excluded.calls,
               tokens = tokens + excluded.tokens, duration_ms = duration_ms + excluded.duration_ms,
               measured = MAX(measured, excluded.measured)",
            rusqlite::params![day, run.model, run.kind.as_str(), run.name, run.calls.unwrap_or(1), tokens, duration],
        );
        let _ = tx.commit();
    }

    /// Agregações consumidas pelo dashboard. As linhas devolvidas espelham
    /// as colunas/aliases dos SELECTs do TS, na mesma ordem.
    pub fn telemetry(&self) -> Value {
        let conn = self.conn.lock().unwrap();
        let totals = query_one(&conn, "SELECT COUNT(*) AS events,
            COALESCE(SUM(input_tokens), 0) AS input_tokens,
            COALESCE(SUM(output_tokens), 0) AS output_tokens,
            COALESCE(SUM(total_tokens), 0) AS total_tokens,
            COALESCE(SUM(prompt_tokens), 0) AS prompt_tokens,
            COALESCE(SUM(tool_tokens), 0) AS tool_tokens,
            COALESCE(SUM(skill_tokens), 0) AS skill_tokens,
            COALESCE(SUM(mcp_tokens), 0) AS mcp_tokens,
            COALESCE(SUM(tool_calls), 0) AS tool_calls,
            COALESCE(SUM(mcp_calls), 0) AS mcp_calls,
            COALESCE(SUM(skill_calls), 0) AS skill_calls,
            COALESCE(SUM(duration_ms), 0) AS duration_ms,
            COALESCE(SUM(measured), 0) AS measured_events
          FROM telemetry_events");
        let models = query_all(&conn, "SELECT model,
            COUNT(*) AS events,
            COALESCE(SUM(input_tokens), 0) AS input_tokens,
            COALESCE(SUM(output_tokens), 0) AS output_tokens,
            COALESCE(SUM(total_tokens), 0) AS total_tokens,
            COALESCE(SUM(prompt_tokens), 0) AS prompt_tokens,
            COALESCE(SUM(tool_tokens), 0) AS tool_tokens,
            COALESCE(SUM(skill_tokens), 0) AS skill_tokens,
            COALESCE(SUM(mcp_tokens), 0) AS mcp_tokens,
            COALESCE(SUM(tool_calls), 0) AS tool_calls,
            COALESCE(SUM(mcp_calls), 0) AS mcp_calls,
            COALESCE(SUM(skill_calls), 0) AS skill_calls,
            COALESCE(SUM(duration_ms), 0) AS duration_ms
          FROM telemetry_events GROUP BY model ORDER BY total_tokens DESC");
        let daily = query_all(&conn, "SELECT day, model, COUNT(*) AS events,
            COALESCE(SUM(input_tokens), 0) AS input_tokens,
            COALESCE(SUM(output_tokens), 0) AS output_tokens,
            COALESCE(SUM(total_tokens), 0) AS total_tokens,
            COALESCE(SUM(prompt_tokens), 0) AS prompt_tokens,
            COALESCE(SUM(tool_tokens), 0) AS tool_tokens,
            COALESCE(SUM(skill_tokens), 0) AS skill_tokens,
            COALESCE(SUM(mcp_tokens), 0) AS mcp_tokens
          FROM telemetry_events GROUP BY day, model ORDER BY day DESC, model");
        let items = query_all(&conn, "SELECT kind, name, model,
            COALESCE(SUM(calls), 0) AS calls,
            COALESCE(SUM(tokens), 0) AS tokens,
            COALESCE(SUM(duration_ms), 0) AS duration_ms,
            COUNT(DISTINCT day) AS days,
            MAX(day) AS last_day,
            MAX(measured) AS measured
          FROM telemetry_items GROUP BY kind, name, model
          ORDER BY calls DESC, tokens DESC");
        let runs = query_all(&conn, "SELECT id, at, model, account, kind, name, duration_ms, tokens, source
          FROM telemetry_runs ORDER BY id DESC LIMIT 300");
        let events = query_all(&conn, "SELECT id, at, model, account, transport, duration_ms, measured,
            input_tokens, output_tokens, total_tokens, prompt_tokens, tool_tokens, skill_tokens, mcp_tokens,
            declared_tools, declared_mcps, declared_skills, tool_calls, mcp_calls, skill_calls
          FROM telemetry_events ORDER BY id DESC LIMIT 500");
        json!({
            "totals": totals,
            "models": models,
            "daily": daily,
            "items": items,
            "runs": runs,
            "events": events,
        })
    }
}

pub(crate) fn row_to_json(names: &[String], row: &rusqlite::Row<'_>) -> rusqlite::Result<Value> {
    use rusqlite::types::ValueRef;
    let mut map = serde_json::Map::new();
    for (i, name) in names.iter().enumerate() {
        let value = match row.get_ref(i)? {
            ValueRef::Null => Value::Null,
            ValueRef::Integer(n) => json!(n),
            ValueRef::Real(f) => json!(f),
            ValueRef::Text(t) => Value::String(String::from_utf8_lossy(t).into_owned()),
            ValueRef::Blob(b) => Value::Array(b.iter().map(|x| json!(x)).collect()),
        };
        map.insert(name.to_string(), value);
    }
    Ok(Value::Object(map))
}

pub(crate) fn query_one(conn: &rusqlite::Connection, sql: &str) -> Value {
    let mut stmt = match conn.prepare(sql) {
        Ok(s) => s,
        Err(_) => return Value::Null,
    };
    let names: Vec<String> = stmt.column_names().iter().map(|s| s.to_string()).collect();
    match stmt.query_row([], |row| row_to_json(&names, row)) {
        Ok(v) => v,
        Err(_) => Value::Null,
    }
}

pub(crate) fn query_all(conn: &rusqlite::Connection, sql: &str) -> Vec<Value> {
    let mut stmt = match conn.prepare(sql) {
        Ok(s) => s,
        Err(_) => return Vec::new(),
    };
    let names: Vec<String> = stmt.column_names().iter().map(|s| s.to_string()).collect();
    let rows = stmt.query_map([], |row| row_to_json(&names, row));
    match rows {
        Ok(rows) => rows.filter_map(|r| r.ok()).collect(),
        Err(_) => Vec::new(),
    }
}
