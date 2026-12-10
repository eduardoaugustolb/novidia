import { Database } from "bun:sqlite";
import { basename, resolve } from "node:path";
import type { NamedItem, TelemetryEvent, TelemetryRun } from "./telemetry";

export type DashboardSettings = Record<string, string | number | boolean>;

export type ProjectRecord = {
  id: string;
  name: string;
  path: string;
  last_opened_at: string;
  created_at: string;
};

export type OrchestratorOutcomeRecord = {
  at?: string;
  model: string;
  account?: string;
  transport?: string;
  source: "orchestrator" | "benchmark" | "direct";
  decision_reason?: string;
  task_kind?: string | null;
  ok: boolean;
  timed_out?: boolean;
  failure_kind?: string;
  ttft_ms?: number;
  duration_ms: number;
  output_tokens?: number;
  tokens_per_sec?: number;
  failover_from?: string;
};

export type OrchestratorOutcomeRow = {
  id: number;
  at: string;
  day: string;
  model: string;
  account: string | null;
  transport: string | null;
  source: "orchestrator" | "benchmark" | "direct";
  decision_reason: string | null;
  task_kind: string | null;
  ok: number;
  timed_out: number;
  failure_kind: string | null;
  ttft_ms: number | null;
  duration_ms: number;
  output_tokens: number;
  tokens_per_sec: number | null;
  failover_from: string | null;
};

export type VisionOutcomeRecord = {
  at?: string;
  vision_model: string;
  target_model?: string;
  account?: string;
  transport?: string;
  source: "bridge" | "benchmark";
  decision_reason?: string;
  ok: boolean;
  timed_out?: boolean;
  cache_hit?: boolean;
  failure_kind?: string;
  ttft_ms?: number;
  duration_ms: number;
  image_bytes?: number;
  output_chars?: number;
  failover_from?: string;
};

export type VisionOutcomeRow = {
  id: number;
  at: string;
  day: string;
  vision_model: string;
  target_model: string | null;
  account: string | null;
  transport: string | null;
  source: "bridge" | "benchmark";
  decision_reason: string | null;
  ok: number;
  timed_out: number;
  cache_hit: number;
  failure_kind: string | null;
  ttft_ms: number | null;
  duration_ms: number;
  image_bytes: number | null;
  output_chars: number;
  failover_from: string | null;
};

export type RequestTimingRecord = {
  at?: string;
  source: "orchestrator" | "benchmark" | "direct";
  model: string;
  account?: string | null;
  transport: "nvidia-api" | "playground";
  page_mode?: string | null;
  ok: boolean;
  failure_kind?: string | null;
  http_status?: number | null;
  queue_ms?: number | null;
  page_prep_ms?: number | null;
  submit_ms?: number | null;
  dispatch_ms?: number | null;
  upstream_wait_ms?: number | null;
  stream_ms?: number | null;
  first_byte_ms?: number | null;
  total_ms: number;
  output_tokens?: number;
  tokens_per_sec?: number | null;
};

export type RequestTimingRow = {
  id: number;
  at: string;
  day: string;
  source: "orchestrator" | "benchmark" | "direct";
  model: string;
  account: string | null;
  transport: string;
  page_mode: string | null;
  ok: number;
  failure_kind: string | null;
  http_status: number | null;
  queue_ms: number | null;
  page_prep_ms: number | null;
  submit_ms: number | null;
  dispatch_ms: number | null;
  upstream_wait_ms: number | null;
  stream_ms: number | null;
  first_byte_ms: number | null;
  total_ms: number;
  output_tokens: number;
  tokens_per_sec: number | null;
};

function readSettings(db: Database): DashboardSettings {
  const row = db.query<{ value: string }, []>("SELECT value FROM proxy_settings WHERE id = 1").get();
  return row ? JSON.parse(row.value) : {};
}

export async function loadDashboardSettings(path: string): Promise<DashboardSettings> {
  if (!await Bun.file(path).exists()) return {};
  const db = new Database(path, { readonly: true });
  try {
    db.exec("PRAGMA busy_timeout = 3000");
    const exists = db.query("SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'proxy_settings'").get();
    return exists ? readSettings(db) : {};
  } finally {
    db.close();
  }
}

export function openDashboardState(path: string) {
  const db = new Database(path, { create: true });
  db.exec("PRAGMA busy_timeout = 3000");
  db.exec(`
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
  `);
  const outcomeColumns = db.query<{ name: string }, []>("PRAGMA table_info(orchestrator_outcomes)").all();
  if (!outcomeColumns.some(col => col.name === "task_kind")) {
    db.exec("ALTER TABLE orchestrator_outcomes ADD COLUMN task_kind TEXT");
  }
  const record = db.prepare(`
    INSERT INTO usage_by_account VALUES (?, ?, ?, 1, ?, ?, ?)
    ON CONFLICT(day, model, account) DO UPDATE SET calls = calls + 1,
      tokens = tokens + excluded.tokens, measured = measured + excluded.measured,
      longest = MAX(longest, excluded.longest)
  `);
  const insertEvent = db.prepare(`
    INSERT INTO telemetry_events (
      at, day, model, account, transport, duration_ms, measured,
      input_tokens, output_tokens, total_tokens, prompt_tokens, tool_tokens, skill_tokens, mcp_tokens,
      declared_tools, declared_mcps, declared_skills, tool_calls, mcp_calls, skill_calls
    ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
  `);
  const upsertItem = db.prepare(`
    INSERT INTO telemetry_items (day, model, kind, name, calls, tokens, duration_ms, measured)
    VALUES (?, ?, ?, ?, ?, ?, ?, ?)
    ON CONFLICT(day, model, kind, name) DO UPDATE SET calls = calls + excluded.calls,
      tokens = tokens + excluded.tokens, duration_ms = duration_ms + excluded.duration_ms,
      measured = MAX(measured, excluded.measured)
  `);
  const insertRun = db.prepare(`
    INSERT INTO telemetry_runs (at, model, account, kind, name, duration_ms, tokens, source)
    VALUES (?, ?, ?, ?, ?, ?, ?, ?)
  `);
  const insertOrchestratorOutcome = db.prepare(`
    INSERT INTO orchestrator_outcomes (
      at, day, model, account, transport, source, decision_reason, task_kind,
      ok, timed_out, failure_kind, ttft_ms, duration_ms, output_tokens, tokens_per_sec, failover_from
    ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
  `);
  const insertVisionOutcome = db.prepare(`
    INSERT INTO vision_outcomes (
      at, day, vision_model, target_model, account, transport, source, decision_reason,
      ok, timed_out, cache_hit, failure_kind, ttft_ms, duration_ms, image_bytes, output_chars, failover_from
    ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
  `);
  const insertTiming = db.prepare(`
    INSERT INTO request_timings (
      at, day, source, model, account, transport, page_mode, ok, failure_kind, http_status,
      queue_ms, page_prep_ms, submit_ms, dispatch_ms, upstream_wait_ms, stream_ms, first_byte_ms,
      total_ms, output_tokens, tokens_per_sec
    ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
  `);
  const msInt = (value: number | null | undefined) =>
    typeof value === "number" && Number.isFinite(value) ? Math.max(0, Math.round(value)) : null;
  return {
    settings(): DashboardSettings {
      return readSettings(db);
    },
    saveSettings(value: DashboardSettings) {
      db.run("INSERT OR REPLACE INTO proxy_settings VALUES (1, ?)", [JSON.stringify(value)]);
    },
    record(model: string, account: string, tokens: number | undefined, elapsed: number) {
      record.run(new Date().toISOString().slice(0, 10), model, account, tokens ?? 0, tokens === undefined ? 0 : 1, elapsed);
    },
    usage() {
      return db.query(`
        SELECT day, model, NULL AS account, calls, tokens, measured, longest FROM usage
        UNION ALL SELECT day, model, account, calls, tokens, measured, longest FROM usage_by_account
        ORDER BY day, model, account
      `).all();
    },
    mascots() {
      return db.query("SELECT * FROM mascots").all();
    },
    mascot(id: string, name: string, shape: string, color: string) {
      db.run("INSERT OR REPLACE INTO mascots VALUES (?, ?, ?, ?)", [id, name, shape, color]);
    },
    rename(from: string, to: string) {
      if (from === to) return;
      db.transaction(() => {
        db.run("DELETE FROM mascots WHERE id = ?", [to]);
        db.run("UPDATE mascots SET id = ? WHERE id = ?", [to, from]);
        db.run(`
          INSERT INTO usage_by_account SELECT day, model, ?, calls, tokens, measured, longest FROM usage_by_account
          WHERE account = ?
          ON CONFLICT(day, model, account) DO UPDATE SET calls = calls + excluded.calls,
            tokens = tokens + excluded.tokens, measured = excluded.measured, longest = MAX(longest, excluded.longest)
        `, [to, from]);
        db.run("DELETE FROM usage_by_account WHERE account = ?", [from]);
      })();
    },
    remove(id: string) {
      db.run("DELETE FROM mascots WHERE id = ?", [id]);
    },
    /** Grava um evento de requisição e distribui os tokens entre as categorias. */
    recordTelemetry(event: TelemetryEvent, items: (NamedItem & { calls?: number })[]) {
      const at = event.at ?? new Date().toISOString();
      const day = at.slice(0, 10);
      db.transaction(() => {
        insertEvent.run(
          at, day, event.model, event.account, event.transport, Math.max(0, Math.round(event.duration_ms)),
          event.measured ? 1 : 0,
          event.input_tokens, event.output_tokens, event.total_tokens,
          event.prompt_tokens, event.tool_tokens, event.skill_tokens, event.mcp_tokens,
          event.declared_tools, event.declared_mcps, event.declared_skills,
          event.tool_calls, event.mcp_calls, event.skill_calls,
        );
        for (const item of items) {
          upsertItem.run(day, event.model, item.kind, item.name, item.calls ?? 1, item.tokens ?? 0, 0, event.measured ? 1 : 0);
        }
      })();
    },
    /** Grava a execução de um item (tool, mcp ou skill) com tempo e tokens. */
    recordRun(run: TelemetryRun) {
      const at = run.at ?? new Date().toISOString();
      const day = at.slice(0, 10);
      db.transaction(() => {
        insertRun.run(at, run.model, run.account ?? null, run.kind, run.name, Math.max(0, Math.round(run.duration_ms)),
          Math.max(0, Math.round(run.tokens)), run.source);
        upsertItem.run(day, run.model, run.kind, run.name, run.calls ?? 1, Math.max(0, Math.round(run.tokens)),
          Math.max(0, Math.round(run.duration_ms)), 0);
      })();
    },
    /** Agregações consumidas pelo dashboard. */
    telemetry() {
      const totals = db.query(`
        SELECT COUNT(*) AS events,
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
        FROM telemetry_events
      `).get();
      const models = db.query(`
        SELECT model,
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
        FROM telemetry_events GROUP BY model ORDER BY total_tokens DESC
      `).all();
      const daily = db.query(`
        SELECT day, model, COUNT(*) AS events,
          COALESCE(SUM(input_tokens), 0) AS input_tokens,
          COALESCE(SUM(output_tokens), 0) AS output_tokens,
          COALESCE(SUM(total_tokens), 0) AS total_tokens,
          COALESCE(SUM(prompt_tokens), 0) AS prompt_tokens,
          COALESCE(SUM(tool_tokens), 0) AS tool_tokens,
          COALESCE(SUM(skill_tokens), 0) AS skill_tokens,
          COALESCE(SUM(mcp_tokens), 0) AS mcp_tokens
        FROM telemetry_events GROUP BY day, model ORDER BY day DESC, model
      `).all();
      const items = db.query(`
        SELECT kind, name, model,
          COALESCE(SUM(calls), 0) AS calls,
          COALESCE(SUM(tokens), 0) AS tokens,
          COALESCE(SUM(duration_ms), 0) AS duration_ms,
          COUNT(DISTINCT day) AS days,
          MAX(day) AS last_day,
          MAX(measured) AS measured
        FROM telemetry_items GROUP BY kind, name, model
        ORDER BY calls DESC, tokens DESC
      `).all();
      const runs = db.query(`
        SELECT id, at, model, account, kind, name, duration_ms, tokens, source
        FROM telemetry_runs ORDER BY id DESC LIMIT 300
      `).all();
      const events = db.query(`
        SELECT id, at, model, account, transport, duration_ms, measured,
          input_tokens, output_tokens, total_tokens, prompt_tokens, tool_tokens, skill_tokens, mcp_tokens,
          declared_tools, declared_mcps, declared_skills, tool_calls, mcp_calls, skill_calls
        FROM telemetry_events ORDER BY id DESC LIMIT 500
      `).all();
      return { totals, models, daily, items, runs, events };
    },
    orchestratorConfig(): Record<string, unknown> | null {
      const row = db.query<{ value: string }, []>("SELECT value FROM orchestrator_config WHERE id = 1").get();
      return row ? JSON.parse(row.value) : null;
    },
    saveOrchestratorConfig(value: Record<string, unknown>) {
      db.run("INSERT OR REPLACE INTO orchestrator_config VALUES (1, ?)", [JSON.stringify(value)]);
    },
    recordOrchestratorOutcome(outcome: OrchestratorOutcomeRecord) {
      const at = outcome.at ?? new Date().toISOString();
      const day = at.slice(0, 10);
      db.transaction(() => {
        insertOrchestratorOutcome.run(
          at, day, outcome.model, outcome.account ?? null, outcome.transport ?? null,
          outcome.source, outcome.decision_reason ?? null, outcome.task_kind ?? null,
          outcome.ok ? 1 : 0, outcome.timed_out ? 1 : 0, outcome.failure_kind ?? null,
          outcome.ttft_ms === undefined ? null : Math.max(0, Math.round(outcome.ttft_ms)),
          Math.max(0, Math.round(outcome.duration_ms)),
          Math.max(0, Math.round(outcome.output_tokens ?? 0)),
          outcome.tokens_per_sec ?? null,
          outcome.failover_from ?? null,
        );
        const count = db.query<{ total: number }, []>("SELECT COUNT(*) AS total FROM orchestrator_outcomes").get()?.total ?? 0;
        if (count > 2500) {
          db.run(`
            DELETE FROM orchestrator_outcomes
            WHERE id NOT IN (SELECT id FROM orchestrator_outcomes ORDER BY id DESC LIMIT 2000)
          `);
        }
      })();
    },
    orchestratorOutcomes(limit = 300): OrchestratorOutcomeRow[] {
      return db.query<OrchestratorOutcomeRow, [number]>(`
        SELECT id, at, day, model, account, transport, source, decision_reason, task_kind,
          ok, timed_out, failure_kind, ttft_ms, duration_ms, output_tokens, tokens_per_sec, failover_from
        FROM orchestrator_outcomes ORDER BY id DESC LIMIT ?
      `).all(limit);
    },
    resetOrchestratorOutcomes() {
      db.run("DELETE FROM orchestrator_outcomes");
    },
    visionConfig(): Record<string, unknown> | null {
      const row = db.query<{ value: string }, []>("SELECT value FROM vision_config WHERE id = 1").get();
      return row ? JSON.parse(row.value) : null;
    },
    saveVisionConfig(value: Record<string, unknown>) {
      db.run("INSERT OR REPLACE INTO vision_config VALUES (1, ?)", [JSON.stringify(value)]);
    },
    recordVisionOutcome(outcome: VisionOutcomeRecord) {
      const at = outcome.at ?? new Date().toISOString();
      const day = at.slice(0, 10);
      db.transaction(() => {
        insertVisionOutcome.run(
          at, day, outcome.vision_model, outcome.target_model ?? null,
          outcome.account ?? null, outcome.transport ?? null,
          outcome.source, outcome.decision_reason ?? null,
          outcome.ok ? 1 : 0, outcome.timed_out ? 1 : 0, outcome.cache_hit ? 1 : 0,
          outcome.failure_kind ?? null,
          outcome.ttft_ms === undefined ? null : Math.max(0, Math.round(outcome.ttft_ms)),
          Math.max(0, Math.round(outcome.duration_ms)),
          outcome.image_bytes === undefined ? null : Math.max(0, Math.round(outcome.image_bytes)),
          Math.max(0, Math.round(outcome.output_chars ?? 0)),
          outcome.failover_from ?? null,
        );
        const count = db.query<{ total: number }, []>("SELECT COUNT(*) AS total FROM vision_outcomes").get()?.total ?? 0;
        if (count > 2500) {
          db.run(`
            DELETE FROM vision_outcomes
            WHERE id NOT IN (SELECT id FROM vision_outcomes ORDER BY id DESC LIMIT 2000)
          `);
        }
      })();
    },
    visionOutcomes(limit = 300): VisionOutcomeRow[] {
      return db.query<VisionOutcomeRow, [number]>(`
        SELECT id, at, day, vision_model, target_model, account, transport, source, decision_reason,
          ok, timed_out, cache_hit, failure_kind, ttft_ms, duration_ms, image_bytes, output_chars, failover_from
        FROM vision_outcomes ORDER BY id DESC LIMIT ?
      `).all(limit);
    },
    resetVisionOutcomes() {
      db.run("DELETE FROM vision_outcomes");
    },
    recordTiming(timing: RequestTimingRecord) {
      const at = timing.at ?? new Date().toISOString();
      const day = at.slice(0, 10);
      db.transaction(() => {
        insertTiming.run(
          at, day, timing.source, timing.model, timing.account ?? null, timing.transport,
          timing.page_mode ?? null, timing.ok ? 1 : 0, timing.failure_kind ?? null,
          typeof timing.http_status === "number" && Number.isFinite(timing.http_status) ? Math.round(timing.http_status) : null,
          msInt(timing.queue_ms), msInt(timing.page_prep_ms), msInt(timing.submit_ms),
          msInt(timing.dispatch_ms), msInt(timing.upstream_wait_ms), msInt(timing.stream_ms),
          msInt(timing.first_byte_ms), msInt(timing.total_ms) ?? 0,
          Math.max(0, Math.round(timing.output_tokens ?? 0)),
          typeof timing.tokens_per_sec === "number" && Number.isFinite(timing.tokens_per_sec) ? timing.tokens_per_sec : null,
        );
        const count = db.query<{ total: number }, []>("SELECT COUNT(*) AS total FROM request_timings").get()?.total ?? 0;
        if (count > 5000) {
          db.run(`
            DELETE FROM request_timings
            WHERE id NOT IN (SELECT id FROM request_timings ORDER BY id DESC LIMIT 4000)
          `);
        }
      })();
    },
    timings(limit = 500): RequestTimingRow[] {
      return db.query<RequestTimingRow, [number]>(`
        SELECT id, at, day, source, model, account, transport, page_mode, ok, failure_kind, http_status,
          queue_ms, page_prep_ms, submit_ms, dispatch_ms, upstream_wait_ms, stream_ms, first_byte_ms,
          total_ms, output_tokens, tokens_per_sec
        FROM request_timings ORDER BY id DESC LIMIT ?
      `).all(limit);
    },
    resetTimings() {
      db.run("DELETE FROM request_timings");
    },
    listProjects(): ProjectRecord[] {
      return db.query<ProjectRecord, []>(`
        SELECT id, name, path, last_opened_at, created_at
        FROM projects ORDER BY last_opened_at DESC, created_at DESC
      `).all();
    },
    upsertProject(input: { name?: string; path: string }): ProjectRecord {
      const rawPath = typeof input.path === "string" ? input.path.trim() : "";
      if (!rawPath) throw new Error("Caminho do projeto obrigatório.");
      const normalizedPath = resolve(rawPath);
      const nowIso = new Date().toISOString();
      const existing = db.query<ProjectRecord, [string]>(
        "SELECT id, name, path, last_opened_at, created_at FROM projects WHERE path = ?",
      ).get(normalizedPath);
      if (existing) {
        const nextName = input.name?.trim() || existing.name;
        db.run("UPDATE projects SET name = ?, last_opened_at = ? WHERE id = ?", [nextName, nowIso, existing.id]);
        return { ...existing, name: nextName, last_opened_at: nowIso };
      }
      const id = crypto.randomUUID();
      const name = input.name?.trim() || basename(normalizedPath) || normalizedPath;
      db.run(
        "INSERT INTO projects (id, name, path, last_opened_at, created_at) VALUES (?, ?, ?, ?, ?)",
        [id, name, normalizedPath, nowIso, nowIso],
      );
      return { id, name, path: normalizedPath, last_opened_at: nowIso, created_at: nowIso };
    },
    removeProject(id: string): boolean {
      const res = db.run("DELETE FROM projects WHERE id = ?", [id]);
      return res.changes > 0;
    },
    touchProject(id: string): ProjectRecord | null {
      const existing = db.query<ProjectRecord, [string]>(
        "SELECT id, name, path, last_opened_at, created_at FROM projects WHERE id = ?",
      ).get(id);
      if (!existing) return null;
      const nowIso = new Date().toISOString();
      db.run("UPDATE projects SET last_opened_at = ? WHERE id = ?", [nowIso, id]);
      return { ...existing, last_opened_at: nowIso };
    },
    close: () => db.close(),
  };
}
