import type { openDashboardState, OrchestratorOutcomeRecord, OrchestratorOutcomeRow } from "../dashboard-state";
import { adapters, allModels, type Model } from "../models";
import type { Failure } from "./failures";

export type OrchestratorStrategy = "balanced" | "fastest" | "reliable";

export type OrchestratorConfig = {
  models: Model[];
  responseTimeoutMs: number;
  stallTimeoutMs: number;
  maxFailovers: number;
  benchStaleMs: number;
  exploreEvery: number;
  strategy: OrchestratorStrategy;
  circuitBreakerFailures: number;
  circuitBreakerCooldownMs: number;
};

export type OrchestratorDecisionReason =
  | OrchestratorStrategy
  | "benchmark"
  | "recovery"
  | "failover"
  | "fallback_open";

export type OrchestratorCandidate = {
  model: Model;
  reason: OrchestratorDecisionReason;
  score: number;
  circuit: "closed" | "open" | "half-open";
};

export type OrchestratorPlan = {
  primary: Model;
  reason: OrchestratorDecisionReason;
  candidates: OrchestratorCandidate[];
};

export type ModelSnapshot = {
  model: Model;
  enabled: boolean;
  available: boolean;
  has_slot: boolean;
  leader: boolean;
  circuit: "closed" | "open" | "half-open";
  cooldown_remaining_ms: number;
  score: number;
  reliability_score: number;
  speed_score: number;
  success_rate: number | null;
  samples: number;
  successes: number;
  failures: number;
  timeouts: number;
  consecutive_failures: number;
  ttft_ewma_ms: number | null;
  ttft_p50_ms: number | null;
  ttft_p95_ms: number | null;
  duration_ewma_ms: number | null;
  tokens_per_sec_ewma: number | null;
  last_measured_at: string | null;
  needs_bench: boolean;
  bench_reason: "cold" | "stale" | "recovery" | null;
  failure_breakdown: Record<string, number>;
};

export type OrchestratorRecentEntry = {
  id: number;
  at: string;
  model: string;
  account: string | null;
  transport: string | null;
  source: "orchestrator" | "benchmark" | "direct";
  decision_reason: string | null;
  ok: boolean;
  timed_out: boolean;
  failure_kind: string | null;
  ttft_ms: number | null;
  duration_ms: number;
  output_tokens: number;
  tokens_per_sec: number | null;
  failover_from: string | null;
};

export type OrchestratorHistoryPoint = {
  at: string;
  model: string;
  ok: boolean;
  timed_out: boolean;
  ttft_ms: number | null;
  duration_ms: number;
  tokens_per_sec: number | null;
  source: string;
};

export type OrchestratorSnapshot = {
  config: OrchestratorConfig;
  benchmark_running: boolean;
  summary: {
    leader: Model | null;
    enabled_count: number;
    available_count: number;
    total_requests: number;
    resolved_requests: number;
    failover_saves: number;
    effective_accuracy_pct: number | null;
    avg_ttft_ms: number | null;
    total_outcomes: number;
    total_timeouts: number;
    total_failures: number;
  };
  models: ModelSnapshot[];
  recent: OrchestratorRecentEntry[];
  history: OrchestratorHistoryPoint[];
};

const WINDOW_SIZE = 40;
const EWMA_ALPHA = 0.35;
const STRATEGIES: readonly OrchestratorStrategy[] = ["balanced", "fastest", "reliable"];

export const defaultOrchestratorConfig = (): OrchestratorConfig => ({
  models: [...allModels],
  // O Playground costuma segurar o POST na fila da NVIDIA por ~60 s antes do
  // primeiro evento. Uma janela de 60 s cortava a geração exatamente quando ela
  // começaria; 120 s deixa margem para a admissão e para o prefill de prompts
  // grandes (ferramentas + histórico).
  responseTimeoutMs: 120_000,
  stallTimeoutMs: 120_000,
  maxFailovers: allModels.length,
  benchStaleMs: 300_000,
  exploreEvery: 6,
  strategy: "balanced",
  circuitBreakerFailures: 3,
  circuitBreakerCooldownMs: 60_000,
});

function clampInt(value: unknown, label: string, min: number, max: number): number {
  if (typeof value !== "number" || !Number.isSafeInteger(value) || value < min || value > max) {
    throw new Error(`${label} deve ser um inteiro entre ${min} e ${max}.`);
  }
  return value;
}

export function validateOrchestratorConfig(
  patch: unknown,
  current: OrchestratorConfig = defaultOrchestratorConfig(),
): OrchestratorConfig {
  if (!patch || typeof patch !== "object" || Array.isArray(patch)) {
    throw new Error("Configuração do orquestrador inválida.");
  }
  const input = patch as Record<string, unknown>;
  const next: OrchestratorConfig = { ...current, models: [...current.models] };

  if (Object.hasOwn(input, "models")) {
    if (!Array.isArray(input.models)) throw new Error("A lista de modelos deve ser um array.");
    const unique: Model[] = [];
    for (const item of input.models) {
      if (typeof item !== "string" || !Object.hasOwn(adapters, item)) {
        throw new Error(`Modelo desconhecido no orquestrador: ${String(item)}.`);
      }
      if (!unique.includes(item as Model)) unique.push(item as Model);
    }
    if (!unique.length) throw new Error("Selecione pelo menos um modelo para o orquestrador.");
    next.models = unique;
  }
  if (Object.hasOwn(input, "responseTimeoutMs")) {
    next.responseTimeoutMs = clampInt(input.responseTimeoutMs, "Janela de resposta (ms)", 200, 300_000);
  }
  if (Object.hasOwn(input, "stallTimeoutMs")) {
    next.stallTimeoutMs = clampInt(input.stallTimeoutMs, "Prazo entre chunks (ms)", 200, 300_000);
  }
  if (Object.hasOwn(input, "maxFailovers")) {
    next.maxFailovers = clampInt(input.maxFailovers, "Máximo de tentativas por pedido", 1, 10);
  }
  if (Object.hasOwn(input, "benchStaleMs")) {
    next.benchStaleMs = clampInt(input.benchStaleMs, "Validade do benchmark (ms)", 0, 3_600_000);
  }
  if (Object.hasOwn(input, "exploreEvery")) {
    next.exploreEvery = clampInt(input.exploreEvery, "Intervalo de sonda", 0, 100);
  }
  if (Object.hasOwn(input, "strategy")) {
    if (typeof input.strategy !== "string" || !STRATEGIES.includes(input.strategy as OrchestratorStrategy)) {
      throw new Error("Estratégia inválida. Escolha balanced, fastest ou reliable.");
    }
    next.strategy = input.strategy as OrchestratorStrategy;
  }
  if (Object.hasOwn(input, "circuitBreakerFailures")) {
    next.circuitBreakerFailures = clampInt(input.circuitBreakerFailures, "Falhas para abrir circuito", 1, 20);
  }
  if (Object.hasOwn(input, "circuitBreakerCooldownMs")) {
    next.circuitBreakerCooldownMs = clampInt(input.circuitBreakerCooldownMs, "Cooldown do circuito (ms)", 500, 600_000);
  }
  return next;
}

type WindowSample = {
  atMs: number;
  ok: boolean;
  timedOut: boolean;
  ttftMs?: number;
  durationMs: number;
  tokensPerSec?: number;
  failureKind?: string;
};

type ModelStats = {
  window: WindowSample[];
  samples: number;
  successes: number;
  failures: number;
  timeouts: number;
  consecutiveFailures: number;
  cooldownUntil: number;
  circuitOpenedOnce: boolean;
  ttftEwmaMs?: number;
  durationEwmaMs?: number;
  tokensPerSecEwma?: number;
  lastMeasuredAt?: number;
  failureBreakdown: Record<string, number>;
};

function emptyStats(): ModelStats {
  return {
    window: [],
    samples: 0,
    successes: 0,
    failures: 0,
    timeouts: 0,
    consecutiveFailures: 0,
    cooldownUntil: 0,
    circuitOpenedOnce: false,
    failureBreakdown: {},
  };
}

function percentile(values: number[], ratio: number): number | null {
  if (!values.length) return null;
  const sorted = [...values].sort((a, b) => a - b);
  const index = Math.min(sorted.length - 1, Math.max(0, Math.ceil(sorted.length * ratio) - 1));
  return Math.round(sorted[index]);
}

function ewma(previous: number | undefined, value: number): number {
  return previous === undefined ? value : previous * (1 - EWMA_ALPHA) + value * EWMA_ALPHA;
}

export type OrchestratorInput = OrchestratorOutcomeRecord & {
  model: Model;
  failure_kind?: Failure | string;
};

export function createOrchestrator(options: {
  state?: ReturnType<typeof openDashboardState>;
  initialConfig?: Partial<OrchestratorConfig>;
  now?: () => number;
} = {}) {
  const nowFn = options.now ?? (() => Date.now());
  const state = options.state;

  let config = defaultOrchestratorConfig();
  if (options.initialConfig) {
    config = validateOrchestratorConfig(options.initialConfig, config);
  }
  const savedConfig = state?.orchestratorConfig();
  if (savedConfig) {
    try {
      config = validateOrchestratorConfig(savedConfig, config);
    } catch {
      // Mantém a configuração padrão se houver valor legado inválido.
    }
  }

  const statsByModel = new Map<Model, ModelStats>(allModels.map(model => [model, emptyStats()]));
  let recent: OrchestratorRecentEntry[] = [];
  let sequence = 0;
  let totalRequests = 0;
  let resolvedRequests = 0;
  let failoverSaves = 0;
  let requestsSinceLastProbe = 0;
  let coldCursor = 0;

  const statsFor = (model: Model): ModelStats => {
    let entry = statsByModel.get(model);
    if (!entry) {
      entry = emptyStats();
      statsByModel.set(model, entry);
    }
    return entry;
  };

  const applySample = (
    model: Model,
    atMs: number,
    entry: {
      ok: boolean;
      timedOut: boolean;
      failureKind?: string;
      ttftMs?: number;
      durationMs: number;
      tokensPerSec?: number;
      wasHalfOpen?: boolean;
    },
  ) => {
    const stats = statsFor(model);
    stats.samples++;
    stats.lastMeasuredAt = Math.max(stats.lastMeasuredAt ?? 0, atMs);

    const sample: WindowSample = {
      atMs,
      ok: entry.ok,
      timedOut: entry.timedOut,
      ttftMs: entry.ttftMs,
      durationMs: entry.durationMs,
      tokensPerSec: entry.tokensPerSec,
      failureKind: entry.failureKind,
    };
    stats.window.push(sample);
    if (stats.window.length > WINDOW_SIZE) stats.window.shift();

    if (entry.ok) {
      stats.successes++;
      stats.consecutiveFailures = 0;
      stats.cooldownUntil = 0;
      stats.circuitOpenedOnce = false;
      if (entry.ttftMs !== undefined && Number.isFinite(entry.ttftMs)) {
        stats.ttftEwmaMs = ewma(stats.ttftEwmaMs, Math.max(1, entry.ttftMs));
      }
      if (Number.isFinite(entry.durationMs)) {
        stats.durationEwmaMs = ewma(stats.durationEwmaMs, Math.max(1, entry.durationMs));
      }
      if (entry.tokensPerSec !== undefined && Number.isFinite(entry.tokensPerSec) && entry.tokensPerSec > 0) {
        stats.tokensPerSecEwma = ewma(stats.tokensPerSecEwma, entry.tokensPerSec);
      }
    } else {
      stats.failures++;
      if (entry.timedOut) stats.timeouts++;
      const kind = entry.failureKind || (entry.timedOut ? "stall" : "server");
      stats.failureBreakdown[kind] = (stats.failureBreakdown[kind] ?? 0) + 1;
      stats.consecutiveFailures++;
      if (entry.wasHalfOpen || stats.consecutiveFailures >= config.circuitBreakerFailures) {
        stats.cooldownUntil = atMs + config.circuitBreakerCooldownMs;
        stats.circuitOpenedOnce = true;
      }
    }
  };

  const hydrateFromRows = (rows: OrchestratorOutcomeRow[]) => {
    const ascending = [...rows].reverse();
    for (const row of ascending) {
      if (!Object.hasOwn(adapters, row.model)) continue;
      const model = row.model as Model;
      const atMs = Date.parse(row.at) || nowFn();
      const wasHalfOpen = circuitState(model, atMs) === "half-open";
      applySample(model, atMs, {
        ok: row.ok === 1,
        timedOut: row.timed_out === 1,
        failureKind: row.failure_kind ?? undefined,
        ttftMs: row.ttft_ms ?? undefined,
        durationMs: row.duration_ms,
        tokensPerSec: row.tokens_per_sec ?? undefined,
        wasHalfOpen,
      });
    }
    recent = rows.slice(0, 100).map(row => ({
      id: row.id,
      at: row.at,
      model: row.model,
      account: row.account,
      transport: row.transport,
      source: row.source,
      decision_reason: row.decision_reason,
      ok: row.ok === 1,
      timed_out: row.timed_out === 1,
      failure_kind: row.failure_kind,
      ttft_ms: row.ttft_ms,
      duration_ms: row.duration_ms,
      output_tokens: row.output_tokens,
      tokens_per_sec: row.tokens_per_sec,
      failover_from: row.failover_from,
    }));
    sequence = rows[0]?.id ?? 0;
  };

  if (state) {
    hydrateFromRows(state.orchestratorOutcomes(300));
  }

  function circuitState(model: Model, now = nowFn()): "closed" | "open" | "half-open" {
    const stats = statsFor(model);
    if (!stats.circuitOpenedOnce) return "closed";
    return now < stats.cooldownUntil ? "open" : "half-open";
  }

  function benchInfo(model: Model, now = nowFn()): {
    needsBench: boolean;
    reason: "cold" | "stale" | "recovery" | null;
  } {
    const circuit = circuitState(model, now);
    if (circuit === "half-open") return { needsBench: true, reason: "recovery" };
    const stats = statsFor(model);
    if (stats.samples < 2) return { needsBench: true, reason: "cold" };
    if (config.benchStaleMs > 0 && stats.lastMeasuredAt !== undefined
      && now - stats.lastMeasuredAt >= config.benchStaleMs) {
      return { needsBench: true, reason: "stale" };
    }
    return { needsBench: false, reason: null };
  }

  function computeMetrics(pool: readonly Model[], now = nowFn()) {
    const ttfts = pool
      .map(model => statsFor(model).ttftEwmaMs)
      .filter((value): value is number => value !== undefined && value > 0);
    const durations = pool
      .map(model => statsFor(model).durationEwmaMs)
      .filter((value): value is number => value !== undefined && value > 0);
    const tpsList = pool
      .map(model => statsFor(model).tokensPerSecEwma)
      .filter((value): value is number => value !== undefined && value > 0);

    const bestTtft = ttfts.length ? Math.min(...ttfts) : undefined;
    const bestDuration = durations.length ? Math.min(...durations) : undefined;
    const bestTps = tpsList.length ? Math.max(...tpsList, 40) : 40;

    const map = new Map<Model, {
      reliability: number;
      speed: number;
      score: number;
      circuit: "closed" | "open" | "half-open";
    }>();

    for (const model of allModels) {
      const stats = statsFor(model);
      const circuit = circuitState(model, now);

      // Confiabilidade: janela deslizante com decaimento temporal + prior Bayesiano Beta(2, 0.5).
      let okWeight = 2;
      let failWeight = 0.5;
      const len = stats.window.length;
      for (let i = 0; i < len; i++) {
        const sample = stats.window[i];
        const ageFactor = Math.pow(0.92, len - 1 - i);
        if (sample.ok) okWeight += ageFactor;
        else failWeight += ageFactor * (sample.timedOut ? 1.25 : 1);
      }
      const rawReliability = okWeight / (okWeight + failWeight);
      const reliability = Math.max(0, Math.min(1, rawReliability * Math.pow(0.65, stats.consecutiveFailures)));

      // Velocidade: combina TTFT, vazão (tokens/s) e duração total.
      let speed = 0.55;
      const ttft = stats.ttftEwmaMs;
      if (ttft !== undefined && ttft > 0) {
        const relTtft = bestTtft ? Math.min(1, bestTtft / ttft) : 0.6;
        const absTtft = Math.max(0, Math.min(1, 1 - ttft / Math.max(1, config.responseTimeoutMs)));
        const ttftScore = 0.5 * relTtft + 0.5 * absTtft;
        const tpsScore = stats.tokensPerSecEwma && stats.tokensPerSecEwma > 0
          ? Math.min(1, stats.tokensPerSecEwma / bestTps)
          : 0.5;
        const durScore = stats.durationEwmaMs && bestDuration
          ? Math.min(1, bestDuration / stats.durationEwmaMs)
          : 0.5;
        speed = 0.55 * ttftScore + 0.25 * tpsScore + 0.20 * durScore;
      }

      const [wRel, wSpd] = config.strategy === "reliable"
        ? [0.75, 0.25]
        : config.strategy === "fastest"
          ? [0.35, 0.65]
          : [0.55, 0.45];
      const gate = reliability < 0.5 ? reliability : 1;
      const score = Number((100 * (wRel * reliability + wSpd * speed) * gate).toFixed(1));

      map.set(model, { reliability, speed, score, circuit });
    }
    return map;
  }

  function plan(
    availableModels: readonly Model[],
    hasSlot: (model: Model) => boolean = () => true,
    now = nowFn(),
  ): OrchestratorPlan {
    const eligible = config.models.filter(model => availableModels.includes(model));
    if (!eligible.length) {
      throw new Error("Nenhum modelo habilitado para o orquestrador está disponível nas conexões ativas.");
    }

    const metrics = computeMetrics(eligible, now);
    const activePool: Model[] = [];
    const openPool: Model[] = [];
    for (const model of eligible) {
      if (metrics.get(model)!.circuit === "open") openPool.push(model);
      else activePool.push(model);
    }

    const rankScore = (model: Model) => metrics.get(model)!.score + (hasSlot(model) ? 8 : 0);
    const sortByScore = (list: Model[]) => [...list].sort((a, b) => rankScore(b) - rankScore(a));
    const sortOpenByCooldown = (list: Model[]) => [...list].sort((a, b) =>
      statsFor(a).cooldownUntil - statsFor(b).cooldownUntil || metrics.get(b)!.score - metrics.get(a)!.score);

    let primary: Model;
    let primaryReason: OrchestratorDecisionReason;

    if (!activePool.length) {
      const sortedOpen = sortOpenByCooldown(openPool);
      primary = sortedOpen[0];
      primaryReason = "fallback_open";
    } else {
      const coldUnmeasured = activePool.filter(model => statsFor(model).samples === 0);
      if (coldUnmeasured.length) {
        const slottedCold = coldUnmeasured.filter(hasSlot);
        const pool = slottedCold.length ? slottedCold : coldUnmeasured;
        primary = pool[coldCursor % pool.length];
        coldCursor++;
        primaryReason = "benchmark";
        requestsSinceLastProbe = 0;
      } else {
        const probeCandidates = activePool
          .map(model => ({ model, info: benchInfo(model, now) }))
          .filter(item => item.info.needsBench);
        if (config.exploreEvery > 0 && requestsSinceLastProbe >= config.exploreEvery && probeCandidates.length) {
          probeCandidates.sort((a, b) => {
            const rankReason = (r: string | null) => r === "recovery" ? 0 : r === "cold" ? 1 : 2;
            return rankReason(a.info.reason) - rankReason(b.info.reason)
              || (hasSlot(b.model) ? 1 : 0) - (hasSlot(a.model) ? 1 : 0)
              || (statsFor(a.model).lastMeasuredAt ?? 0) - (statsFor(b.model).lastMeasuredAt ?? 0);
          });
          const picked = probeCandidates[0];
          primary = picked.model;
          primaryReason = picked.info.reason === "recovery" ? "recovery" : "benchmark";
          requestsSinceLastProbe = 0;
        } else {
          primary = sortByScore(activePool)[0];
          primaryReason = config.strategy;
          requestsSinceLastProbe++;
        }
      }
    }

    const restActive = sortByScore(activePool.filter(model => model !== primary));
    const restOpen = sortOpenByCooldown(openPool.filter(model => model !== primary));
    const ordered: OrchestratorCandidate[] = [
      {
        model: primary,
        reason: primaryReason,
        score: metrics.get(primary)!.score,
        circuit: metrics.get(primary)!.circuit,
      },
      ...restActive.map(model => ({
        model,
        reason: "failover" as const,
        score: metrics.get(model)!.score,
        circuit: metrics.get(model)!.circuit,
      })),
      ...restOpen.map(model => ({
        model,
        reason: "fallback_open" as const,
        score: metrics.get(model)!.score,
        circuit: metrics.get(model)!.circuit,
      })),
    ].slice(0, config.maxFailovers);

    return {
      primary,
      reason: primaryReason,
      candidates: ordered,
    };
  }

  function recordOutcome(input: OrchestratorInput, now = nowFn()) {
    const atIso = input.at ?? new Date(now).toISOString();
    const wasHalfOpen = circuitState(input.model, now) === "half-open";
    const timedOut = Boolean(input.timed_out);
    applySample(input.model, now, {
      ok: input.ok,
      timedOut,
      failureKind: input.failure_kind,
      ttftMs: input.ttft_ms,
      durationMs: input.duration_ms,
      tokensPerSec: input.tokens_per_sec,
      wasHalfOpen,
    });

    const entry: OrchestratorRecentEntry = {
      id: ++sequence,
      at: atIso,
      model: input.model,
      account: input.account ?? null,
      transport: input.transport ?? null,
      source: input.source,
      decision_reason: input.decision_reason ?? null,
      ok: input.ok,
      timed_out: timedOut,
      failure_kind: input.failure_kind ?? null,
      ttft_ms: input.ttft_ms === undefined ? null : Math.max(0, Math.round(input.ttft_ms)),
      duration_ms: Math.max(0, Math.round(input.duration_ms)),
      output_tokens: Math.max(0, Math.round(input.output_tokens ?? 0)),
      tokens_per_sec: input.tokens_per_sec ?? null,
      failover_from: input.failover_from ?? null,
    };
    recent.unshift(entry);
    if (recent.length > 100) recent.length = 100;

    try {
      state?.recordOrchestratorOutcome(input);
    } catch (error) {
      console.error("Falha ao registrar métrica do orquestrador:", error);
    }
  }

  function recordRequestResolution(ok: boolean, failoverUsed: boolean) {
    totalRequests++;
    if (ok) {
      resolvedRequests++;
      if (failoverUsed) failoverSaves++;
    }
  }

  function configure(patch: unknown) {
    config = validateOrchestratorConfig(patch, config);
    state?.saveOrchestratorConfig(config);
    return config;
  }

  function resetMetrics() {
    for (const model of allModels) statsByModel.set(model, emptyStats());
    recent = [];
    totalRequests = 0;
    resolvedRequests = 0;
    failoverSaves = 0;
    requestsSinceLastProbe = 0;
    coldCursor = 0;
    state?.resetOrchestratorOutcomes();
  }

  function resetCircuit(model?: Model) {
    const targets = model ? [model] : allModels;
    for (const target of targets) {
      const stats = statsFor(target);
      stats.consecutiveFailures = 0;
      stats.cooldownUntil = 0;
      stats.circuitOpenedOnce = false;
    }
  }

  function snapshot(
    availableModels: readonly Model[],
    hasSlot: (model: Model) => boolean = () => true,
    benchmarkRunning = false,
    now = nowFn(),
  ): OrchestratorSnapshot {
    const eligible = config.models.filter(model => availableModels.includes(model));
    const metrics = computeMetrics(eligible.length ? eligible : allModels, now);

    const activeEligible = eligible.filter(model => metrics.get(model)!.circuit !== "open");
    const leaderPool = activeEligible.length ? activeEligible : eligible;
    const leader = leaderPool.length
      ? [...leaderPool].sort((a, b) => metrics.get(b)!.score - metrics.get(a)!.score)[0]
      : null;

    const models: ModelSnapshot[] = allModels.map(model => {
      const stats = statsFor(model);
      const calc = metrics.get(model)!;
      const enabled = config.models.includes(model);
      const available = availableModels.includes(model);
      const ttfts = stats.window
        .map(sample => sample.ttftMs)
        .filter((value): value is number => value !== undefined && value > 0);
      const bench = benchInfo(model, now);
      return {
        model,
        enabled,
        available,
        has_slot: available && hasSlot(model),
        leader: leader === model,
        circuit: calc.circuit,
        cooldown_remaining_ms: calc.circuit === "open" ? Math.max(0, stats.cooldownUntil - now) : 0,
        score: calc.score,
        reliability_score: Math.round(calc.reliability * 100),
        speed_score: Math.round(calc.speed * 100),
        success_rate: stats.samples ? Number(((stats.successes / stats.samples) * 100).toFixed(1)) : null,
        samples: stats.samples,
        successes: stats.successes,
        failures: stats.failures,
        timeouts: stats.timeouts,
        consecutive_failures: stats.consecutiveFailures,
        ttft_ewma_ms: stats.ttftEwmaMs !== undefined ? Math.round(stats.ttftEwmaMs) : null,
        ttft_p50_ms: percentile(ttfts, 0.5),
        ttft_p95_ms: percentile(ttfts, 0.95),
        duration_ewma_ms: stats.durationEwmaMs !== undefined ? Math.round(stats.durationEwmaMs) : null,
        tokens_per_sec_ewma: stats.tokensPerSecEwma !== undefined
          ? Number(stats.tokensPerSecEwma.toFixed(1))
          : null,
        last_measured_at: stats.lastMeasuredAt ? new Date(stats.lastMeasuredAt).toISOString() : null,
        needs_bench: enabled && available && bench.needsBench,
        bench_reason: enabled && available ? bench.reason : null,
        failure_breakdown: { ...stats.failureBreakdown },
      };
    });

    let totalOutcomes = 0;
    let totalSuccesses = 0;
    let totalFailures = 0;
    let totalTimeouts = 0;
    const ttftValues: number[] = [];
    for (const model of models) {
      totalOutcomes += model.samples;
      totalSuccesses += model.successes;
      totalFailures += model.failures;
      totalTimeouts += model.timeouts;
      if (model.ttft_ewma_ms !== null) ttftValues.push(model.ttft_ewma_ms);
    }

    const effectiveAccuracyPct = totalRequests > 0
      ? Number(((resolvedRequests / totalRequests) * 100).toFixed(1))
      : totalOutcomes > 0
        ? Number(((totalSuccesses / totalOutcomes) * 100).toFixed(1))
        : null;

    const avgTtftMs = ttftValues.length
      ? Math.round(ttftValues.reduce((sum, value) => sum + value, 0) / ttftValues.length)
      : null;

    const history: OrchestratorHistoryPoint[] = [...recent].reverse().slice(-120).map(entry => ({
      at: entry.at,
      model: entry.model,
      ok: entry.ok,
      timed_out: entry.timed_out,
      ttft_ms: entry.ttft_ms,
      duration_ms: entry.duration_ms,
      tokens_per_sec: entry.tokens_per_sec,
      source: entry.source,
    }));

    return {
      config: { ...config, models: [...config.models] },
      benchmark_running: benchmarkRunning,
      summary: {
        leader,
        enabled_count: config.models.length,
        available_count: eligible.length,
        total_requests: totalRequests,
        resolved_requests: resolvedRequests,
        failover_saves: failoverSaves,
        effective_accuracy_pct: effectiveAccuracyPct,
        avg_ttft_ms: avgTtftMs,
        total_outcomes: totalOutcomes,
        total_timeouts: totalTimeouts,
        total_failures: totalFailures,
      },
      models,
      recent: [...recent],
      history,
    };
  }

  return {
    getConfig: () => ({ ...config, models: [...config.models] }),
    configure,
    plan,
    recordOutcome,
    recordRequestResolution,
    resetMetrics,
    resetCircuit,
    snapshot,
  };
}
