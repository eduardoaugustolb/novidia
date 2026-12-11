//! Outcomes do orquestrador e da visão — port de `backend/dashboard-state.ts`.

use super::types::*;
use super::DashboardState;
use serde_json::Value;

fn load_config(conn: &rusqlite::Connection, table: &str) -> Option<Value> {
    let sql = format!("SELECT value FROM {table} WHERE id = 1");
    let text: Result<String, _> = conn.query_row(&sql, [], |r| r.get(0));
    text.ok().and_then(|t| serde_json::from_str(&t).ok())
}

fn save_config(conn: &rusqlite::Connection, table: &str, value: &Value) {
    let sql = format!("INSERT OR REPLACE INTO {table} VALUES (1, ?1)");
    let _ = conn.execute(&sql, rusqlite::params![serde_json::to_string(value).unwrap_or_default()]);
}

fn trim_if_over(conn: &rusqlite::Connection, table: &str, keep: i64) {
    let count_sql = format!("SELECT COUNT(*) FROM {table}");
    let count: i64 = conn.query_row(&count_sql, [], |r| r.get(0)).unwrap_or(0);
    if count > 2500 {
        let sql = format!(
            "DELETE FROM {table} WHERE id NOT IN (SELECT id FROM {table} ORDER BY id DESC LIMIT {keep})"
        );
        let _ = conn.execute(&sql, []);
    }
}

impl DashboardState {
    pub fn orchestrator_config(&self) -> Option<Value> {
        load_config(&self.conn.lock().unwrap(), "orchestrator_config")
    }

    pub fn save_orchestrator_config(&self, value: &Value) {
        save_config(&self.conn.lock().unwrap(), "orchestrator_config", value);
    }

    pub fn record_orchestrator_outcome(&self, outcome: &OrchestratorOutcomeRecord) {
        let at = outcome.at.clone().unwrap_or_else(now_iso);
        let day = day_of(&at);
        let mut conn = self.conn.lock().unwrap();
        let tx = conn.transaction().unwrap();
        let _ = tx.execute(
            "INSERT INTO orchestrator_outcomes (
              at, day, model, account, transport, source, decision_reason, task_kind,
              ok, timed_out, failure_kind, ttft_ms, duration_ms, output_tokens, tokens_per_sec, failover_from
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)",
            rusqlite::params![
                at, day, outcome.model, outcome.account, outcome.transport,
                outcome.source, outcome.decision_reason, outcome.task_kind,
                if outcome.ok { 1 } else { 0 },
                if outcome.timed_out.unwrap_or(false) { 1 } else { 0 },
                outcome.failure_kind,
                outcome.ttft_ms.map(|v| js_round_i64(v).max(0)),
                js_round_i64(outcome.duration_ms).max(0),
                js_round_i64(outcome.output_tokens.unwrap_or(0.0)).max(0),
                outcome.tokens_per_sec,
                outcome.failover_from
            ],
        );
        trim_if_over(&tx, "orchestrator_outcomes", 2000);
        let _ = tx.commit();
    }

    pub fn orchestrator_outcomes(&self, limit: i64) -> Vec<OrchestratorOutcomeRow> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn
            .prepare(
                "SELECT id, at, day, model, account, transport, source, decision_reason, task_kind,
                  ok, timed_out, failure_kind, ttft_ms, duration_ms, output_tokens, tokens_per_sec, failover_from
                 FROM orchestrator_outcomes ORDER BY id DESC LIMIT ?1",
            )
            .unwrap();
        let rows = stmt
            .query_map(rusqlite::params![limit], |row| {
                Ok(OrchestratorOutcomeRow {
                    id: row.get(0)?,
                    at: row.get(1)?,
                    day: row.get(2)?,
                    model: row.get(3)?,
                    account: row.get(4)?,
                    transport: row.get(5)?,
                    source: row.get(6)?,
                    decision_reason: row.get(7)?,
                    task_kind: row.get(8)?,
                    ok: row.get(9)?,
                    timed_out: row.get(10)?,
                    failure_kind: row.get(11)?,
                    ttft_ms: row.get(12)?,
                    duration_ms: row.get(13)?,
                    output_tokens: row.get(14)?,
                    tokens_per_sec: row.get(15)?,
                    failover_from: row.get(16)?,
                })
            })
            .unwrap();
        rows.filter_map(|r| r.ok()).collect()
    }

    pub fn reset_orchestrator_outcomes(&self) {
        let _ = self.conn.lock().unwrap().execute("DELETE FROM orchestrator_outcomes", []);
    }

    pub fn vision_config(&self) -> Option<Value> {
        load_config(&self.conn.lock().unwrap(), "vision_config")
    }

    pub fn save_vision_config(&self, value: &Value) {
        save_config(&self.conn.lock().unwrap(), "vision_config", value);
    }

    pub fn record_vision_outcome(&self, outcome: &VisionOutcomeRecord) {
        let at = outcome.at.clone().unwrap_or_else(now_iso);
        let day = day_of(&at);
        let mut conn = self.conn.lock().unwrap();
        let tx = conn.transaction().unwrap();
        let _ = tx.execute(
            "INSERT INTO vision_outcomes (
              at, day, vision_model, target_model, account, transport, source, decision_reason,
              ok, timed_out, cache_hit, failure_kind, ttft_ms, duration_ms, image_bytes, output_chars, failover_from
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17)",
            rusqlite::params![
                at, day, outcome.vision_model, outcome.target_model,
                outcome.account, outcome.transport,
                outcome.source, outcome.decision_reason,
                if outcome.ok { 1 } else { 0 },
                if outcome.timed_out.unwrap_or(false) { 1 } else { 0 },
                if outcome.cache_hit.unwrap_or(false) { 1 } else { 0 },
                outcome.failure_kind,
                outcome.ttft_ms.map(|v| js_round_i64(v).max(0)),
                js_round_i64(outcome.duration_ms).max(0),
                outcome.image_bytes.map(|v| js_round_i64(v).max(0)),
                js_round_i64(outcome.output_chars.unwrap_or(0.0)).max(0),
                outcome.failover_from
            ],
        );
        trim_if_over(&tx, "vision_outcomes", 2000);
        let _ = tx.commit();
    }

    pub fn vision_outcomes(&self, limit: i64) -> Vec<VisionOutcomeRow> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn
            .prepare(
                "SELECT id, at, day, vision_model, target_model, account, transport, source, decision_reason,
                  ok, timed_out, cache_hit, failure_kind, ttft_ms, duration_ms, image_bytes, output_chars, failover_from
                 FROM vision_outcomes ORDER BY id DESC LIMIT ?1",
            )
            .unwrap();
        let rows = stmt
            .query_map(rusqlite::params![limit], |row| {
                Ok(VisionOutcomeRow {
                    id: row.get(0)?,
                    at: row.get(1)?,
                    day: row.get(2)?,
                    vision_model: row.get(3)?,
                    target_model: row.get(4)?,
                    account: row.get(5)?,
                    transport: row.get(6)?,
                    source: row.get(7)?,
                    decision_reason: row.get(8)?,
                    ok: row.get(9)?,
                    timed_out: row.get(10)?,
                    cache_hit: row.get(11)?,
                    failure_kind: row.get(12)?,
                    ttft_ms: row.get(13)?,
                    duration_ms: row.get(14)?,
                    image_bytes: row.get(15)?,
                    output_chars: row.get(16)?,
                    failover_from: row.get(17)?,
                })
            })
            .unwrap();
        rows.filter_map(|r| r.ok()).collect()
    }

    pub fn reset_vision_outcomes(&self) {
        let _ = self.conn.lock().unwrap().execute("DELETE FROM vision_outcomes", []);
    }
}
