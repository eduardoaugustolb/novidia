import type { RequestTimingRow } from "../dashboard-state";

export type BenchmarkFilter = {
  model?: string;
  transport?: string;
  account?: string;
  source?: string;
  page_mode?: string;
};

export type StageKey =
  | "queue_ms"
  | "page_prep_ms"
  | "submit_ms"
  | "dispatch_ms"
  | "upstream_wait_ms"
  | "stream_ms"
  | "first_byte_ms"
  | "total_ms";

export type StageStats = {
  key: StageKey;
  label: string;
  count: number;
  avg_ms: number | null;
  p50_ms: number | null;
  p95_ms: number | null;
  min_ms: number | null;
  max_ms: number | null;
};

export type BenchmarkGroupStats = {
  key: string;
  samples: number;
  ok: number;
  errors: number;
  success_rate: number | null;
  avg_queue_ms: number | null;
  avg_page_prep_ms: number | null;
  avg_submit_ms: number | null;
  avg_dispatch_ms: number | null;
  avg_upstream_wait_ms: number | null;
  avg_stream_ms: number | null;
  avg_first_byte_ms: number | null;
  avg_total_ms: number | null;
  p50_total_ms: number | null;
  p95_total_ms: number | null;
  avg_tokens_per_sec: number | null;
};

const STAGE_META: { key: StageKey; label: string }[] = [
  { key: "queue_ms", label: "Fila do proxy" },
  { key: "page_prep_ms", label: "Preparo / Navegação" },
  { key: "submit_ms", label: "Preenchimento e Send" },
  { key: "dispatch_ms", label: "Send → POST (hCaptcha)" },
  { key: "upstream_wait_ms", label: "Espera NVIDIA / API" },
  { key: "stream_ms", label: "Stream SSE" },
  { key: "first_byte_ms", label: "TTFT (1º evento)" },
  { key: "total_ms", label: "Duração total" },
];

function validNumbers(values: (number | null | undefined)[]): number[] {
  return values.filter((v): v is number => typeof v === "number" && Number.isFinite(v) && v >= 0);
}

function average(values: number[]): number | null {
  if (!values.length) return null;
  return Math.round(values.reduce((sum, v) => sum + v, 0) / values.length);
}

function percentile(values: number[], ratio: number): number | null {
  if (!values.length) return null;
  const sorted = [...values].sort((a, b) => a - b);
  const idx = Math.min(sorted.length - 1, Math.max(0, Math.ceil(sorted.length * ratio) - 1));
  return Math.round(sorted[idx]!);
}

function summarizeGroup(key: string, rows: RequestTimingRow[]): BenchmarkGroupStats {
  const okRows = rows.filter(r => r.ok === 1);
  const totals = validNumbers(okRows.map(r => r.total_ms));
  const tpsList = okRows
    .map(r => r.tokens_per_sec)
    .filter((v): v is number => typeof v === "number" && Number.isFinite(v) && v > 0);
  return {
    key,
    samples: rows.length,
    ok: okRows.length,
    errors: rows.length - okRows.length,
    success_rate: rows.length ? Number(((okRows.length / rows.length) * 100).toFixed(1)) : null,
    avg_queue_ms: average(validNumbers(rows.map(r => r.queue_ms))),
    avg_page_prep_ms: average(validNumbers(rows.map(r => r.page_prep_ms))),
    avg_submit_ms: average(validNumbers(rows.map(r => r.submit_ms))),
    avg_dispatch_ms: average(validNumbers(rows.map(r => r.dispatch_ms))),
    avg_upstream_wait_ms: average(validNumbers(rows.map(r => r.upstream_wait_ms))),
    avg_stream_ms: average(validNumbers(okRows.map(r => r.stream_ms))),
    avg_first_byte_ms: average(validNumbers(okRows.map(r => r.first_byte_ms))),
    avg_total_ms: average(totals.length ? totals : validNumbers(rows.map(r => r.total_ms))),
    p50_total_ms: percentile(totals, 0.5),
    p95_total_ms: percentile(totals, 0.95),
    avg_tokens_per_sec: tpsList.length
      ? Number((tpsList.reduce((sum, v) => sum + v, 0) / tpsList.length).toFixed(1))
      : null,
  };
}

function groupBy(rows: RequestTimingRow[], pick: (row: RequestTimingRow) => string): BenchmarkGroupStats[] {
  const buckets = new Map<string, RequestTimingRow[]>();
  for (const row of rows) {
    const key = pick(row);
    const list = buckets.get(key) ?? [];
    list.push(row);
    buckets.set(key, list);
  }
  return [...buckets.entries()]
    .map(([key, items]) => summarizeGroup(key, items))
    .sort((a, b) => b.samples - a.samples || a.key.localeCompare(b.key));
}

export function buildBenchmarkSnapshot(allRows: RequestTimingRow[], filter: BenchmarkFilter = {}) {
  const modelsSet = new Set<string>();
  const transportsSet = new Set<string>();
  const accountsSet = new Set<string>();
  const sourcesSet = new Set<string>();
  const pageModesSet = new Set<string>();
  for (const row of allRows) {
    modelsSet.add(row.model);
    transportsSet.add(row.transport);
    if (row.account) accountsSet.add(row.account);
    sourcesSet.add(row.source);
    if (row.page_mode) pageModesSet.add(row.page_mode);
  }

  const filtered = allRows.filter(row => {
    if (filter.model && row.model !== filter.model) return false;
    if (filter.transport && row.transport !== filter.transport) return false;
    if (filter.account && row.account !== filter.account) return false;
    if (filter.source && row.source !== filter.source) return false;
    if (filter.page_mode && row.page_mode !== filter.page_mode) return false;
    return true;
  });

  const okRows = filtered.filter(r => r.ok === 1);
  const okTotals = validNumbers(okRows.map(r => r.total_ms));
  const okTtfts = validNumbers(okRows.map(r => r.first_byte_ms));
  const okTps = okRows
    .map(r => r.tokens_per_sec)
    .filter((v): v is number => typeof v === "number" && Number.isFinite(v) && v > 0);

  const stages: StageStats[] = STAGE_META.map(({ key, label }) => {
    const sourceRows = key === "stream_ms" || key === "first_byte_ms" || key === "total_ms"
      ? (okRows.length ? okRows : filtered)
      : filtered;
    const vals = validNumbers(sourceRows.map(row => row[key]));
    return {
      key,
      label,
      count: vals.length,
      avg_ms: average(vals),
      p50_ms: percentile(vals, 0.5),
      p95_ms: percentile(vals, 0.95),
      min_ms: vals.length ? Math.min(...vals) : null,
      max_ms: vals.length ? Math.max(...vals) : null,
    };
  });

  const recent = filtered.slice(0, 120).map(row => ({
    id: row.id,
    at: row.at,
    source: row.source,
    model: row.model,
    account: row.account,
    transport: row.transport,
    page_mode: row.page_mode,
    ok: row.ok === 1,
    failure_kind: row.failure_kind,
    http_status: row.http_status,
    queue_ms: row.queue_ms,
    page_prep_ms: row.page_prep_ms,
    submit_ms: row.submit_ms,
    dispatch_ms: row.dispatch_ms,
    upstream_wait_ms: row.upstream_wait_ms,
    stream_ms: row.stream_ms,
    first_byte_ms: row.first_byte_ms,
    total_ms: row.total_ms,
    output_tokens: row.output_tokens,
    tokens_per_sec: row.tokens_per_sec,
  }));

  return {
    summary: {
      samples: filtered.length,
      ok_count: okRows.length,
      error_count: filtered.length - okRows.length,
      success_rate: filtered.length ? Number(((okRows.length / filtered.length) * 100).toFixed(1)) : null,
      avg_total_ms: average(okTotals),
      p50_total_ms: percentile(okTotals, 0.5),
      p95_total_ms: percentile(okTotals, 0.95),
      avg_ttft_ms: average(okTtfts),
      avg_tokens_per_sec: okTps.length
        ? Number((okTps.reduce((sum, v) => sum + v, 0) / okTps.length).toFixed(1))
        : null,
    },
    stages,
    by_page_mode: groupBy(filtered, row => row.page_mode ?? (row.transport === "nvidia-api" ? "api" : "desconhecido")),
    by_transport: groupBy(filtered, row => row.transport),
    by_model: groupBy(filtered, row => row.model),
    by_account: groupBy(filtered, row => row.account ?? "—"),
    recent,
    filters: {
      models: [...modelsSet].sort(),
      transports: [...transportsSet].sort(),
      accounts: [...accountsSet].sort(),
      sources: [...sourcesSet].sort(),
      page_modes: [...pageModesSet].sort(),
    },
  };
}
