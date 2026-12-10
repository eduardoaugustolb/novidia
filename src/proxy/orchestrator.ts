import type { openDashboardState, OrchestratorOutcomeRecord, OrchestratorOutcomeRow } from "../dashboard-state";
import { adapters, allModels, type Model } from "../models";
import type { Failure } from "./failures";
import { hasImagesInMessages } from "./vision";

export type OrchestratorStrategy = "balanced" | "fastest" | "reliable";
export type WaiterTaskKind = "planning" | "coding" | "extreme";

export type WaiterRouting = {
  planning: Model[];
  coding: Model[];
  extreme: Model[];
};

export type RequestTaskClassification = {
  task: WaiterTaskKind;
  reason: string;
  hasImages: boolean;
};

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
  waiterEnabled: boolean;
  waiterRouting: WaiterRouting;
  extremeContextChars: number;
  autoEscalateOnError: boolean;
};

export type OrchestratorDecisionReason =
  | OrchestratorStrategy
  | "waiter"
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
  task?: WaiterTaskKind;
  taskReason?: string;
  hasImages?: boolean;
};

export type OrchestratorPlanContext = {
  task?: WaiterTaskKind;
  reason?: string;
  hasImages?: boolean;
  body?: unknown;
  headers?: Headers | Record<string, string | undefined>;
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
  task_kind: string | null;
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
const WAITER_TASKS: readonly WaiterTaskKind[] = ["planning", "coding", "extreme"];
const CODING_TOOLS = new Set([
  "edit_file",
  "write_file",
  "run_command",
  "bash",
  "delete_file",
  "move_file",
  "apply_patch",
  "create_directory",
  "edit",
  "write",
]);
const ERROR_PATTERN = /\b(error|exception|traceback|panic|failed|stack trace|segfault|enoent|econnrefused|syntaxerror|typeerror|referenceerror|exit code [1-9]\d*|compilation failed|cargo error|test failed|rust_backtrace)\b/i;
const EXTREME_MARKER_PATTERN = /\b(deep debug(ging)?|security audit|auditoria de seguran[çc]a|reverse engineer(ing)?|engenharia reversa|complex concurrency|concorr[êe]ncia complexa|algorithmic design|design algor[íi]tmico|multi-file[\w\s-]*refactor|refator[aã][çc][ãa]o[\w\s-]*m[úu]ltiplos arquivos|deadlock|race condition|memory leak|exploit|vulnerability scan)\b/i;
const CODE_BLOCK_PATTERN = /```[\s\S]*?```/;
const DIFF_HUNK_PATTERN = /^(?:@@\s*-\d+|\+\+\+\s+\S|---\s+\S|diff --git )/m;
const FILE_PATH_PATTERN = /(?:^|[\s`'"(])(?:(?:[\w.-]+\/)+[\w.-]+\.[a-z0-9]{1,8}|[\w-]+\.(?:ts|tsx|js|jsx|rs|py|go|toml|sql|sh|css|html|json|ya?ml|c|cpp|h))\b/i;
const CODING_VERB_PATTERN = /\b(implement|implementar|fix|corrigir|consertar|editar|edit|refactor|refatorar|compilar|compile|debug|patch|escrever c[óo]digo|write code|add method|adicionar m[ée]todo)\b/i;
const CODING_KEYWORD_PATTERN = /\b(implement|implementar|fix|corrigir|consertar|criar|create|editar|edit|refactor|refatorar|test|testar|bug|fun[çc][ãa]o|function|endpoint|compilar|compile|cargo|typescript|rust|patch|debug)\b/i;
const PLANNING_INTENT_PATTERN = /\b(plan|planej\w*|architecture|arquitetura|brainstorm\w*|design|explain|explicar|explique|summarize|resumir|review|revisar|docs|documenta[çc][ãa]o|compare|comparar|what is|o que [ée]|how does|como funciona)\b/i;

export const defaultWaiterRouting = (): WaiterRouting => ({
  // Planejamento e tarefas complexas: kimi; implementações rápidas: inkling.
  // glm é o fallback geral e minimax cobre quando o glm estiver instável.
  planning: ["moonshotai/kimi-k3.1-pro", "z-ai/glm-5.3-flash", "minimaxai/minimax-m3.1-flash"],
  coding: ["thinkingmachines/inkling-2-mini", "z-ai/glm-5.3-flash", "minimaxai/minimax-m3.1-flash"],
  extreme: ["moonshotai/kimi-k3.1-pro", "z-ai/glm-5.3-flash", "minimaxai/minimax-m3.1-flash"],
});

function cloneWaiterRouting(routing: WaiterRouting): WaiterRouting {
  return {
    planning: [...routing.planning],
    coding: [...routing.coding],
    extreme: [...routing.extreme],
  };
}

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
  waiterEnabled: true,
  waiterRouting: defaultWaiterRouting(),
  extremeContextChars: 48_000,
  autoEscalateOnError: true,
});

function clampInt(value: unknown, label: string, min: number, max: number): number {
  if (typeof value !== "number" || !Number.isSafeInteger(value) || value < min || value > max) {
    throw new Error(`${label} deve ser um inteiro entre ${min} e ${max}.`);
  }
  return value;
}

function validateModelList(value: unknown, label: string): Model[] {
  if (!Array.isArray(value)) throw new Error(`${label} deve ser um array.`);
  const unique: Model[] = [];
  for (const item of value) {
    if (typeof item !== "string" || !Object.hasOwn(adapters, item)) {
      throw new Error(`Modelo desconhecido no orquestrador: ${String(item)}.`);
    }
    if (!unique.includes(item as Model)) unique.push(item as Model);
  }
  if (!unique.length) throw new Error(`${label} deve conter pelo menos um modelo.`);
  return unique;
}

export function validateOrchestratorConfig(
  patch: unknown,
  current: OrchestratorConfig = defaultOrchestratorConfig(),
): OrchestratorConfig {
  if (!patch || typeof patch !== "object" || Array.isArray(patch)) {
    throw new Error("Configuração do orquestrador inválida.");
  }
  const input = patch as Record<string, unknown>;
  const next: OrchestratorConfig = {
    ...current,
    models: [...current.models],
    waiterRouting: cloneWaiterRouting(current.waiterRouting),
  };

  if (Object.hasOwn(input, "models")) {
    next.models = validateModelList(input.models, "A lista de modelos");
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
  if (Object.hasOwn(input, "waiterEnabled")) {
    if (typeof input.waiterEnabled !== "boolean") {
      throw new Error("waiterEnabled deve ser um booleano.");
    }
    next.waiterEnabled = input.waiterEnabled;
  }
  if (Object.hasOwn(input, "autoEscalateOnError")) {
    if (typeof input.autoEscalateOnError !== "boolean") {
      throw new Error("autoEscalateOnError deve ser um booleano.");
    }
    next.autoEscalateOnError = input.autoEscalateOnError;
  }
  if (Object.hasOwn(input, "extremeContextChars")) {
    next.extremeContextChars = clampInt(input.extremeContextChars, "Limite de contexto extremo (chars)", 1_000, 2_000_000);
  }
  if (Object.hasOwn(input, "waiterRouting")) {
    if (!input.waiterRouting || typeof input.waiterRouting !== "object" || Array.isArray(input.waiterRouting)) {
      throw new Error("waiterRouting deve ser um objeto com tiers planning, coding e extreme.");
    }
    const routingInput = input.waiterRouting as Record<string, unknown>;
    for (const tier of WAITER_TASKS) {
      if (Object.hasOwn(routingInput, tier)) {
        next.waiterRouting[tier] = validateModelList(routingInput[tier], `waiterRouting.${tier}`);
      }
    }
  }
  return next;
}

function getHeaderCaseInsensitive(
  headers: Headers | Record<string, string | undefined> | undefined,
  name: string,
): string | undefined {
  if (!headers) return undefined;
  if (headers instanceof Headers) return headers.get(name) ?? undefined;
  const target = name.toLowerCase();
  for (const [key, value] of Object.entries(headers)) {
    if (key.toLowerCase() === target && typeof value === "string") return value;
  }
  return undefined;
}

function extractMessageText(content: unknown): string {
  if (typeof content === "string") return content;
  if (!Array.isArray(content)) return "";
  const parts: string[] = [];
  for (const part of content) {
    if (typeof part === "string") {
      parts.push(part);
    } else if (part && typeof part === "object") {
      const record = part as Record<string, unknown>;
      if (typeof record.text === "string") parts.push(record.text);
      else if (typeof record.content === "string") parts.push(record.content);
    }
  }
  return parts.join("\n");
}

function detectImages(messages: unknown[]): boolean {
  if (hasImagesInMessages(messages)) return true;
  for (const item of messages) {
    if (!item || typeof item !== "object") continue;
    const content = (item as Record<string, unknown>).content;
    if (!Array.isArray(content)) continue;
    for (const part of content) {
      if (!part || typeof part !== "object") continue;
      const type = String((part as Record<string, unknown>).type ?? "").toLowerCase();
      if (type === "image" || type === "input_image" || type === "image_url") return true;
    }
  }
  return false;
}

function extractToolNames(msg: Record<string, unknown>): string[] {
  const names: string[] = [];
  if (typeof msg.name === "string" && msg.name.trim()) names.push(msg.name.trim().toLowerCase());
  if (Array.isArray(msg.tool_calls)) {
    for (const call of msg.tool_calls) {
      if (!call || typeof call !== "object") continue;
      const record = call as Record<string, unknown>;
      const fn = record.function && typeof record.function === "object"
        ? (record.function as Record<string, unknown>).name
        : undefined;
      const name = typeof fn === "string" ? fn : typeof record.name === "string" ? record.name : "";
      if (name.trim()) names.push(name.trim().toLowerCase());
    }
  }
  if (Array.isArray(msg.content)) {
    for (const part of msg.content) {
      if (!part || typeof part !== "object") continue;
      const block = part as Record<string, unknown>;
      if (block.type === "tool_use" && typeof block.name === "string" && block.name.trim()) {
        names.push(block.name.trim().toLowerCase());
      }
    }
  }
  return names;
}

function messageHasToolError(msg: Record<string, unknown>): boolean {
  if (msg.is_error === true) return true;
  if (Array.isArray(msg.content)) {
    for (const part of msg.content) {
      if (!part || typeof part !== "object") continue;
      const block = part as Record<string, unknown>;
      if (block.type === "tool_result") {
        if (block.is_error === true) return true;
        if (ERROR_PATTERN.test(extractMessageText(block.content))) return true;
      }
    }
  }
  const role = String(msg.role ?? "").toLowerCase();
  if (role === "tool" || role === "assistant") {
    return ERROR_PATTERN.test(extractMessageText(msg.content));
  }
  return false;
}

export function classifyRequestTask(
  body: unknown,
  headers?: Headers | Record<string, string | undefined>,
  options: { extremeContextChars?: number; autoEscalateOnError?: boolean } = {},
): RequestTaskClassification {
  const extremeContextChars = options.extremeContextChars ?? 48_000;
  const autoEscalateOnError = options.autoEscalateOnError ?? true;
  const bodyObj = body && typeof body === "object" && !Array.isArray(body)
    ? (body as Record<string, unknown>)
    : {};
  const messages = Array.isArray(bodyObj.messages) ? bodyObj.messages : [];
  const hasImages = detectImages(messages);

  const headerTask = getHeaderCaseInsensitive(headers, "x-novidia-task-kind")?.trim().toLowerCase();
  if (headerTask && WAITER_TASKS.includes(headerTask as WaiterTaskKind)) {
    return {
      task: headerTask as WaiterTaskKind,
      reason: "header:x-novidia-task-kind",
      hasImages,
    };
  }

  const serializedChars = JSON.stringify(messages).length
    + (typeof bodyObj.system === "string"
      ? bodyObj.system.length
      : bodyObj.system ? JSON.stringify(bodyObj.system).length : 0);
  if (serializedChars >= extremeContextChars) {
    return { task: "extreme", reason: "context_chars", hasImages };
  }

  if (messages.length >= 16) {
    return { task: "extreme", reason: "conversation_depth", hasImages };
  }

  const recentTail = messages.slice(-8);
  if (autoEscalateOnError) {
    let errorTurns = 0;
    let toolOrAssistantTurns = 0;
    let hasHardToolFailure = false;
    for (const item of recentTail) {
      if (!item || typeof item !== "object") continue;
      const msg = item as Record<string, unknown>;
      const role = String(msg.role ?? "").toLowerCase();
      if (role === "tool" || role === "assistant") toolOrAssistantTurns++;
      if (messageHasToolError(msg)) {
        errorTurns++;
        const text = extractMessageText(msg.content);
        if (msg.is_error === true || /\b(traceback|panic|rust_backtrace|exit code [1-9]\d*|compilation failed)\b/i.test(text)) {
          hasHardToolFailure = true;
        }
      }
    }
    if (errorTurns >= 2 || (hasHardToolFailure && toolOrAssistantTurns >= 2)) {
      return { task: "extreme", reason: "error_retry_loop", hasImages };
    }
  }

  const userMessages = messages
    .filter((item): item is Record<string, unknown> => Boolean(item && typeof item === "object" && (item as Record<string, unknown>).role === "user"));
  const latestUserText = userMessages.length
    ? extractMessageText(userMessages[userMessages.length - 1].content).trim()
    : "";
  const recentUserText = userMessages.slice(-2).map(m => extractMessageText(m.content)).join("\n");

  if (EXTREME_MARKER_PATTERN.test(recentUserText)) {
    return { task: "extreme", reason: "extreme_complexity", hasImages };
  }

  for (const item of messages.slice(-10)) {
    if (!item || typeof item !== "object") continue;
    const names = extractToolNames(item as Record<string, unknown>);
    if (names.some(name => CODING_TOOLS.has(name))) {
      return { task: "coding", reason: "recent_coding_tool", hasImages };
    }
  }

  if (/^\/plan\b/i.test(latestUserText)) {
    return { task: "planning", reason: "slash_plan", hasImages };
  }

  const hasCodeOrDiff = CODE_BLOCK_PATTERN.test(latestUserText)
    || DIFF_HUNK_PATTERN.test(latestUserText)
    || FILE_PATH_PATTERN.test(latestUserText);
  if (hasCodeOrDiff) {
    return { task: "coding", reason: "code_or_file_context", hasImages };
  }

  const hasActiveCodingVerb = CODING_VERB_PATTERN.test(latestUserText);
  const hasPlanningIntent = PLANNING_INTENT_PATTERN.test(latestUserText);
  if (hasPlanningIntent && !hasActiveCodingVerb) {
    return { task: "planning", reason: "planning_intent", hasImages };
  }

  if (CODING_KEYWORD_PATTERN.test(latestUserText)) {
    return { task: "coding", reason: "coding_intent", hasImages };
  }

  return { task: "planning", reason: "default_planning", hasImages };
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
      task_kind: row.task_kind ?? null,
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

  type PlanOptions = OrchestratorPlanContext & {
    availableModels: readonly Model[];
    hasSlot?: (model: Model) => boolean;
    now?: number;
  };

  function plan(
    availableModelsOrOpts: readonly Model[] | PlanOptions,
    hasSlotArg: (model: Model) => boolean = () => true,
    nowArg = nowFn(),
    contextArg?: OrchestratorPlanContext,
  ): OrchestratorPlan {
    const isOptionsObj = !Array.isArray(availableModelsOrOpts);
    const availableModels = isOptionsObj
      ? (availableModelsOrOpts as PlanOptions).availableModels
      : (availableModelsOrOpts as readonly Model[]);
    const hasSlot = isOptionsObj ? ((availableModelsOrOpts as PlanOptions).hasSlot ?? (() => true)) : hasSlotArg;
    const now = isOptionsObj ? ((availableModelsOrOpts as PlanOptions).now ?? nowFn()) : nowArg;
    const context: OrchestratorPlanContext | undefined = isOptionsObj
      ? (availableModelsOrOpts as PlanOptions)
      : contextArg;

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

    const hasTaskContext = Boolean(context && (context.task !== undefined || context.body !== undefined));
    if (config.waiterEnabled && hasTaskContext && context) {
      const classification: RequestTaskClassification = context.task
        ? {
            task: context.task,
            reason: context.reason ?? "explicit",
            hasImages: Boolean(context.hasImages),
          }
        : classifyRequestTask(context.body, context.headers, {
            extremeContextChars: config.extremeContextChars,
            autoEscalateOnError: config.autoEscalateOnError,
          });

      const tierConfigured = [...config.waiterRouting[classification.task]];
      const visionPreferredModel: Model = "minimaxai/minimax-m3.1-flash";
      const preferVisionModel = classification.task === "planning"
        && classification.hasImages
        && eligible.includes(visionPreferredModel);
      if (preferVisionModel) {
        const idx = tierConfigured.indexOf(visionPreferredModel);
        if (idx > 0) {
          tierConfigured.splice(idx, 1);
          tierConfigured.unshift(visionPreferredModel);
        } else if (idx === -1) {
          tierConfigured.unshift(visionPreferredModel);
        }
      }

      const tierEligible: Model[] = [];
      for (const model of tierConfigured) {
        if (eligible.includes(model) && !tierEligible.includes(model)) tierEligible.push(model);
      }

      const fallbackBasis: Model[] = [];
      for (const model of [
        ...config.waiterRouting.planning,
        ...config.waiterRouting.coding,
        ...config.waiterRouting.extreme,
        ...eligible,
      ]) {
        if (eligible.includes(model) && !tierEligible.includes(model) && !fallbackBasis.includes(model)) {
          fallbackBasis.push(model);
        }
      }

      const tierActive = tierEligible.filter(model => metrics.get(model)!.circuit !== "open");
      const tierOpen = tierEligible.filter(model => metrics.get(model)!.circuit === "open");
      const otherActive = fallbackBasis.filter(model => metrics.get(model)!.circuit !== "open");
      const otherOpen = fallbackBasis.filter(model => metrics.get(model)!.circuit === "open");

      const rankTierActive = (list: Model[]): Model[] => {
        if (preferVisionModel && list.includes(visionPreferredModel)) {
          const rest = sortByScore(list.filter(model => model !== visionPreferredModel));
          return [visionPreferredModel, ...rest];
        }
        return sortByScore(list);
      };

      const rankedTierActive = rankTierActive(tierActive);
      const rankedOtherActive = sortByScore(otherActive);
      const rankedTierOpen = sortOpenByCooldown(tierOpen);
      const rankedOtherOpen = sortOpenByCooldown(otherOpen);

      let primary: Model;
      let primaryReason: OrchestratorDecisionReason;
      if (rankedTierActive.length) {
        const probeCandidates = rankedTierActive
          .map(model => ({ model, info: benchInfo(model, now) }))
          .filter(item => item.info.needsBench && (item.info.reason === "recovery" || rankedTierActive.length > 1));
        if (config.exploreEvery > 0 && requestsSinceLastProbe >= config.exploreEvery && probeCandidates.length) {
          probeCandidates.sort((a, b) => {
            const rankReason = (r: string | null) => r === "recovery" ? 0 : r === "cold" ? 1 : 2;
            return rankReason(a.info.reason) - rankReason(b.info.reason)
              || (hasSlot(b.model) ? 1 : 0) - (hasSlot(a.model) ? 1 : 0)
              || (statsFor(a.model).lastMeasuredAt ?? 0) - (statsFor(b.model).lastMeasuredAt ?? 0);
          });
          primary = probeCandidates[0].model;
          primaryReason = probeCandidates[0].info.reason === "recovery" ? "recovery" : "benchmark";
          requestsSinceLastProbe = 0;
        } else {
          primary = rankedTierActive[0];
          primaryReason = "waiter";
          requestsSinceLastProbe++;
        }
      } else if (rankedOtherActive.length) {
        primary = rankedOtherActive[0];
        primaryReason = tierEligible.length ? "failover" : "waiter";
        requestsSinceLastProbe++;
      } else {
        const allOpen = [...rankedTierOpen, ...rankedOtherOpen];
        primary = allOpen[0];
        primaryReason = "fallback_open";
      }

      const restTierActive = rankedTierActive.filter(model => model !== primary);
      const restOtherActive = rankedOtherActive.filter(model => model !== primary);
      const restTierOpen = rankedTierOpen.filter(model => model !== primary);
      const restOtherOpen = rankedOtherOpen.filter(model => model !== primary);

      const ordered: OrchestratorCandidate[] = [
        {
          model: primary,
          reason: primaryReason,
          score: metrics.get(primary)!.score,
          circuit: metrics.get(primary)!.circuit,
        },
        ...[...restTierActive, ...restOtherActive].map(model => ({
          model,
          reason: "failover" as const,
          score: metrics.get(model)!.score,
          circuit: metrics.get(model)!.circuit,
        })),
        ...[...restTierOpen, ...restOtherOpen].map(model => ({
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
        task: classification.task,
        taskReason: classification.reason,
        hasImages: classification.hasImages,
      };
    }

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
      task_kind: input.task_kind ?? null,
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
      config: { ...config, models: [...config.models], waiterRouting: cloneWaiterRouting(config.waiterRouting) },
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
    getConfig: () => ({ ...config, models: [...config.models], waiterRouting: cloneWaiterRouting(config.waiterRouting) }),
    configure,
    plan,
    recordOutcome,
    recordRequestResolution,
    resetMetrics,
    resetCircuit,
    snapshot,
  };
}
