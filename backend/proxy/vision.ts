import type { openDashboardState, VisionOutcomeRecord, VisionOutcomeRow } from "../dashboard-state";
import {
  adapters, allModels, allVisionModels, isVisionModelId, resolveSupportsVision, visionAdapters,
  type Model, type VisionModelId,
} from "../models";
import type { ModelMetadata } from "../model-metadata";
import { classify, UpstreamError } from "./failures";
import type { Json } from "./types";

export type VisionModelPolicy = "auto" | "bridge" | "native";
export type VisionRoutingStrategy = "fastest" | "balanced" | "round_robin";
export type VisionDecisionReason =
  | VisionRoutingStrategy
  | "cold_probe"
  | "latency_probe"
  | "failover"
  | "fallback_open"
  | "cache"
  | "benchmark";

export type VisionConfig = {
  enabled: boolean;
  strategy: VisionRoutingStrategy;
  models: VisionModelId[];
  modelOverrides: Record<string, VisionModelPolicy>;
  timeoutMs: number;
  cacheEnabled: boolean;
  cacheTtlMs: number;
  maxConcurrentImages: number;
  exploreEvery: number;
  circuitBreakerFailures: number;
  circuitBreakerCooldownMs: number;
  paligemmaMaxTokens: number;
  paligemmaTemperature: number;
  nemotronMaxTokens: number;
  nemotronReasoningBudget: number;
  nemotronTemperature: number;
  visionPrompt: string;
  keepOriginalImageWithDescription: boolean;
};

export type VisionModelSnapshot = {
  model: VisionModelId;
  label: string;
  endpoint: string;
  transport_kind: "nvidia-api" | "both";
  enabled: boolean;
  available: boolean;
  in_flight: number;
  leader: boolean;
  circuit: "closed" | "open" | "half-open";
  cooldown_remaining_ms: number;
  max_base64_chars: number | null;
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
  duration_ewma_ms: number | null;
  duration_p50_ms: number | null;
  duration_p95_ms: number | null;
  last_measured_at: string | null;
  last_error: string | null;
};

export type TargetModelVisionSnapshot = {
  model: Model;
  context_length: number | null;
  parameters: string | null;
  input_modalities: string[];
  output_modalities: string[];
  supports_vision: boolean | null;
  policy: VisionModelPolicy;
  effective_mode: "native" | "bridge";
};

export type VisionRecentEntry = {
  id: number;
  at: string;
  vision_model: string;
  target_model: string | null;
  account: string | null;
  transport: string | null;
  source: "bridge" | "benchmark";
  decision_reason: string | null;
  ok: boolean;
  timed_out: boolean;
  cache_hit: boolean;
  failure_kind: string | null;
  ttft_ms: number | null;
  duration_ms: number;
  image_bytes: number | null;
  output_chars: number;
  failover_from: string | null;
};

export type VisionHistoryPoint = {
  at: string;
  vision_model: string;
  ok: boolean;
  cache_hit: boolean;
  ttft_ms: number | null;
  duration_ms: number;
};

export type VisionSnapshot = {
  config: VisionConfig;
  benchmark_running: boolean;
  metadata_updated_at: string | null;
  summary: {
    enabled: boolean;
    leader: VisionModelId | null;
    in_flight: number;
    avg_duration_ms: number | null;
    avg_ttft_ms: number | null;
    success_rate_pct: number | null;
    total_calls: number;
    cache_hits: number;
    cache_entries: number;
    failovers: number;
    failures: number;
  };
  vision_models: VisionModelSnapshot[];
  target_models: TargetModelVisionSnapshot[];
  recent: VisionRecentEntry[];
  history: VisionHistoryPoint[];
};

export type VisionInvokeResult = {
  text: string;
  ttftMs?: number;
  durationMs: number;
  account?: string;
  transport?: string;
};

export type VisionInvokeFn = (
  model: VisionModelId,
  payload: Json,
  signal: AbortSignal,
) => Promise<VisionInvokeResult>;

const WINDOW_SIZE = 40;
const EWMA_ALPHA = 0.35;
const MAX_CACHE_ENTRIES = 256;
const STRATEGIES: readonly VisionRoutingStrategy[] = ["fastest", "balanced", "round_robin"];
const POLICIES: readonly VisionModelPolicy[] = ["auto", "bridge", "native"];

// 1x1 PNG válido (~67 bytes) para testes rápidos de latência no dashboard.
export const SAMPLE_BENCHMARK_IMAGE_DATA_URL =
  "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==";

export const defaultVisionConfig = (): VisionConfig => ({
  enabled: true,
  strategy: "fastest",
  models: [...allVisionModels],
  modelOverrides: {},
  timeoutMs: 25_000,
  cacheEnabled: true,
  cacheTtlMs: 600_000,
  maxConcurrentImages: 4,
  exploreEvery: 8,
  circuitBreakerFailures: 3,
  circuitBreakerCooldownMs: 30_000,
  paligemmaMaxTokens: 512,
  paligemmaTemperature: 0.4,
  nemotronMaxTokens: 1024,
  nemotronReasoningBudget: 0,
  nemotronTemperature: 0.3,
  visionPrompt:
    "Descreva a imagem de forma objetiva e detalhada: transcreva textos visíveis, códigos, mensagens de erro, números, interface e elementos principais.",
  keepOriginalImageWithDescription: false,
});

function clampInt(value: unknown, label: string, min: number, max: number): number {
  if (typeof value !== "number" || !Number.isSafeInteger(value) || value < min || value > max) {
    throw new Error(`${label} deve ser um inteiro entre ${min} e ${max}.`);
  }
  return value;
}

function clampFloat(value: unknown, label: string, min: number, max: number): number {
  if (typeof value !== "number" || !Number.isFinite(value) || value < min || value > max) {
    throw new Error(`${label} deve ser um número entre ${min} e ${max}.`);
  }
  return Number(value.toFixed(2));
}

export function validateVisionConfig(
  patch: unknown,
  current: VisionConfig = defaultVisionConfig(),
): VisionConfig {
  if (!patch || typeof patch !== "object" || Array.isArray(patch)) {
    throw new Error("Configuração de visão inválida.");
  }
  const input = patch as Record<string, unknown>;
  const next: VisionConfig = {
    ...current,
    models: [...current.models],
    modelOverrides: { ...current.modelOverrides },
  };

  if (Object.hasOwn(input, "enabled")) {
    if (typeof input.enabled !== "boolean") throw new Error("enabled deve ser um booleano.");
    next.enabled = input.enabled;
  }
  if (Object.hasOwn(input, "strategy")) {
    if (typeof input.strategy !== "string" || !STRATEGIES.includes(input.strategy as VisionRoutingStrategy)) {
      throw new Error("Estratégia inválida. Escolha fastest, balanced ou round_robin.");
    }
    next.strategy = input.strategy as VisionRoutingStrategy;
  }
  if (Object.hasOwn(input, "models")) {
    if (!Array.isArray(input.models)) throw new Error("A lista de modelos de visão deve ser um array.");
    const unique: VisionModelId[] = [];
    for (const item of input.models) {
      if (!isVisionModelId(item)) {
        throw new Error(`Modelo de visão desconhecido: ${String(item)}.`);
      }
      if (!unique.includes(item)) unique.push(item);
    }
    if (!unique.length) throw new Error("Selecione pelo menos um modelo de visão ativo.");
    next.models = unique;
  }
  if (Object.hasOwn(input, "modelOverrides")) {
    if (!input.modelOverrides || typeof input.modelOverrides !== "object" || Array.isArray(input.modelOverrides)) {
      throw new Error("modelOverrides deve ser um objeto.");
    }
    const sanitized: Record<string, VisionModelPolicy> = { ...next.modelOverrides };
    for (const [modelId, policy] of Object.entries(input.modelOverrides as Record<string, unknown>)) {
      if (!Object.hasOwn(adapters, modelId)) {
        throw new Error(`Modelo de destino desconhecido: ${modelId}.`);
      }
      if (!POLICIES.includes(policy as VisionModelPolicy)) {
        throw new Error(`Política de visão inválida para ${modelId}: ${String(policy)}.`);
      }
      if (policy === "auto") delete sanitized[modelId];
      else sanitized[modelId] = policy as VisionModelPolicy;
    }
    next.modelOverrides = sanitized;
  }
  if (Object.hasOwn(input, "timeoutMs")) {
    next.timeoutMs = clampInt(input.timeoutMs, "Timeout da visão (ms)", 500, 300_000);
  }
  if (Object.hasOwn(input, "cacheEnabled")) {
    if (typeof input.cacheEnabled !== "boolean") throw new Error("cacheEnabled deve ser um booleano.");
    next.cacheEnabled = input.cacheEnabled;
  }
  if (Object.hasOwn(input, "cacheTtlMs")) {
    next.cacheTtlMs = clampInt(input.cacheTtlMs, "TTL do cache (ms)", 0, 3_600_000);
  }
  if (Object.hasOwn(input, "maxConcurrentImages")) {
    next.maxConcurrentImages = clampInt(input.maxConcurrentImages, "Máximo de imagens em paralelo", 1, 16);
  }
  if (Object.hasOwn(input, "exploreEvery")) {
    next.exploreEvery = clampInt(input.exploreEvery, "Intervalo de sonda", 0, 100);
  }
  if (Object.hasOwn(input, "circuitBreakerFailures")) {
    next.circuitBreakerFailures = clampInt(input.circuitBreakerFailures, "Falhas para abrir circuito", 1, 20);
  }
  if (Object.hasOwn(input, "circuitBreakerCooldownMs")) {
    next.circuitBreakerCooldownMs = clampInt(input.circuitBreakerCooldownMs, "Cooldown do circuito (ms)", 500, 600_000);
  }
  if (Object.hasOwn(input, "paligemmaMaxTokens")) {
    next.paligemmaMaxTokens = clampInt(input.paligemmaMaxTokens, "PaliGemma max_tokens", 32, 4096);
  }
  if (Object.hasOwn(input, "paligemmaTemperature")) {
    next.paligemmaTemperature = clampFloat(input.paligemmaTemperature, "PaliGemma temperature", 0, 2);
  }
  if (Object.hasOwn(input, "nemotronMaxTokens")) {
    next.nemotronMaxTokens = clampInt(input.nemotronMaxTokens, "Nemotron max_tokens", 32, 65_536);
  }
  if (Object.hasOwn(input, "nemotronReasoningBudget")) {
    next.nemotronReasoningBudget = clampInt(input.nemotronReasoningBudget, "Nemotron reasoning_budget", 0, 32_768);
  }
  if (Object.hasOwn(input, "nemotronTemperature")) {
    next.nemotronTemperature = clampFloat(input.nemotronTemperature, "Nemotron temperature", 0, 2);
  }
  if (Object.hasOwn(input, "visionPrompt")) {
    if (typeof input.visionPrompt !== "string" || !input.visionPrompt.trim() || input.visionPrompt.length > 2000) {
      throw new Error("Prompt de visão deve ter entre 1 e 2000 caracteres.");
    }
    next.visionPrompt = input.visionPrompt.trim();
  }
  if (Object.hasOwn(input, "keepOriginalImageWithDescription")) {
    if (typeof input.keepOriginalImageWithDescription !== "boolean") {
      throw new Error("keepOriginalImageWithDescription deve ser um booleano.");
    }
    next.keepOriginalImageWithDescription = input.keepOriginalImageWithDescription;
  }
  return next;
}

export function extractImageUrl(part: unknown): string | undefined {
  if (!part || typeof part !== "object") return undefined;
  const block = part as Json;
  if (block.type === "image_url") {
    if (typeof block.image_url === "string" && block.image_url.trim()) return block.image_url.trim();
    if (block.image_url && typeof block.image_url === "object" && typeof block.image_url.url === "string" && block.image_url.url.trim()) {
      return block.image_url.url.trim();
    }
  }
  if (block.type === "input_image") {
    if (typeof block.image_url === "string" && block.image_url.trim()) return block.image_url.trim();
    if (block.image_url && typeof block.image_url === "object" && typeof block.image_url.url === "string" && block.image_url.url.trim()) {
      return block.image_url.url.trim();
    }
    if (typeof block.url === "string" && block.url.trim()) return block.url.trim();
  }
  return undefined;
}

export function countImagesInMessages(messages: unknown): number {
  if (!Array.isArray(messages)) return 0;
  let count = 0;
  for (const msg of messages) {
    if (!msg || typeof msg !== "object" || !Array.isArray((msg as Json).content)) continue;
    for (const part of (msg as Json).content) {
      if (extractImageUrl(part)) count++;
    }
  }
  return count;
}

export function moveToolImagesToUser(messages: Json[]): Json[] {
  const normalized: Json[] = [];
  let images: Json[] = [];
  for (const [index, message] of messages.entries()) {
    if (message?.role === "tool" && Array.isArray(message.content)) {
      const remaining: Json[] = [];
      for (const part of message.content) {
        const url = extractImageUrl(part);
        if (url) images.push({ type: "image_url", image_url: { url } });
        else remaining.push(part);
      }
      const content = remaining.length === message.content.length ? message.content
        : remaining.every(part => part?.type === "text" && typeof part.text === "string")
          ? remaining.map(part => part.text).join("\n") || "Imagem anexada após os resultados das ferramentas."
          : remaining;
      normalized.push({ ...message, content });
    } else {
      normalized.push(message);
    }
    if (images.length && messages[index + 1]?.role !== "tool") {
      normalized.push({
        role: "user",
        content: [{ type: "text", text: "Imagens retornadas pelas ferramentas:" }, ...images],
      });
      images = [];
    }
  }
  return normalized;
}

export function hasImagesInMessages(messages: unknown): boolean {
  return countImagesInMessages(messages) > 0;
}

function parseDataUrl(url: string): { mimeType: string; base64: string; approxBytes: number } | undefined {
  const match = /^data:([^;,]+);base64,(.+)$/s.exec(url);
  if (!match) return undefined;
  const base64 = match[2].trim();
  return {
    mimeType: match[1].trim().toLowerCase(),
    base64,
    approxBytes: Math.floor(base64.length * 0.75),
  };
}

type WindowSample = {
  atMs: number;
  ok: boolean;
  timedOut: boolean;
  ttftMs?: number;
  durationMs: number;
};

type VisionModelStats = {
  window: WindowSample[];
  samples: number;
  successes: number;
  failures: number;
  timeouts: number;
  consecutiveFailures: number;
  cooldownUntil: number;
  circuitOpenedOnce: boolean;
  inFlight: number;
  ttftEwmaMs?: number;
  durationEwmaMs?: number;
  lastMeasuredAt?: number;
  lastError?: string;
};

function emptyStats(): VisionModelStats {
  return {
    window: [],
    samples: 0,
    successes: 0,
    failures: 0,
    timeouts: 0,
    consecutiveFailures: 0,
    cooldownUntil: 0,
    circuitOpenedOnce: false,
    inFlight: 0,
  };
}

function ewma(prev: number | undefined, value: number): number {
  return prev === undefined ? value : prev * (1 - EWMA_ALPHA) + value * EWMA_ALPHA;
}

function percentile(values: number[], ratio: number): number | null {
  if (!values.length) return null;
  const sorted = [...values].sort((a, b) => a - b);
  const idx = Math.min(sorted.length - 1, Math.max(0, Math.ceil(sorted.length * ratio) - 1));
  return Math.round(sorted[idx]!);
}

type CacheEntry = {
  text: string;
  model: VisionModelId;
  durationMs: number;
  expiresAt: number;
};

export function createVisionManager(options: {
  state?: ReturnType<typeof openDashboardState>;
  initialConfig?: Partial<VisionConfig>;
  isAvailable?: (model: VisionModelId) => boolean;
  invoke?: VisionInvokeFn;
  fetchUrl?: typeof fetch;
  now?: () => number;
} = {}) {
  const nowFn = options.now ?? (() => Date.now());
  const state = options.state;
  const fetchUrl = options.fetchUrl ?? fetch;
  const isAvailableFn = options.isAvailable ?? (() => true);
  let invokeFn: VisionInvokeFn | undefined = options.invoke;

  let config = defaultVisionConfig();
  if (options.initialConfig) {
    config = validateVisionConfig(options.initialConfig, config);
  }
  const savedConfig = state?.visionConfig?.();
  if (savedConfig) {
    try {
      config = validateVisionConfig(savedConfig, config);
    } catch {
      // Mantém configuração padrão se valor salvo for inválido.
    }
  }

  const statsByModel = new Map<VisionModelId, VisionModelStats>(
    allVisionModels.map(model => [model, emptyStats()]),
  );
  const metadataByTarget = new Map<Model, ModelMetadata>();
  let metadataUpdatedAt: string | null = null;
  let recent: VisionRecentEntry[] = [];
  let sequence = 0;
  let totalCalls = 0;
  let cacheHits = 0;
  let failoverCount = 0;
  let callsSinceProbe = 0;
  let rrCursor = 0;
  let coldCursor = 0;
  let benchmarkRunning = false;

  const cache = new Map<string, CacheEntry>();
  const inflightDescriptions = new Map<string, Promise<{
    description: string;
    visionModel: VisionModelId;
    durationMs: number;
    cacheHit: boolean;
  }>>();
  const subscribers = new Set<(snapshot: VisionSnapshot) => void>();

  const statsFor = (model: VisionModelId): VisionModelStats => {
    let entry = statsByModel.get(model);
    if (!entry) {
      entry = emptyStats();
      statsByModel.set(model, entry);
    }
    return entry;
  };

  const circuitState = (model: VisionModelId, now = nowFn()): "closed" | "open" | "half-open" => {
    const stats = statsFor(model);
    if (!stats.circuitOpenedOnce) return "closed";
    return now < stats.cooldownUntil ? "open" : "half-open";
  };

  const applySample = (
    model: VisionModelId,
    atMs: number,
    entry: {
      ok: boolean;
      timedOut: boolean;
      cacheHit?: boolean;
      ttftMs?: number;
      durationMs: number;
      wasHalfOpen?: boolean;
      errorMessage?: string;
    },
  ) => {
    if (entry.cacheHit) return;
    const stats = statsFor(model);
    stats.samples++;
    stats.lastMeasuredAt = Math.max(stats.lastMeasuredAt ?? 0, atMs);
    stats.window.push({
      atMs,
      ok: entry.ok,
      timedOut: entry.timedOut,
      ttftMs: entry.ttftMs,
      durationMs: entry.durationMs,
    });
    if (stats.window.length > WINDOW_SIZE) stats.window.shift();

    if (entry.ok) {
      stats.successes++;
      stats.consecutiveFailures = 0;
      stats.cooldownUntil = 0;
      stats.circuitOpenedOnce = false;
      stats.lastError = undefined;
      if (entry.ttftMs !== undefined && Number.isFinite(entry.ttftMs)) {
        stats.ttftEwmaMs = ewma(stats.ttftEwmaMs, Math.max(1, entry.ttftMs));
      }
      if (Number.isFinite(entry.durationMs)) {
        stats.durationEwmaMs = ewma(stats.durationEwmaMs, Math.max(1, entry.durationMs));
      }
    } else {
      stats.failures++;
      if (entry.timedOut) stats.timeouts++;
      stats.consecutiveFailures++;
      if (entry.errorMessage) stats.lastError = entry.errorMessage;
      if (entry.wasHalfOpen || stats.consecutiveFailures >= config.circuitBreakerFailures) {
        stats.cooldownUntil = atMs + config.circuitBreakerCooldownMs;
        stats.circuitOpenedOnce = true;
      }
    }
  };

  const hydrateFromRows = (rows: VisionOutcomeRow[]) => {
    const ascending = [...rows].reverse();
    for (const row of ascending) {
      if (!isVisionModelId(row.vision_model)) continue;
      const model = row.vision_model;
      const atMs = Date.parse(row.at) || nowFn();
      totalCalls++;
      if (row.cache_hit === 1) cacheHits++;
      if (row.failover_from) failoverCount++;
      applySample(model, atMs, {
        ok: row.ok === 1,
        timedOut: row.timed_out === 1,
        cacheHit: row.cache_hit === 1,
        ttftMs: row.ttft_ms ?? undefined,
        durationMs: row.duration_ms,
        wasHalfOpen: circuitState(model, atMs) === "half-open",
      });
    }
    recent = rows.slice(0, 100).map(row => ({
      id: row.id,
      at: row.at,
      vision_model: row.vision_model,
      target_model: row.target_model,
      account: row.account,
      transport: row.transport,
      source: row.source,
      decision_reason: row.decision_reason,
      ok: row.ok === 1,
      timed_out: row.timed_out === 1,
      cache_hit: row.cache_hit === 1,
      failure_kind: row.failure_kind,
      ttft_ms: row.ttft_ms,
      duration_ms: row.duration_ms,
      image_bytes: row.image_bytes,
      output_chars: row.output_chars,
      failover_from: row.failover_from,
    }));
    sequence = rows[0]?.id ?? 0;
  };

  if (state?.visionOutcomes) {
    hydrateFromRows(state.visionOutcomes(300));
  }

  function recordOutcome(input: VisionOutcomeRecord, errorMessage?: string, now = nowFn()) {
    const atIso = input.at ?? new Date(now).toISOString();
    const timedOut = Boolean(input.timed_out);
    const cacheHit = Boolean(input.cache_hit);
    totalCalls++;
    if (cacheHit) cacheHits++;
    if (input.failover_from) failoverCount++;
    if (isVisionModelId(input.vision_model)) {
      applySample(input.vision_model, now, {
        ok: input.ok,
        timedOut,
        cacheHit,
        ttftMs: input.ttft_ms,
        durationMs: input.duration_ms,
        wasHalfOpen: circuitState(input.vision_model, now) === "half-open",
        errorMessage,
      });
    }
    const entry: VisionRecentEntry = {
      id: ++sequence,
      at: atIso,
      vision_model: input.vision_model,
      target_model: input.target_model ?? null,
      account: input.account ?? null,
      transport: input.transport ?? null,
      source: input.source,
      decision_reason: input.decision_reason ?? null,
      ok: input.ok,
      timed_out: timedOut,
      cache_hit: cacheHit,
      failure_kind: input.failure_kind ?? null,
      ttft_ms: input.ttft_ms === undefined ? null : Math.max(0, Math.round(input.ttft_ms)),
      duration_ms: Math.max(0, Math.round(input.duration_ms)),
      image_bytes: input.image_bytes === undefined ? null : Math.max(0, Math.round(input.image_bytes)),
      output_chars: Math.max(0, Math.round(input.output_chars ?? 0)),
      failover_from: input.failover_from ?? null,
    };
    recent.unshift(entry);
    if (recent.length > 100) recent.length = 100;
    try {
      state?.recordVisionOutcome?.(input);
    } catch (error) {
      console.error("Falha ao registrar métrica de visão:", error);
    }
    notify();
  }

  function computeMetrics(pool: readonly VisionModelId[], now = nowFn()) {
    const durations = pool
      .map(m => statsFor(m).durationEwmaMs ?? statsFor(m).ttftEwmaMs)
      .filter((v): v is number => v !== undefined && v > 0);
    const bestDuration = durations.length ? Math.min(...durations) : undefined;

    const map = new Map<VisionModelId, {
      reliability: number;
      speed: number;
      effectiveLatencyMs: number;
      score: number;
      circuit: "closed" | "open" | "half-open";
    }>();

    for (const model of allVisionModels) {
      const stats = statsFor(model);
      const circuit = circuitState(model, now);

      let okWeight = 2;
      let failWeight = 0.5;
      const len = stats.window.length;
      for (let i = 0; i < len; i++) {
        const sample = stats.window[i]!;
        const ageFactor = Math.pow(0.92, len - 1 - i);
        if (sample.ok) okWeight += ageFactor;
        else failWeight += ageFactor * (sample.timedOut ? 1.25 : 1);
      }
      const rawReliability = okWeight / (okWeight + failWeight);
      const reliability = Math.max(0, Math.min(1, rawReliability * Math.pow(0.65, stats.consecutiveFailures)));

      const baseDuration = stats.durationEwmaMs ?? stats.ttftEwmaMs;
      const baseTtft = stats.ttftEwmaMs ?? baseDuration;
      const rawLatency = baseDuration !== undefined
        ? 0.7 * baseDuration + 0.3 * (baseTtft ?? baseDuration)
        : 1500;
      const effectiveLatencyMs = rawLatency * (1 + 0.35 * stats.inFlight) * Math.pow(1.4, stats.consecutiveFailures);

      let speed = 0.55;
      if (baseDuration !== undefined && baseDuration > 0) {
        const rel = bestDuration ? Math.min(1, bestDuration / baseDuration) : 0.6;
        const abs = Math.max(0, Math.min(1, 1 - baseDuration / Math.max(1, config.timeoutMs)));
        speed = 0.65 * rel + 0.35 * abs;
      }

      const [wRel, wSpd] = config.strategy === "fastest"
        ? [0.25, 0.75]
        : config.strategy === "balanced"
          ? [0.45, 0.55]
          : [0.5, 0.5];
      const gate = reliability < 0.5 ? reliability : 1;
      const loadPenalty = 1 / (1 + 0.25 * stats.inFlight);
      const score = Number((100 * (wRel * reliability + wSpd * speed) * gate * loadPenalty).toFixed(1));
      map.set(model, { reliability, speed, effectiveLatencyMs, score, circuit });
    }
    return map;
  }

  function planModels(
    eligible: VisionModelId[],
    now = nowFn(),
  ): { model: VisionModelId; reason: VisionDecisionReason }[] {
    if (!eligible.length) return [];
    const metrics = computeMetrics(eligible, now);
    const activePool: VisionModelId[] = [];
    const openPool: VisionModelId[] = [];
    for (const m of eligible) {
      if (metrics.get(m)!.circuit === "open") openPool.push(m);
      else activePool.push(m);
    }

    const rankFastest = (list: VisionModelId[]) => [...list].sort((a, b) =>
      metrics.get(a)!.effectiveLatencyMs - metrics.get(b)!.effectiveLatencyMs
      || metrics.get(b)!.score - metrics.get(a)!.score);
    const rankScore = (list: VisionModelId[]) => [...list].sort((a, b) =>
      metrics.get(b)!.score - metrics.get(a)!.score);
    const rankOpen = (list: VisionModelId[]) => [...list].sort((a, b) =>
      statsFor(a).cooldownUntil - statsFor(b).cooldownUntil
      || metrics.get(a)!.effectiveLatencyMs - metrics.get(b)!.effectiveLatencyMs);

    let primary: VisionModelId;
    let reason: VisionDecisionReason;

    if (!activePool.length) {
      primary = rankOpen(openPool)[0]!;
      reason = "fallback_open";
    } else {
      const cold = activePool.filter(m => statsFor(m).samples === 0);
      if (cold.length) {
        primary = cold[coldCursor % cold.length]!;
        coldCursor++;
        reason = "cold_probe";
        callsSinceProbe = 0;
      } else if (config.exploreEvery > 0 && callsSinceProbe >= config.exploreEvery && activePool.length > 1) {
        const sortedByStale = [...activePool].sort((a, b) =>
          (statsFor(a).lastMeasuredAt ?? 0) - (statsFor(b).lastMeasuredAt ?? 0));
        primary = sortedByStale[0]!;
        reason = "latency_probe";
        callsSinceProbe = 0;
      } else if (config.strategy === "round_robin") {
        primary = activePool[rrCursor % activePool.length]!;
        rrCursor++;
        reason = "round_robin";
        callsSinceProbe++;
      } else if (config.strategy === "fastest") {
        primary = rankFastest(activePool)[0]!;
        reason = "fastest";
        callsSinceProbe++;
      } else {
        primary = rankScore(activePool)[0]!;
        reason = "balanced";
        callsSinceProbe++;
      }
    }

    const restActive = (config.strategy === "fastest" ? rankFastest : rankScore)(activePool.filter(m => m !== primary));
    const restOpen = rankOpen(openPool.filter(m => m !== primary));
    return [
      { model: primary, reason },
      ...restActive.map(model => ({ model, reason: "failover" as const })),
      ...restOpen.map(model => ({ model, reason: "fallback_open" as const })),
    ];
  }

  async function resolveUrlForModel(
    model: VisionModelId,
    rawUrl: string,
    signal: AbortSignal,
  ): Promise<{ url?: string; approxBytes?: number; ineligibleReason?: string }> {
    const parsedData = parseDataUrl(rawUrl);
    if (model === "nvidia/nemotron-3-nano-omni-30b-a3b-reasoning") {
      return { url: rawUrl, approxBytes: parsedData?.approxBytes };
    }
    const maxB64 = visionAdapters["google/paligemma"].maxBase64Chars;
    if (parsedData) {
      if (parsedData.base64.length > maxB64) {
        return {
          approxBytes: parsedData.approxBytes,
          ineligibleReason: "Imagem excede 180 KB base64 (limite do PaliGemma)",
        };
      }
      return { url: rawUrl, approxBytes: parsedData.approxBytes };
    }
    // Converte URL remota para data URL apenas se couber no limite do PaliGemma.
    if (/^https?:\/\//i.test(rawUrl)) {
      try {
        const res = await fetchUrl(rawUrl, { signal: AbortSignal.any([signal, AbortSignal.timeout(4_000)]) });
        if (!res.ok) return { ineligibleReason: `HTTP ${res.status} ao baixar imagem para PaliGemma` };
        const buf = Buffer.from(await res.arrayBuffer());
        const b64 = buf.toString("base64");
        if (b64.length > maxB64) {
          return {
            approxBytes: buf.byteLength,
            ineligibleReason: "Imagem remota excede 180 KB base64 (limite do PaliGemma)",
          };
        }
        const mime = (res.headers.get("content-type") || "image/jpeg").split(";")[0]!.trim();
        return { url: `data:${mime};base64,${b64}`, approxBytes: buf.byteLength };
      } catch {
        return { ineligibleReason: "Falha ao baixar URL de imagem para PaliGemma" };
      }
    }
    return { ineligibleReason: "Formato de URL de imagem não suportado pelo PaliGemma" };
  }

  function buildVisionPayload(model: VisionModelId, imageUrl: string, contextText: string): Json {
    const prompt = contextText
      ? `${config.visionPrompt}\n\nContexto do usuário: ${contextText.slice(0, 300)}`
      : config.visionPrompt;
    if (model === "google/paligemma") {
      return {
        messages: [
          {
            role: "user",
            content: [
              { type: "text", text: prompt },
              { type: "image_url", image_url: imageUrl },
            ],
          },
        ],
        max_tokens: config.paligemmaMaxTokens,
        temperature: config.paligemmaTemperature,
        top_p: 0.7,
        stream: true,
      };
    }
    return {
      model: "nvidia/nemotron-3-nano-omni-30b-a3b-reasoning",
      messages: [
        {
          role: "user",
          content: [
            { type: "text", text: prompt },
            { type: "image_url", image_url: { url: imageUrl } },
          ],
        },
      ],
      max_tokens: config.nemotronMaxTokens,
      reasoning_budget: config.nemotronReasoningBudget,
      temperature: config.nemotronTemperature,
      top_p: 0.95,
      stream: true,
    };
  }

  async function describeSingleImage(
    rawUrl: string,
    contextText: string,
    signal: AbortSignal,
    opts: { targetModel?: string; source?: "bridge" | "benchmark"; skipCache?: boolean } = {},
  ): Promise<{ description: string; visionModel: VisionModelId; durationMs: number; cacheHit: boolean }> {
    if (!invokeFn) {
      throw new UpstreamError(503, "Executor de visão não configurado.");
    }
    const source = opts.source ?? "bridge";
    const parsedData = parseDataUrl(rawUrl);
    const approxBytes = parsedData?.approxBytes;
    const cacheKey = Bun.hash(`${rawUrl}\0${contextText.slice(0, 300)}\0${config.visionPrompt}`).toString(36);

    if (!opts.skipCache && config.cacheEnabled && config.cacheTtlMs > 0) {
      const hit = cache.get(cacheKey);
      if (hit && nowFn() < hit.expiresAt) {
        recordOutcome({
          vision_model: hit.model,
          target_model: opts.targetModel,
          source,
          decision_reason: "cache",
          ok: true,
          cache_hit: true,
          duration_ms: 0,
          image_bytes: approxBytes,
          output_chars: hit.text.length,
        });
        return { description: hit.text, visionModel: hit.model, durationMs: 0, cacheHit: true };
      }
      if (hit) cache.delete(cacheKey);

      const pending = inflightDescriptions.get(cacheKey);
      if (pending) return await pending;
    }

    const task = (async () => {
      const enabledAvailable = config.models.filter(m => isAvailableFn(m));
      if (!enabledAvailable.length) {
        throw new UpstreamError(503, "Nenhum modelo de visão configurado está disponível nas conexões ativas.");
      }

      const prefilterEligible = enabledAvailable.filter(m => {
        if (m === "google/paligemma" && parsedData && parsedData.base64.length > visionAdapters["google/paligemma"].maxBase64Chars) {
          return false;
        }
        return true;
      });
      const plan = planModels(prefilterEligible.length ? prefilterEligible : enabledAvailable);
      let lastError: unknown;
      let failoverFrom: VisionModelId | undefined;
      let skipReason: string | undefined;

      for (const candidate of plan) {
        if (signal.aborted) throw new UpstreamError(499, "O cliente cancelou a requisição.");
        const resolved = await resolveUrlForModel(candidate.model, rawUrl, signal);
        if (!resolved.url) {
          skipReason = resolved.ineligibleReason;
          failoverFrom ??= candidate.model;
          continue;
        }
        const payload = buildVisionPayload(candidate.model, resolved.url, contextText);
        const attemptController = new AbortController();
        const attemptSignal = AbortSignal.any([signal, attemptController.signal]);
        const timeoutTimer = setTimeout(() => attemptController.abort(new UpstreamError(504, `Timeout no modelo de visão ${candidate.model}.`)), config.timeoutMs);
        (timeoutTimer as any).unref?.();
        const startedAt = nowFn();
        const stats = statsFor(candidate.model);
        stats.inFlight++;
        notify();
        try {
          const result = await invokeFn!(candidate.model, payload, attemptSignal);
          const text = result.text.trim();
          if (!text) {
            throw new UpstreamError(502, `O modelo de visão ${candidate.model} retornou descrição vazia.`);
          }
          const durationMs = Math.max(1, Math.round(result.durationMs || (nowFn() - startedAt)));
          const reason = source === "benchmark"
            ? "benchmark"
            : failoverFrom
              ? (skipReason ? "oversize_fallback" : "failover")
              : candidate.reason;
          recordOutcome({
            vision_model: candidate.model,
            target_model: opts.targetModel,
            account: result.account,
            transport: result.transport,
            source,
            decision_reason: reason,
            ok: true,
            ttft_ms: result.ttftMs,
            duration_ms: durationMs,
            image_bytes: resolved.approxBytes ?? approxBytes,
            output_chars: text.length,
            failover_from: failoverFrom,
          });
          if (!opts.skipCache && config.cacheEnabled && config.cacheTtlMs > 0) {
            if (cache.size >= MAX_CACHE_ENTRIES) {
              const oldestKey = cache.keys().next().value;
              if (oldestKey !== undefined) cache.delete(oldestKey);
            }
            cache.set(cacheKey, {
              text,
              model: candidate.model,
              durationMs,
              expiresAt: nowFn() + config.cacheTtlMs,
            });
          }
          return {
            description: text,
            visionModel: candidate.model,
            durationMs,
            cacheHit: false,
          };
        } catch (error) {
          if (signal.aborted) throw error;
          const actualError = attemptSignal.aborted && attemptSignal.reason instanceof Error
            ? attemptSignal.reason
            : error;
          lastError = actualError;
          const durationMs = Math.max(1, nowFn() - startedAt);
          const failure = classify(actualError);
          const timedOut = actualError instanceof UpstreamError && actualError.status === 504;
          const message = (actualError instanceof Error ? actualError.message : String(actualError)).split("\n")[0];
          recordOutcome({
            vision_model: candidate.model,
            target_model: opts.targetModel,
            source,
            decision_reason: source === "benchmark" ? "benchmark" : failoverFrom ? "failover" : candidate.reason,
            ok: false,
            timed_out: timedOut || failure === "stall",
            failure_kind: failure,
            duration_ms: durationMs,
            image_bytes: resolved.approxBytes ?? approxBytes,
            failover_from: failoverFrom,
          }, message);
          failoverFrom = candidate.model;
        } finally {
          clearTimeout(timeoutTimer);
          stats.inFlight = Math.max(0, stats.inFlight - 1);
          notify();
        }
      }

      if (lastError) throw lastError;
      throw new UpstreamError(422, skipReason || "Nenhum modelo de visão aceitou a imagem.");
    })();

    if (!opts.skipCache && config.cacheEnabled && config.cacheTtlMs > 0) {
      inflightDescriptions.set(cacheKey, task);
      void task.finally(() => {
        if (inflightDescriptions.get(cacheKey) === task) inflightDescriptions.delete(cacheKey);
      }).catch(() => {});
    }
    return await task;
  }

  function getModelPolicy(model: Model): VisionModelPolicy {
    return config.modelOverrides[model] ?? "auto";
  }

  function needsBridge(model: Model, supportsNativeVision: boolean | undefined): boolean {
    if (!config.enabled || supportsNativeVision === true) return false;
    const policy = getModelPolicy(model);
    if (policy === "native") return false;
    if (policy === "bridge") return true;
    return supportsNativeVision === false;
  }

  async function bridgeMessages(
    targetModel: Model,
    messages: Json[],
    signal: AbortSignal,
  ): Promise<{ messages: Json[]; describedImages: number; cacheHits: number; totalVisionMs: number }> {
    if (!hasImagesInMessages(messages)) {
      return { messages, describedImages: 0, cacheHits: 0, totalVisionMs: 0 };
    }

    type ImageTask = {
      msgIndex: number;
      partIndex: number;
      rawUrl: string;
      contextText: string;
    };
    const tasks: ImageTask[] = [];
    for (let msgIndex = 0; msgIndex < messages.length; msgIndex++) {
      const msg = messages[msgIndex];
      if (!msg || !Array.isArray(msg.content)) continue;
      const contextText = msg.content
        .filter((part: Json) => part?.type === "text" && typeof part.text === "string")
        .map((part: Json) => part.text)
        .join(" ")
        .trim();
      for (let partIndex = 0; partIndex < msg.content.length; partIndex++) {
        const rawUrl = extractImageUrl(msg.content[partIndex]);
        if (rawUrl) tasks.push({ msgIndex, partIndex, rawUrl, contextText });
      }
    }

    if (!tasks.length) {
      return { messages, describedImages: 0, cacheHits: 0, totalVisionMs: 0 };
    }

    const results = new Array<{ description: string; visionModel: VisionModelId; durationMs: number; cacheHit: boolean }>(tasks.length);
    const limit = Math.max(1, Math.min(config.maxConcurrentImages, tasks.length));
    let nextTask = 0;
    const started = nowFn();
    await Promise.all(Array.from({ length: limit }, async () => {
      while (nextTask < tasks.length) {
        const idx = nextTask++;
        const item = tasks[idx]!;
        results[idx] = await describeSingleImage(item.rawUrl, item.contextText, signal, {
          targetModel,
          source: "bridge",
        });
      }
    }));

    let hits = 0;
    const byMsg = new Map<number, Map<number, (typeof results)[number]>>();
    for (let i = 0; i < tasks.length; i++) {
      if (results[i]!.cacheHit) hits++;
      let perPart = byMsg.get(tasks[i]!.msgIndex);
      if (!perPart) {
        perPart = new Map();
        byMsg.set(tasks[i]!.msgIndex, perPart);
      }
      perPart.set(tasks[i]!.partIndex, results[i]!);
    }

    const keepOriginal = config.keepOriginalImageWithDescription;
    const transformed = messages.map((msg, msgIndex) => {
      const replacements = byMsg.get(msgIndex);
      if (!replacements || !Array.isArray(msg.content)) return msg;
      const newParts: Json[] = [];
      for (let partIndex = 0; partIndex < msg.content.length; partIndex++) {
        const original = msg.content[partIndex];
        const desc = replacements.get(partIndex);
        if (!desc) {
          newParts.push(original);
          continue;
        }
        const tag = desc.cacheHit
          ? `[Descrição da imagem (${desc.visionModel}, cache)]`
          : `[Descrição da imagem (${desc.visionModel}, ${desc.durationMs}ms)]`;
        newParts.push({ type: "text", text: `${tag}\n${desc.description}` });
        if (keepOriginal) {
          newParts.push(original);
        }
      }
      const allText = newParts.every(part => part?.type === "text" && typeof part.text === "string");
      return {
        ...msg,
        content: allText ? newParts.map(part => part.text).join("\n\n") : newParts,
      };
    });

    return {
      messages: transformed,
      describedImages: tasks.length,
      cacheHits: hits,
      totalVisionMs: nowFn() - started,
    };
  }

  async function benchmark(
    requestedModels?: VisionModelId[],
    opts: { imageUrl?: string; prompt?: string; signal?: AbortSignal } = {},
  ) {
    if (benchmarkRunning) {
      throw new UpstreamError(409, "Já existe um teste de latência de visão em andamento.");
    }
    if (!invokeFn) {
      throw new UpstreamError(503, "Executor de visão não configurado.");
    }
    const candidates = (requestedModels?.length ? requestedModels : config.models).filter(m => isAvailableFn(m));
    if (!candidates.length) {
      throw new UpstreamError(503, "Nenhum modelo de visão disponível para teste.");
    }
    benchmarkRunning = true;
    notify();
    const results: {
      model: VisionModelId;
      ok: boolean;
      ttft_ms: number | null;
      duration_ms: number;
      account?: string;
      transport?: string;
      preview?: string;
      error?: string;
    }[] = [];
    const testUrl = opts.imageUrl || SAMPLE_BENCHMARK_IMAGE_DATA_URL;
    const signal = opts.signal ?? new AbortController().signal;
    try {
      for (const model of candidates) {
        const resolved = await resolveUrlForModel(model, testUrl, signal);
        if (!resolved.url) {
          results.push({
            model,
            ok: false,
            ttft_ms: null,
            duration_ms: 0,
            error: resolved.ineligibleReason || "Imagem incompatível.",
          });
          continue;
        }
        const payload = buildVisionPayload(model, resolved.url, opts.prompt ?? "Descreva brevemente esta imagem de teste.");
        const attemptController = new AbortController();
        const attemptSignal = AbortSignal.any([signal, attemptController.signal]);
        const timer = setTimeout(() => attemptController.abort(new UpstreamError(504, `Timeout no modelo de visão ${model}.`)), config.timeoutMs);
        (timer as any).unref?.();
        const startedAt = nowFn();
        const stats = statsFor(model);
        stats.inFlight++;
        notify();
        try {
          const res = await invokeFn(model, payload, attemptSignal);
          const durationMs = Math.max(1, Math.round(res.durationMs || (nowFn() - startedAt)));
          recordOutcome({
            vision_model: model,
            account: res.account,
            transport: res.transport,
            source: "benchmark",
            decision_reason: "benchmark",
            ok: true,
            ttft_ms: res.ttftMs,
            duration_ms: durationMs,
            image_bytes: resolved.approxBytes,
            output_chars: res.text.length,
          });
          results.push({
            model,
            ok: true,
            ttft_ms: res.ttftMs ?? null,
            duration_ms: durationMs,
            account: res.account,
            transport: res.transport,
            preview: res.text.trim().slice(0, 140),
          });
        } catch (error) {
          const actualError = attemptSignal.aborted && attemptSignal.reason instanceof Error
            ? attemptSignal.reason
            : error;
          const durationMs = Math.max(1, nowFn() - startedAt);
          const failure = classify(actualError);
          const message = (actualError instanceof Error ? actualError.message : String(actualError)).split("\n")[0];
          recordOutcome({
            vision_model: model,
            source: "benchmark",
            decision_reason: "benchmark",
            ok: false,
            timed_out: (actualError instanceof UpstreamError && actualError.status === 504) || failure === "stall",
            failure_kind: failure,
            duration_ms: durationMs,
            image_bytes: resolved.approxBytes,
          }, message);
          results.push({
            model,
            ok: false,
            ttft_ms: null,
            duration_ms: durationMs,
            error: message,
          });
          if (signal.aborted) break;
        } finally {
          clearTimeout(timer);
          stats.inFlight = Math.max(0, stats.inFlight - 1);
          notify();
        }
      }
      return results;
    } finally {
      benchmarkRunning = false;
      notify();
    }
  }

  function snapshot(now = nowFn()): VisionSnapshot {
    const eligible = config.models.filter(m => isAvailableFn(m));
    const metrics = computeMetrics(eligible.length ? eligible : allVisionModels, now);
    const activeEligible = eligible.filter(m => metrics.get(m)!.circuit !== "open");
    const leaderPool = activeEligible.length ? activeEligible : eligible;
    const leader = leaderPool.length
      ? [...leaderPool].sort((a, b) =>
        config.strategy === "fastest"
          ? metrics.get(a)!.effectiveLatencyMs - metrics.get(b)!.effectiveLatencyMs
          : metrics.get(b)!.score - metrics.get(a)!.score)[0]!
      : null;

    let totalInFlight = 0;
    let sumSamples = 0;
    let sumSuccesses = 0;
    let sumFailures = 0;
    const avgDurations: number[] = [];
    const avgTtfts: number[] = [];

    const visionModels: VisionModelSnapshot[] = allVisionModels.map(model => {
      const spec = visionAdapters[model];
      const stats = statsFor(model);
      const calc = metrics.get(model)!;
      const durations = stats.window.filter(s => s.ok).map(s => s.durationMs);
      totalInFlight += stats.inFlight;
      sumSamples += stats.samples;
      sumSuccesses += stats.successes;
      sumFailures += stats.failures;
      if (stats.durationEwmaMs !== undefined) avgDurations.push(stats.durationEwmaMs);
      if (stats.ttftEwmaMs !== undefined) avgTtfts.push(stats.ttftEwmaMs);
      return {
        model,
        label: spec.label,
        endpoint: spec.endpoint,
        transport_kind: spec.transport,
        enabled: config.models.includes(model),
        available: isAvailableFn(model),
        in_flight: stats.inFlight,
        leader: leader === model,
        circuit: calc.circuit,
        cooldown_remaining_ms: calc.circuit === "open" ? Math.max(0, stats.cooldownUntil - now) : 0,
        max_base64_chars: "maxBase64Chars" in spec ? spec.maxBase64Chars : null,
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
        duration_ewma_ms: stats.durationEwmaMs !== undefined ? Math.round(stats.durationEwmaMs) : null,
        duration_p50_ms: percentile(durations, 0.5),
        duration_p95_ms: percentile(durations, 0.95),
        last_measured_at: stats.lastMeasuredAt ? new Date(stats.lastMeasuredAt).toISOString() : null,
        last_error: stats.lastError ?? null,
      };
    });

    const targetModels: TargetModelVisionSnapshot[] = allModels.map(model => {
      const meta = metadataByTarget.get(model);
      const policy = getModelPolicy(model);
      const supportsVision = resolveSupportsVision(model, meta?.supportsVision);
      const bridge = needsBridge(model, supportsVision);
      return {
        model,
        context_length: meta?.contextLength ?? null,
        parameters: meta?.parameters ?? null,
        input_modalities: meta?.inputModalities ?? [],
        output_modalities: meta?.outputModalities ?? [],
        supports_vision: supportsVision ?? null,
        policy,
        effective_mode: bridge ? "bridge" : "native",
      };
    });

    const history: VisionHistoryPoint[] = [...recent].reverse().slice(-80).map(entry => ({
      at: entry.at,
      vision_model: entry.vision_model,
      ok: entry.ok,
      cache_hit: entry.cache_hit,
      ttft_ms: entry.ttft_ms,
      duration_ms: entry.duration_ms,
    }));

    return {
      config: { ...config, models: [...config.models], modelOverrides: { ...config.modelOverrides } },
      benchmark_running: benchmarkRunning,
      metadata_updated_at: metadataUpdatedAt,
      summary: {
        enabled: config.enabled,
        leader,
        in_flight: totalInFlight,
        avg_duration_ms: avgDurations.length
          ? Math.round(avgDurations.reduce((a, b) => a + b, 0) / avgDurations.length)
          : null,
        avg_ttft_ms: avgTtfts.length
          ? Math.round(avgTtfts.reduce((a, b) => a + b, 0) / avgTtfts.length)
          : null,
        success_rate_pct: sumSamples ? Number(((sumSuccesses / sumSamples) * 100).toFixed(1)) : null,
        total_calls: totalCalls,
        cache_hits: cacheHits,
        cache_entries: cache.size,
        failovers: failoverCount,
        failures: sumFailures,
      },
      vision_models: visionModels,
      target_models: targetModels,
      recent: [...recent],
      history,
    };
  }

  function notify() {
    if (!subscribers.size) return;
    const snap = snapshot();
    for (const listener of [...subscribers]) {
      try {
        listener(snap);
      } catch {
        subscribers.delete(listener);
      }
    }
  }

  return {
    getConfig: () => ({ ...config, models: [...config.models], modelOverrides: { ...config.modelOverrides } }),
    setInvoker(fn: VisionInvokeFn) {
      invokeFn = fn;
    },
    configure(patch: unknown) {
      config = validateVisionConfig(patch, config);
      state?.saveVisionConfig?.(config);
      notify();
      return config;
    },
    updateTargetMetadata(model: Model, meta: ModelMetadata) {
      const prev = metadataByTarget.get(model);
      if (prev && JSON.stringify(prev) === JSON.stringify(meta)) return;
      metadataByTarget.set(model, meta);
      metadataUpdatedAt = new Date(nowFn()).toISOString();
      notify();
    },
    getTargetMetadata: (model: Model) => metadataByTarget.get(model),
    getModelPolicy,
    needsBridge,
    bridgeMessages,
    describeSingleImage,
    benchmark,
    resetMetrics() {
      for (const m of allVisionModels) statsByModel.set(m, emptyStats());
      recent = [];
      totalCalls = 0;
      cacheHits = 0;
      failoverCount = 0;
      callsSinceProbe = 0;
      state?.resetVisionOutcomes?.();
      notify();
    },
    resetCircuit(model?: VisionModelId) {
      const targets = model ? [model] : allVisionModels;
      for (const target of targets) {
        const stats = statsFor(target);
        stats.consecutiveFailures = 0;
        stats.cooldownUntil = 0;
        stats.circuitOpenedOnce = false;
        stats.lastError = undefined;
      }
      notify();
    },
    clearCache() {
      cache.clear();
      notify();
    },
    subscribe(listener: (snap: VisionSnapshot) => void) {
      subscribers.add(listener);
      return () => {
        subscribers.delete(listener);
      };
    },
    notify,
    snapshot,
  };
}
