//! Tempos de requisição — port de `recordTiming`/`timings`/`resetTimings`.

use super::types::*;
use super::DashboardState;
use crate::proxy::benchmarks::RequestTimingRow;

impl DashboardState {
    pub fn record_timing(&self, timing: &RequestTimingRecord) {
        let at = timing.at.clone().unwrap_or_else(now_iso);
        let day = day_of(&at);
        let mut conn = self.conn.lock().unwrap();
        let tx = conn.transaction().unwrap();
        let _ = tx.execute(
            "INSERT INTO request_timings (
              at, day, source, model, account, transport, page_mode, ok, failure_kind, http_status,
              queue_ms, page_prep_ms, submit_ms, dispatch_ms, upstream_wait_ms, stream_ms, first_byte_ms,
              total_ms, output_tokens, tokens_per_sec
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20)",
            rusqlite::params![
                at, day, timing.source, timing.model, timing.account, timing.transport,
                timing.page_mode,
                if timing.ok { 1 } else { 0 },
                timing.failure_kind,
                timing.http_status.filter(|v| v.is_finite()).map(js_round_i64),
                ms_int(timing.queue_ms),
                ms_int(timing.page_prep_ms),
                ms_int(timing.submit_ms),
                ms_int(timing.dispatch_ms),
                ms_int(timing.upstream_wait_ms),
                ms_int(timing.stream_ms),
                ms_int(timing.first_byte_ms),
                ms_int(Some(timing.total_ms)).unwrap_or(0),
                js_round_i64(timing.output_tokens.unwrap_or(0.0)).max(0),
                timing.tokens_per_sec.filter(|v| v.is_finite())
            ],
        );
        let count: i64 = tx.query_row("SELECT COUNT(*) FROM request_timings", [], |r| r.get(0)).unwrap_or(0);
        if count > 5000 {
            let _ = tx.execute(
                "DELETE FROM request_timings
                 WHERE id NOT IN (SELECT id FROM request_timings ORDER BY id DESC LIMIT 4000)",
                [],
            );
        }
        let _ = tx.commit();
    }

    pub fn timings(&self, limit: i64) -> Vec<RequestTimingRow> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn
            .prepare(
                "SELECT id, at, day, source, model, account, transport, page_mode, ok, failure_kind, http_status,
                  queue_ms, page_prep_ms, submit_ms, dispatch_ms, upstream_wait_ms, stream_ms, first_byte_ms,
                  total_ms, output_tokens, tokens_per_sec
                 FROM request_timings ORDER BY id DESC LIMIT ?1",
            )
            .unwrap();
        let num = |v: Option<i64>| v.map(|n| n as f64);
        let rows = stmt
            .query_map(rusqlite::params![limit], |row| {
                Ok(RequestTimingRow {
                    id: row.get(0)?,
                    at: row.get(1)?,
                    day: row.get(2)?,
                    source: row.get(3)?,
                    model: row.get(4)?,
                    account: row.get(5)?,
                    transport: row.get(6)?,
                    page_mode: row.get(7)?,
                    ok: row.get(8)?,
                    failure_kind: row.get(9)?,
                    http_status: row.get(10)?,
                    queue_ms: num(row.get(11)?),
                    page_prep_ms: num(row.get(12)?),
                    submit_ms: num(row.get(13)?),
                    dispatch_ms: num(row.get(14)?),
                    upstream_wait_ms: num(row.get(15)?),
                    stream_ms: num(row.get(16)?),
                    first_byte_ms: num(row.get(17)?),
                    total_ms: row.get::<_, i64>(18)? as f64,
                    output_tokens: row.get(19)?,
                    tokens_per_sec: row.get(20)?,
                })
            })
            .unwrap();
        rows.filter_map(|r| r.ok()).collect()
    }

    pub fn reset_timings(&self) {
        let _ = self.conn.lock().unwrap().execute("DELETE FROM request_timings", []);
    }
}
