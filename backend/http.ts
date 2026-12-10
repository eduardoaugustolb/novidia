import type { BrowserContext } from "playwright";
import type { Server } from "bun";
import {
  adapters, allModels, defaultModel, isOrchestratorModel, isVisionModelId, orchestratorModel, resolveSupportsVision, selectRequestedModel,
  type AnyModel, type Model, type RequestedModel, type VisionModelId,
} from "./models";
import { createModelMetadataLookup, type ModelMetadata } from "./model-metadata";
import type { openDashboardState } from "./dashboard-state";
import type { AccountIdentity } from "./playground/account";
import { createBackendHub, type BackendHub, type BackendHubOptions, type BackendWsData } from "./backend-hub";
import { estimateTokens, type ItemKind, type TelemetryRun } from "./telemetry";
import { createResourceMonitor, type RuntimeAccountSnapshot, type RuntimePoolSnapshot } from "./resources";
import { buildBenchmarkSnapshot, type BenchmarkFilter } from "./proxy/benchmarks";
import {
  defaultTransportOrder, GLM_DEFAULT_MIN_OUTPUT_TOKENS, integer, liveSettings,
  printConfiguration, readEnvironmentSetting, transportModes, transportOrders, type Configuration, type SettingsReader, type TransportMode, type TransportOrder,
} from "./proxy/config";
import { BusyError, classify, ModelCircuitError, OrchestratorTimeoutError, UpstreamError, defaults, type Failure } from "./proxy/failures";
import { createFlights } from "./proxy/flights";
import { optimizeContextMessages, sanitizeToolMessages } from "./proxy/context";
import { createRunner, type PendingToolCall, type RunMetrics, type RunOptions } from "./proxy/generation";
import { Gate } from "./proxy/gate";
import { loadKeyInventory, planKeySync, type KeyInventory } from "./proxy/keys";
import { createLiveChatStore, type LiveChatStreamEvent } from "./proxy/live-chats";
import { createOrchestrator, type OrchestratorConfig, type OrchestratorDecisionReason, type WaiterTaskKind } from "./proxy/orchestrator";
import { countImagesInMessages, createVisionManager, extractImageUrl, hasImagesInMessages, moveToolImagesToUser, type VisionConfig, type VisionSnapshot } from "./proxy/vision";
import { ClaudeStream, claudeMessage, claudeRequest, errorFrame, errorResponse, failureHeaders, object, openAIRequest, streamFailure, streamHeaders } from "./proxy/protocol";
import {
  closeSpares, createBrowser, generate, hasWarmPage, warmPage, warmPoolCapacity,
} from "./proxy/transports/playground";
import { isNvidiaApi, type BrowserSource, type ContextSource, type Json, type NvidiaApiSource, type Predict, type TimingBreakdown } from "./proxy/types";
import { identityFor, identityVariant, rotateIdentity } from "./identity";

export { loadKeyInventory, loadKeySources, parseKeysFile, planKeySync, type KeyInventory, type KeySyncPlan } from "./proxy/keys";
export { loadNvidiaApiSources } from "./proxy/transports/nvidia-api";
export { closeSpares, generate, warmPage } from "./proxy/transports/playground";
export type { BrowserSource, NvidiaApiSource, Predict, Step } from "./proxy/types";

export type HandlerOptions = {
  retry?: Partial<Record<Failure, { tries: number; base: number }>>;
  concurrency?: number;
  perModel?: number;
  accountConcurrency?: number;
  queue?: number;
  queueTimeout?: number;
  glmMinOutputTokens?: number;
  /** Origem das chaves usada pelo botão de sincronização (testes e integrações). */
  keySources?: () => Promise<KeyInventory>;
  /** Callback executado após fechar os contextos no encerramento do proxy. */
  onClose?: () => Promise<void> | void;
  /** Porta explícita (ex.: `0` no modo core supervisionado). */
  port?: number;
  /** Notifica o supervisor quando o servidor HTTP está escutando. */
  onListening?: (server: { port: number; url: URL }) => void;
  /** Configuração inicial do orquestrador (usada em testes e integrações). */
  orchestrator?: Partial<OrchestratorConfig>;
  /** Configuração inicial do sistema de visão (usada em testes e integrações). */
  vision?: Partial<VisionConfig>;
  /** Opções ou instância do hub local unificado e barramento realtime. */
  backendHub?: BackendHubOptions | BackendHub;
};

const encoder = new TextEncoder();
export function createHandler(source: ContextSource | ContextSource[], predict: Predict = generate, options: HandlerOptions = {}, dashboard?: Dashboard) {
  return buildProxy(Array.isArray(source) ? source : [source], predict, options, dashboard).handler;
}

export function createProxy(source: ContextSource | ContextSource[], predict: Predict = generate, options: HandlerOptions = {}, dashboard?: Dashboard) {
  return buildProxy(Array.isArray(source) ? source : [source], predict, options, dashboard);
}

export type Dashboard = {
  directory: string;
  configuration?: Configuration;
  browserSettings?: { deviceMask: boolean };
  state: ReturnType<typeof openDashboardState>;
  list: () => Promise<string[]>;
  identity?: (id: string) => Promise<AccountIdentity | null>;
  source: (id: string) => BrowserSource;
  perform: (action: string, id: string, name: string, signal: AbortSignal, context?: BrowserContext) =>
    Promise<{ authenticated?: boolean }>;
};

function buildProxy(sources: ContextSource[], predict: Predict, options: HandlerOptions, dashboard?: Dashboard) {
  const browsers = sources.map(source => isNvidiaApi(source) ? undefined : createBrowser(source, readSetting));
  const removed = new Set<number>();
  let managing = false;
  const adminLifecycle = new AbortController();
  const gate = new Gate(
    options.concurrency ?? (process.env.PLAYGROUND_CONCURRENCY ? integer(process.env.PLAYGROUND_CONCURRENCY, Math.max(2, browsers.length)) : undefined),
    options.perModel ?? integer(process.env.PLAYGROUND_MODEL_CONCURRENCY, 1),
    options.queue ?? integer(process.env.PLAYGROUND_QUEUE, 16),
    options.queueTimeout ?? integer(process.env.PLAYGROUND_QUEUE_TIMEOUT, 60_000),
    sources.map(isNvidiaApi),
    (index, model) => {
      const source = sources[index];
      if (removed.has(index)) return false;
      if (isNvidiaApi(source)) {
        return isVisionModelId(model)
          ? (Boolean(source.predictVision) || source.models.includes(model as any))
          : source.models.includes(model as Model);
      }
      return model !== "google/paligemma";
    },
    options.accountConcurrency ?? (process.env.PLAYGROUND_ACCOUNT_CONCURRENCY
      ? integer(process.env.PLAYGROUND_ACCOUNT_CONCURRENCY, 1) : undefined),
    // Só é chamado quando a última geração da conta retirada termina.
    index => { removed.add(index); },
  );
  const policy = { ...defaults, ...options.retry };
  const keySources = options.keySources ?? (() => loadKeyInventory());
  const metadataLookup = createModelMetadataLookup();
  const logs: { id: number; at: number; level: "info" | "warn" | "error"; message: string; account?: string; model?: AnyModel }[] = [];
  const telemetryStore = dashboard?.state;
  const initialLimits = gate.limits();
  const maxTimer = 2_147_483_647;
  const numericSetting = (id: string, label: string, value: number, min = 0, max = maxTimer) =>
    ({ id, label, value, min, max });
  const fields = [
    { id: "transportMode", label: "Origens para novas requisições", value: "both", choices: transportModes },
    { id: "priority", label: "Prioridade de transporte", value: defaultTransportOrder, choices: transportOrders },
    numericSetting("concurrency", "Concorrência global (0 = automática)", initialLimits.concurrency ?? 0),
    numericSetting("perAccount", "Concorrência por conexão (0 = automática)", initialLimits.perAccount ?? 0),
    numericSetting("perModel", "Concorrência por modelo", initialLimits.perModel, 1),
    numericSetting("queue", "Capacidade da fila", initialLimits.queue, 1),
    numericSetting("queueTimeout", "Prazo na fila (ms)", initialLimits.queueTimeout, 1),
    numericSetting("glmMinOutputTokens", "Mínimo de saída do GLM (tokens)", options.glmMinOutputTokens ?? GLM_DEFAULT_MIN_OUTPUT_TOKENS, 1),
    { id: "PLAYGROUND_GLM_STREAM_REASONING", label: "Mostrar raciocínio do GLM", value: /^(1|on|true|yes|sim)$/i
      .test(process.env.PLAYGROUND_GLM_STREAM_REASONING?.trim() ?? "") },
    { id: "rotateDeviceMask", label: "Trocar a máscara após stall local no Playground", value: !/^(0|off|false|nao|não)$/i
      .test((process.env.PLAYGROUND_DEVICE_MASK_ROTATE ?? "").trim()) },
    ...Object.entries(liveSettings).map(([id, [label, fallback, min, max = maxTimer]]) => {
      const value = Number(process.env[id]?.trim() || fallback);
      return numericSetting(id, id === "PLAYGROUND_WARM_POOL" ? label + " (-1 = automático)" : label,
        Number.isFinite(value) && value >= min ? Math.min(max, value) : fallback, min, max);
    }),
    ...(dashboard?.browserSettings ? [
      { id: "deviceMask", label: "Máscara de dispositivo do Chromium", value: dashboard.browserSettings.deviceMask },
    ] : []),
  ];
  type SettingValue = string | number | boolean;
  const settingFields = new Map(fields.map(field => [field.id, field]));
  const validSetting = (id: string, value: unknown): value is SettingValue => {
    const field = settingFields.get(id);
    if (!field) return false;
    if ("choices" in field) return typeof value === "string" && Object.hasOwn(field.choices, value);
    if ("min" in field) return typeof value === "number" && Number.isSafeInteger(value) && value >= field.min && value <= field.max;
    return typeof value === "boolean";
  };
  const saved = Object.fromEntries(Object.entries(telemetryStore?.settings?.() ?? {}).filter(([id, value]) => validSetting(id, value)));
  const values: Record<string, SettingValue> = { ...Object.fromEntries(fields.map(field => [field.id, field.value])), ...saved };
  function readSetting(id: Parameters<SettingsReader>[0]) {
    return Object.hasOwn(saved, id) ? String(saved[id]) : readEnvironmentSetting(id);
  }
  let vision: ReturnType<typeof createVisionManager> | undefined;
  const applySettings = (changes: Record<string, SettingValue>) => {
    Object.assign(values, changes);
    gate.configure({
      concurrency: Number(values.concurrency) || undefined,
      perAccount: Number(values.perAccount) || undefined,
      perModel: Number(values.perModel),
      queue: Number(values.queue),
      queueTimeout: Number(values.queueTimeout),
    }, values.priority as TransportOrder, values.transportMode as TransportMode);
    vision?.notify();
  };
  applySettings(saved);
  const settings = () => fields.map(field => ({ ...field, value: values[field.id] }));
  let notifySnapshots: (() => void) | undefined;
  const saveSettings = (input: unknown) => {
    if (!input || typeof input !== "object" || Array.isArray(input)) {
      return errorResponse(false, 400, "Configuração inválida.");
    }
    const entries = Object.entries(input);
    if (!entries.length || entries.some(([id, value]) => !validSetting(id, value))) {
      return errorResponse(false, 400, "Confira os limites e os valores das configurações.");
    }
    const changes = Object.fromEntries(entries);
    dashboard!.state.saveSettings({ ...saved, ...changes });
    Object.assign(saved, changes);
    applySettings(changes);
    const reconnect = entries.some(([id]) => ["deviceMask"].includes(id));
    notifySnapshots?.();
    return Response.json({ settings: settings(), reconnect }, { headers: { "cache-control": "no-store" } });
  };
  /* Chamadas de ferramenta pendentes: ligam o pedido do modelo ao resultado que volta. */
  const pendingCalls = new Map<string, PendingToolCall>();
  let logSequence = 0;
  const log = (level: typeof logs[number]["level"], message: string, account?: string, model?: AnyModel) => {
    if (!dashboard) return;
    logs.push({ id: ++logSequence, at: Date.now(), level, message, account, model });
    if (logs.length > 150) logs.shift();
    notifySnapshots?.();
  };
  const accountId = (index: number) => (sources[index] as BrowserSource).account ?? (index === 0 ? "default" : String(index + 1));
  /**
   * Troca a identidade da conta que falhou. Chaves da API recalculam os
   * cabeçalhos e o proxy na próxima requisição; perfis do Playground fecham o
   * contexto para reabri-lo com o novo dispositivo na tentativa seguinte.
   */
  const rotateDevice = (index: number) => {
    if (values.rotateDeviceMask !== true) return;
    const source = sources[index];
    const announce = (name: string) => {
      rotateIdentity(name);
      const identity = identityFor(name);
      const variant = identityVariant(name);
      const proxy = (process.env.PLAYGROUND_PROXIES ?? "").split(",").some(entry => entry.trim())
        ? " · proxy da lista"
        : "";
      console.error(`Playground: ${name} trocou de máscara (#${variant} · ${identity.name})${proxy}.`);
      log("info", "Máscara trocada (#" + variant + " · " + identity.name + ")" + proxy, name);
    };
    if (isNvidiaApi(source)) {
      announce(source.account);
      return;
    }
    announce(accountId(index));
    void browsers[index]?.rotate();
  };
  const modelAvailable = (model: AnyModel) => sources.some((source, index) => {
    if (removed.has(index) || !gate.transportEnabled(isNvidiaApi(source))) return false;
    if (isNvidiaApi(source)) {
      return isVisionModelId(model)
        ? (Boolean(source.predictVision) || source.models.includes(model as any))
        : source.models.includes(model as Model);
    }
    return model !== "google/paligemma";
  });
  log("info", "Proxy iniciado com " + sources.length + " conexões.");

  const prewarmNext = (activeIndex: number, model: Model) => {
    if (predict !== generate || warmPoolCapacity(readSetting) <= 1) return;
    const snapshot = gate.snapshot().accounts;
    for (let offset = 1; offset < sources.length; offset++) {
      const candidate = (activeIndex + offset) % sources.length;
      if (removed.has(candidate) || isNvidiaApi(sources[candidate])) continue;
      if (snapshot[candidate]?.in_flight) continue;
      const browser = browsers[candidate];
      if (!browser) continue;
      void browser.acquire()
        .then(lease => {
          try {
            if (!hasWarmPage(lease.context)) warmPage(lease.context, model, undefined, readSetting);
          } finally {
            lease.release();
          }
        })
        .catch(() => {});
      return;
    }
  };

  const liveChats = dashboard ? createLiveChatStore() : undefined;

  const run = createRunner({
    accountId, gate, liveChats, log, pendingCalls, policy, state: dashboard?.state,
    rotateDevice,
    showGlmReasoning: () => values.PLAYGROUND_GLM_STREAM_REASONING === true,
    transport: index => isNvidiaApi(sources[index]) ? "nvidia-api" : "playground",
    async upstream(index, model, payload, signal) {
      const source = sources[index];
      if (isNvidiaApi(source)) {
        if (isVisionModelId(model) && source.predictVision) {
          return { steps: source.predictVision(model, payload, signal, readSetting) };
        }
        return { steps: source.predict(payload, signal, readSetting) };
      }
      const lease = await browsers[index]!.acquire();
      prewarmNext(index, model as Model);
      const inner = predict(lease.context, model, payload, signal, readSetting);
      const steps = (async function* () {
        try {
          yield* inner;
        } finally {
          lease.release();
        }
      })();
      return { steps };
    },
  });

  const poolStatus = () => {
    const { accounts, ...pool } = gate.snapshot();
    return {
      ...pool,
      accounts: accounts.map((status, index) => ({
        id: accountId(index),
        ...(!gate.transportEnabled(isNvidiaApi(sources[index])) && { enabled: false }),
        ...(browsers[index] ? { browser: browsers[index]!.state() } : { transport: "nvidia-api" }),
        ...status,
      })).filter((_account, index) => !removed.has(index)),
      flights: flights.size,
    };
  };

  const recordTiming = (entry: {
    source: "orchestrator" | "benchmark" | "direct";
    model: Model;
    account?: string | null;
    transport: "nvidia-api" | "playground";
    ok: boolean;
    failure_kind?: string | null;
    duration_ms: number;
    output_tokens?: number;
    tokens_per_sec?: number | null;
    timing?: TimingBreakdown;
  }) => {
    try {
      dashboard?.state.recordTiming?.({
        source: entry.source,
        model: entry.model,
        account: entry.account ?? null,
        transport: entry.transport,
        page_mode: entry.timing?.page_mode ?? (entry.transport === "nvidia-api" ? "api" : null),
        ok: entry.ok,
        failure_kind: entry.failure_kind ?? null,
        http_status: entry.timing?.http_status ?? null,
        queue_ms: entry.timing?.queue_ms ?? null,
        page_prep_ms: entry.timing?.page_prep_ms ?? null,
        submit_ms: entry.timing?.submit_ms ?? null,
        dispatch_ms: entry.timing?.dispatch_ms ?? null,
        upstream_wait_ms: entry.timing?.upstream_wait_ms ?? null,
        stream_ms: entry.timing?.stream_ms ?? null,
        first_byte_ms: entry.timing?.first_byte_ms ?? null,
        total_ms: entry.timing?.total_ms ?? entry.duration_ms,
        output_tokens: entry.output_tokens ?? 0,
        tokens_per_sec: entry.tokens_per_sec ?? null,
      });
    } catch (error) {
      console.error("Falha ao registrar timestamp de benchmark:", error);
    }
  };

  const flights = createFlights((lease, model, payload, signal, sink, reset, queueMs) =>
    run(lease, model, payload, signal, sink, reset, {
      queueMs,
      onComplete(metrics) {
        orchestrator.recordOutcome({
          model: metrics.model,
          account: metrics.account,
          transport: metrics.transport,
          source: "direct",
          ok: true,
          ttft_ms: metrics.ttftMs,
          duration_ms: metrics.durationMs,
          output_tokens: metrics.outputTokens,
          tokens_per_sec: metrics.tokensPerSec,
        });
        recordTiming({
          source: "direct",
          model: metrics.model,
          account: metrics.account,
          transport: metrics.transport,
          ok: true,
          duration_ms: metrics.durationMs,
          output_tokens: metrics.outputTokens,
          tokens_per_sec: metrics.tokensPerSec,
          timing: metrics.timing,
        });
      },
      onFailure(info) {
        const status = info.error instanceof UpstreamError ? info.error.status : info.status;
        if (info.failure === "client" && status !== 413) return;
        orchestrator.recordOutcome({
          model: info.model,
          account: info.account,
          transport: info.transport,
          source: "direct",
          ok: false,
          timed_out: info.failure === "stall",
          failure_kind: info.failure,
          duration_ms: info.durationMs,
        });
        recordTiming({
          source: "direct",
          model: info.model,
          account: info.account,
          transport: info.transport,
          ok: false,
          failure_kind: info.failure,
          duration_ms: info.durationMs,
          timing: info.timing,
        });
      },
    }),
  readSetting);

  const orchestrator = createOrchestrator({ state: dashboard?.state, initialConfig: options.orchestrator });
  vision = createVisionManager({
    state: dashboard?.state,
    initialConfig: options.vision,
    isAvailable: model => modelAvailable(model),
  });
  const visionManager = vision;
  visionManager.setInvoker(async (visionModel, payload, signal) => {
    const started = Date.now();
    const lease = await gate.enter(visionModel, signal);
    let captured: RunMetrics | undefined;
    try {
      const completion = await run(lease, visionModel, payload, signal, null, undefined, {
        policy: fastFailoverPolicy,
        maxAccountSwitches: 2,
        skipTelemetry: true,
        skipLiveChat: true,
        onComplete: metrics => { captured = metrics; },
      });
      const message = completion.choices?.[0]?.message;
      const text = String(message?.content ?? "").trim() || String(message?.reasoning_content ?? "").trim();
      return {
        text,
        ttftMs: captured?.ttftMs,
        durationMs: captured?.durationMs ?? (Date.now() - started),
        account: captured?.account ?? accountId(lease.index),
        transport: captured?.transport ?? (isNvidiaApi(sources[lease.index]) ? "nvidia-api" : "playground"),
      };
    } finally {
      lease.release();
    }
  });
  async function lookupModelMetadata(model: Model, force = false): Promise<ModelMetadata> {
    const meta = await metadataLookup(adapters[model].page, { force });
    visionManager.updateTargetMetadata(model, meta);
    return meta;
  }
  async function applyVisionIfNeeded(model: Model, basePayload: Json, signal: AbortSignal): Promise<Json> {
    const payload = await bridgeVisionIfNeeded(model, basePayload, signal);
    if (!Array.isArray(payload.messages)) return payload;
    const contextReport = optimizeContextMessages(sanitizeToolMessages(payload.messages), {
      tools: payload.tools,
      modelContextLength: metadataLookup.cached(adapters[model].page)?.contextLength,
      requestedOutput: Math.max(payload.max_tokens ?? 0, payload.max_completion_tokens ?? 0),
    });
    if (contextReport.compacted) {
      log(
        "info",
        `Contexto otimizado (${contextReport.stage}): ${contextReport.tokensBefore} -> ${contextReport.tokensAfter} tokens`
          + (contextReport.droppedMessages ? `, ${contextReport.droppedMessages} mensagens antigas omitidas` : ""),
        undefined,
        model,
      );
    }
    return {
      ...payload,
      messages: contextReport.droppedMessages > 0
        ? sanitizeToolMessages(contextReport.messages)
        : contextReport.messages,
    };
  }
  async function bridgeVisionIfNeeded(model: Model, basePayload: Json, signal: AbortSignal): Promise<Json> {
    if (!hasImagesInMessages(basePayload.messages)) return basePayload;
    if (!visionManager.getConfig().enabled) return basePayload;
    let supportsVision = resolveSupportsVision(model);
    if (supportsVision === undefined && visionManager.getModelPolicy(model) !== "native") {
      supportsVision = resolveSupportsVision(model, (await lookupModelMetadata(model)).supportsVision);
    }
    if (!visionManager.needsBridge(model, supportsVision)) return basePayload;
    const bridged = await visionManager.bridgeMessages(model, basePayload.messages, signal);
    if (bridged.describedImages > 0) {
      log("info", `Visão descreveu ${bridged.describedImages} imagem(ns) (${bridged.cacheHits} cache, ${bridged.totalVisionMs} ms)`, undefined, model);
    }
    return { ...basePayload, messages: bridged.messages };
  }
  let benchmarkRunning = false;
  const availableModelsList = () => allModels.filter(model => modelAvailable(model));
  const fastFailoverPolicy: Partial<typeof defaults> = {
    captcha: { tries: 2, base: 0 },
    rate_limit: { ...defaults.rate_limit, tries: 1 },
    stall: { tries: 1, base: 0 },
    browser: { tries: 2, base: 500 },
    server: { tries: 1, base: 0 },
    consent: { tries: 1, base: 0 },
    auth: { tries: 0, base: 0 },
    client: { tries: 1, base: 0 },
  };
  const prepareModelPayload = (baseInput: Json, model: Model): Json => {
    const payload: Json = { ...baseInput, model, stream: true };
    if (model === "minimaxai/minimax-m3.1-flash") {
      if (Array.isArray(payload.messages)) payload.messages = moveToolImagesToUser(payload.messages);
      let excessImages = countImagesInMessages(payload.messages) - 8;
      if (excessImages > 0) {
        payload.messages = payload.messages.map((message: Json) => {
          if (excessImages === 0 || !Array.isArray(message?.content)) return message;
          return {
            ...message,
            content: message.content.map((part: unknown) => {
              if (excessImages === 0 || !extractImageUrl(part)) return part;
              excessImages--;
              return { type: "text", text: "[Imagem anterior omitida pelo limite de imagens do MiniMax]" };
            }),
          };
        });
      }
    }
    if (model === "z-ai/glm-5.3-flash") {
      if (payload.reasoning_effort !== "none") payload.reasoning_effort = "low";
      const limits = [payload.max_tokens, payload.max_completion_tokens].filter(value => value != null);
      if (limits.some(value => !Number.isSafeInteger(value) || value <= 0)) {
        throw new UpstreamError(400, "O limite de saída deve ser um inteiro positivo.");
      }
      payload.max_tokens = Math.max(Number(values.glmMinOutputTokens), ...limits);
      delete payload.max_completion_tokens;
    }
    if (!baseInput.tools?.length) {
      delete payload.tools;
      delete payload.tool_choice;
    }
    return payload;
  };
  const isClientRejection = (error: unknown) =>
    classify(error) === "client" && !(error instanceof UpstreamError && error.status === 413);

  async function runOrchestratedAttempt(
    model: Model,
    payload: Json,
    outerSignal: AbortSignal,
    meta: {
      policy?: Partial<Record<Failure, { tries: number; base: number }>>;
      maxAccountSwitches?: number;
      source: "orchestrator" | "benchmark";
      decisionReason: OrchestratorDecisionReason;
      taskKind?: WaiterTaskKind;
      failoverFrom?: Model;
    },
    sink: ((event: Json) => boolean) | null,
    reset?: () => void,
  ) {
    const orchConfig = orchestrator.getConfig();
    const attemptController = new AbortController();
    const attemptSignal = AbortSignal.any([outerSignal, attemptController.signal]);
    const attemptStarted = Date.now();
    let timedOutError: OrchestratorTimeoutError | null = null;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const armTimer = (ms: number, phase: "first_byte" | "stall") => {
      if (timer) clearTimeout(timer);
      timer = setTimeout(() => {
        timedOutError = new OrchestratorTimeoutError(ms, phase);
        attemptController.abort(timedOutError);
      }, ms);
      (timer as any).unref?.();
    };
    armTimer(orchConfig.responseTimeoutMs, "first_byte");
    let lease: Awaited<ReturnType<Gate["enter"]>> | undefined;
    let capturedMetrics: RunMetrics | undefined;
    let failureTiming: TimingBreakdown | undefined;
    try {
      lease = await gate.enter(model, attemptSignal);
      const queueMs = Date.now() - attemptStarted;
      const runOptions: RunOptions = {
        policy: meta.policy,
        maxAccountSwitches: meta.maxAccountSwitches ?? 2,
        queueMs,
        onFirstEvent: () => armTimer(orchConfig.stallTimeoutMs, "stall"),
        onEvent: () => armTimer(orchConfig.stallTimeoutMs, "stall"),
        onComplete: metrics => {
          capturedMetrics = metrics;
        },
        onFailure: info => {
          failureTiming = info.timing;
        },
      };
      const completion = await run(lease, model, payload, attemptSignal, sink, reset, runOptions);
      if (outerSignal.aborted) throw new UpstreamError(499, "O cliente cancelou a requisição.");
      if (timedOutError) throw timedOutError;
      const account = accountId(lease.index);
      const transport = isNvidiaApi(sources[lease.index]) ? "nvidia-api" : "playground";
      const durationMs = capturedMetrics?.durationMs ?? (Date.now() - attemptStarted);
      const metrics: RunMetrics = capturedMetrics ?? {
        model, account, transport, durationMs, outputTokens: 0,
      };
      orchestrator.recordOutcome({
        model,
        account,
        transport,
        source: meta.source,
        decision_reason: meta.decisionReason,
        task_kind: meta.taskKind ?? null,
        ok: true,
        ttft_ms: metrics.ttftMs,
        duration_ms: metrics.durationMs,
        output_tokens: metrics.outputTokens,
        tokens_per_sec: metrics.tokensPerSec,
        failover_from: meta.failoverFrom,
      });
      recordTiming({
        source: meta.source,
        model,
        account,
        transport,
        ok: true,
        duration_ms: metrics.durationMs,
        output_tokens: metrics.outputTokens,
        tokens_per_sec: metrics.tokensPerSec,
        timing: metrics.timing,
      });
      notifySnapshots?.();
      return { completion, metrics };
    } catch (error) {
      if (outerSignal.aborted) throw new UpstreamError(499, "O cliente cancelou a requisição.");
      const actualError = timedOutError ?? error;
      if (!isClientRejection(actualError) && (!(actualError instanceof ModelCircuitError) || failureTiming)) {
        const failure = classify(actualError);
        const account = lease ? accountId(lease.index) : undefined;
        const transport = lease ? (isNvidiaApi(sources[lease.index]) ? "nvidia-api" : "playground") : undefined;
        const durationMs = Date.now() - attemptStarted;
        orchestrator.recordOutcome({
          model,
          account,
          transport,
          source: meta.source,
          decision_reason: meta.decisionReason,
          task_kind: meta.taskKind ?? null,
          ok: false,
          timed_out: actualError instanceof OrchestratorTimeoutError || failure === "stall",
          failure_kind: failure,
          duration_ms: durationMs,
          failover_from: meta.failoverFrom,
        });
        if (transport) {
          recordTiming({
            source: meta.source,
            model,
            account,
            transport,
            ok: false,
            failure_kind: failure,
            duration_ms: durationMs,
            timing: failureTiming,
          });
        }
        notifySnapshots?.();
      }
      throw actualError;
    } finally {
      if (timer) clearTimeout(timer);
      lease?.release();
    }
  }

  async function runBenchmark(requested?: Model[], rounds = 1) {
    if (benchmarkRunning) {
      throw new UpstreamError(409, "Já existe um benchmark em andamento.");
    }
    const available = availableModelsList();
    const config = orchestrator.getConfig();
    const targets = (requested?.length ? requested : config.models).filter(model => available.includes(model));
    if (!targets.length) {
      throw new UpstreamError(503, "Nenhum modelo disponível para executar o benchmark.");
    }
    benchmarkRunning = true;
    const results: {
      model: Model;
      round: number;
      ok: boolean;
      timed_out: boolean;
      ttft_ms: number | null;
      duration_ms: number;
      tokens_per_sec: number | null;
      timing?: TimingBreakdown;
      error?: string;
    }[] = [];
    try {
      for (let round = 1; round <= rounds; round++) {
        for (const model of targets) {
          const payload = prepareModelPayload({
            model,
            messages: [{ role: "user", content: `Responda apenas OK. [bench-${round}-${Date.now()}]` }],
            max_tokens: 16,
            temperature: 0,
            stream: true,
          }, model);
          try {
            const { metrics } = await runOrchestratedAttempt(
              model,
              payload,
              adminLifecycle.signal,
              { policy: fastFailoverPolicy, source: "benchmark", decisionReason: "benchmark" },
              null,
              undefined,
            );
            results.push({
              model,
              round,
              ok: true,
              timed_out: false,
              ttft_ms: metrics.ttftMs ?? null,
              duration_ms: metrics.durationMs,
              tokens_per_sec: metrics.tokensPerSec ?? null,
              timing: metrics.timing,
            });
          } catch (error) {
            const message = (error instanceof Error ? error.message : String(error)).split("\n")[0];
            results.push({
              model,
              round,
              ok: false,
              timed_out: error instanceof OrchestratorTimeoutError,
              ttft_ms: null,
              duration_ms: 0,
              tokens_per_sec: null,
              error: message,
            });
            if (adminLifecycle.signal.aborted) break;
          }
        }
        if (adminLifecycle.signal.aborted) break;
      }
      return results;
    } finally {
      benchmarkRunning = false;
    }
  }

  const configuration = (accounts = poolStatus().accounts): Configuration => {
    const limits = gate.limits();
    const keys = accounts.filter(account => account.transport === "nvidia-api").map(account => account.id);
    const profiles = accounts.filter(account => account.transport !== "nvidia-api").map(account => account.id);
    return [
      ...(dashboard?.configuration ?? []),
      ["Contas do Playground", profiles.join(", ") || "Nenhuma"],
      ["Chaves da API NVIDIA", keys.join(", ") || "Nenhuma"],
      ["Origens para novas requisições", transportModes[values.transportMode as TransportMode]],
      ["Prioridade de transporte", values.transportMode === "both" ? transportOrders[values.priority as TransportOrder] : "Origem exclusiva"],
      ["Modelo padrão", defaultModel],
      ["Orquestrador", (() => {
        const cfg = orchestrator.getConfig();
        return `${cfg.strategy} · ${cfg.models.length} modelos · janela ${Math.round(cfg.responseTimeoutMs / 1000)} s`;
      })()],
      ["Concorrência global", String(limits.total)],
      ["Por modelo", String(limits.perModel)],
      ["Por conexão", limits.perAccount === undefined ? "Automática" : String(limits.perAccount)],
      ["Capacidade da fila", String(limits.queue)],
      ["Prazo na fila", `${limits.queueTimeout / 1000} s`],
      ["Abas pré-aquecidas", String(warmPoolCapacity(readSetting))],
      ["Mínimo de saída do GLM", `${values.glmMinOutputTokens} tokens`],
    ];
  };

  const runtimeSnapshot = (): RuntimePoolSnapshot => {
    const gateSnap = gate.snapshot();
    let contextsOpen = 0;
    let contextsTotal = 0;
    let totalWarmPages = 0;
    let totalInFlight = 0;
    const accounts: RuntimeAccountSnapshot[] = [];
    for (let index = 0; index < sources.length; index++) {
      if (removed.has(index)) continue;
      const source = sources[index];
      const inFlight = gateSnap.accounts[index]?.in_flight ?? 0;
      totalInFlight += inFlight;
      if (isNvidiaApi(source)) {
        accounts.push({
          id: accountId(index),
          transport: "nvidia-api",
          browser: "api",
          open_pages: 0,
          warm_pages: 0,
          in_flight: inFlight,
        });
        continue;
      }
      contextsTotal++;
      const browser = browsers[index];
      const state = (browser?.state() ?? "closed") as "open" | "opening" | "closed";
      if (state === "open") contextsOpen++;
      const openPages = browser?.pages() ?? 0;
      const warmPages = browser?.warmPages() ?? 0;
      totalWarmPages += warmPages;
      accounts.push({
        id: accountId(index),
        transport: "playground",
        browser: state,
        open_pages: openPages,
        warm_pages: warmPages,
        in_flight: inFlight,
      });
    }
    return {
      contexts_open: contextsOpen,
      contexts_total: contextsTotal,
      warm_pages: totalWarmPages,
      warm_pool_limit: warmPoolCapacity(readSetting),
      in_flight: totalInFlight,
      queued: gateSnap.queued,
      flights: flights.size,
      accounts,
    };
  };

  const readBenchmarks = (filter: BenchmarkFilter = {}, limit = 500) => {
    const rows = dashboard?.state.timings?.(limit) ?? [];
    return {
      ...buildBenchmarkSnapshot(rows, filter),
      benchmark_running: benchmarkRunning,
    };
  };

  const handleBenchmarksAction = async (input: Json): Promise<Response> => {
    const action = input.action;
    if (action === "reset") {
      dashboard?.state.resetTimings?.();
      log("info", "Histórico de benchmarks zerado");
      return Response.json({ ok: true, benchmarks: readBenchmarks() }, { headers: { "cache-control": "no-store" } });
    }
    if (action === "run") {
      try {
        let requested: Model[] | undefined;
        if (input.model !== undefined && input.model !== "" && input.model !== "all") {
          if (typeof input.model !== "string" || !Object.hasOwn(adapters, input.model)) {
            return errorResponse(false, 400, "Modelo inválido para benchmark.");
          }
          requested = [input.model as Model];
        } else if (Array.isArray(input.models)) {
          requested = [];
          for (const item of input.models) {
            if (typeof item !== "string" || !Object.hasOwn(adapters, item)) {
              return errorResponse(false, 400, "Modelo inválido para benchmark: " + String(item));
            }
            requested.push(item as Model);
          }
        }
        const rawRounds = input.count === undefined ? 1 : Number(input.count);
        if (!Number.isInteger(rawRounds) || rawRounds < 1 || rawRounds > 5) {
          return errorResponse(false, 400, "Quantidade de rodadas deve ser um inteiro entre 1 e 5.");
        }
        const results = await runBenchmark(requested, rawRounds);
        log("info", "Benchmark de latência concluído (" + results.length + " execuções)");
        return Response.json({
          ok: true,
          results,
          benchmarks: readBenchmarks(),
        }, { headers: { "cache-control": "no-store" } });
      } catch (error) {
        const status = error instanceof UpstreamError ? error.status : 502;
        return errorResponse(false, status, error instanceof Error ? error.message : String(error));
      }
    }
    return errorResponse(false, 400, "Ação inválida.");
  };

  const handleOrchestratorAction = async (input: Json): Promise<Response> => {
    const action = input.action;
    if (action === "configure") {
      try {
        orchestrator.configure(input.config ?? input);
        log("info", "Configuração do orquestrador atualizada");
        return Response.json({
          ok: true,
          orchestrator: orchestrator.snapshot(availableModelsList(), model => gate.hasAvailableSlot(model), benchmarkRunning),
        }, { headers: { "cache-control": "no-store" } });
      } catch (error) {
        return errorResponse(false, 400, error instanceof Error ? error.message : String(error));
      }
    }
    if (action === "benchmark") {
      try {
        let requested: Model[] | undefined;
        if (input.models !== undefined) {
          if (!Array.isArray(input.models)) return errorResponse(false, 400, "Lista de modelos inválida.");
          requested = [];
          for (const item of input.models) {
            if (typeof item !== "string" || !Object.hasOwn(adapters, item)) {
              return errorResponse(false, 400, "Modelo inválido para benchmark: " + String(item));
            }
            requested.push(item as Model);
          }
        }
        const results = await runBenchmark(requested);
        log("info", "Benchmark do orquestrador concluído (" + results.length + " modelos)");
        return Response.json({
          ok: true,
          results,
          orchestrator: orchestrator.snapshot(availableModelsList(), model => gate.hasAvailableSlot(model), benchmarkRunning),
        }, { headers: { "cache-control": "no-store" } });
      } catch (error) {
        const status = error instanceof UpstreamError ? error.status : 502;
        return errorResponse(false, status, error instanceof Error ? error.message : String(error));
      }
    }
    if (action === "reset_metrics") {
      orchestrator.resetMetrics();
      log("info", "Métricas do orquestrador zeradas");
      return Response.json({
        ok: true,
        orchestrator: orchestrator.snapshot(availableModelsList(), model => gate.hasAvailableSlot(model), benchmarkRunning),
      }, { headers: { "cache-control": "no-store" } });
    }
    if (action === "reset_circuit") {
      if (input.model !== undefined && (typeof input.model !== "string" || !Object.hasOwn(adapters, input.model))) {
        return errorResponse(false, 400, "Modelo inválido.");
      }
      orchestrator.resetCircuit(input.model as Model | undefined);
      log("info", "Circuito do orquestrador reaberto", undefined, input.model as Model | undefined);
      return Response.json({
        ok: true,
        orchestrator: orchestrator.snapshot(availableModelsList(), model => gate.hasAvailableSlot(model), benchmarkRunning),
      }, { headers: { "cache-control": "no-store" } });
    }
    return errorResponse(false, 400, "Ação inválida.");
  };

  const handleVisionAction = async (input: Json): Promise<Response> => {
    const action = input.action;
    if (action === "configure") {
      try {
        visionManager.configure(input.config ?? input);
        log("info", "Configuração de visão atualizada");
        return Response.json({ ok: true, vision: visionManager.snapshot() }, { headers: { "cache-control": "no-store" } });
      } catch (error) {
        return errorResponse(false, 400, error instanceof Error ? error.message : String(error));
      }
    }
    if (action === "benchmark") {
      try {
        let requested: VisionModelId[] | undefined;
        if (input.models !== undefined) {
          if (!Array.isArray(input.models)) return errorResponse(false, 400, "Lista de modelos de visão inválida.");
          requested = [];
          for (const item of input.models) {
            if (!isVisionModelId(item)) return errorResponse(false, 400, "Modelo de visão inválido: " + String(item));
            requested.push(item);
          }
        }
        const results = await visionManager.benchmark(requested, {
          imageUrl: typeof input.imageUrl === "string" ? input.imageUrl : undefined,
          prompt: typeof input.prompt === "string" ? input.prompt : undefined,
          signal: adminLifecycle.signal,
        });
        log("info", "Teste de latência de visão concluído (" + results.length + " modelos)");
        return Response.json({ ok: true, results, vision: visionManager.snapshot() }, { headers: { "cache-control": "no-store" } });
      } catch (error) {
        const status = error instanceof UpstreamError ? error.status : 502;
        return errorResponse(false, status, error instanceof Error ? error.message : String(error));
      }
    }
    if (action === "reset_metrics") {
      visionManager.resetMetrics();
      log("info", "Métricas de visão zeradas");
      return Response.json({ ok: true, vision: visionManager.snapshot() }, { headers: { "cache-control": "no-store" } });
    }
    if (action === "reset_circuit") {
      if (input.model !== undefined && !isVisionModelId(input.model)) {
        return errorResponse(false, 400, "Modelo de visão inválido.");
      }
      visionManager.resetCircuit(input.model as VisionModelId | undefined);
      log("info", "Circuito de visão reaberto", undefined, input.model as VisionModelId | undefined);
      return Response.json({ ok: true, vision: visionManager.snapshot() }, { headers: { "cache-control": "no-store" } });
    }
    if (action === "clear_cache") {
      visionManager.clearCache();
      log("info", "Cache de descrições de visão limpo");
      return Response.json({ ok: true, vision: visionManager.snapshot() }, { headers: { "cache-control": "no-store" } });
    }
    if (action === "refresh_metadata") {
      await Promise.all(allModels.map(model => lookupModelMetadata(model, true)));
      log("info", "Detalhes dos modelos atualizados via NVIDIA");
      return Response.json({ ok: true, vision: visionManager.snapshot() }, { headers: { "cache-control": "no-store" } });
    }
    return errorResponse(false, 400, "Ação inválida.");
  };

  const resources = dashboard ? createResourceMonitor({ runtime: runtimeSnapshot }) : undefined;
  const supervisorToken = process.env.PLAYGROUND_SUPERVISOR_TOKEN?.trim() || "";
  const identityCache = new Map<string, { at: number; value: AccountIdentity | null }>();
  const cachedIdentity = async (id: string) => {
    if (!dashboard?.identity) return null;
    const cached = identityCache.get(id);
    if (cached && Date.now() - cached.at < 5_000) return cached.value;
    const value = await dashboard.identity(id).catch(() => null);
    identityCache.set(id, { at: Date.now(), value });
    return value;
  };
  const stateSnapshot = async () => {
    const pool = poolStatus();
    const accounts = pool.accounts.map(account => ({
      ...account,
      ...(liveChats ? liveChats.accountActivity(account.id) : {}),
    }));
    const profiles = dashboard ? await dashboard.list() : [];
    const identities: Record<string, AccountIdentity | null> = {};
    if (dashboard?.identity) {
      await Promise.all(profiles.map(async id => { identities[id] = await cachedIdentity(id); }));
    }
    return {
      ...pool, accounts, configuration: configuration(pool.accounts), settings: settings(),
      browserEngine: dashboard?.browserSettings ? "chromium" : undefined,
      profiles, identities,
      usage: dashboard?.state.usage() ?? [],
      mascots: dashboard?.state.mascots() ?? [],
    };
  };
  const getSnapshots = async () => ({
    state: await stateSnapshot(),
    resources: resources ? await resources.snapshot() : undefined,
    telemetry: telemetryStore?.telemetry?.() ?? { totals: {}, models: [], daily: [], items: [], runs: [], events: [] },
    orchestrator: orchestrator.snapshot(availableModelsList(), model => gate.hasAvailableSlot(model), benchmarkRunning),
    logs: { logs },
  });
  const isBackendHubInstance = (value: unknown): value is BackendHub =>
    Boolean(value && typeof value === "object" && "handleRequest" in value && "start" in value);
  const backendHub: BackendHub = isBackendHubInstance(options.backendHub)
    ? options.backendHub
    : createBackendHub({
        state: dashboard?.state,
        autoSpawnHost: false,
        getSnapshots,
        hasInFlightGenerations: () => flights.size > 0,
        ...(options.backendHub ?? {}),
      });
  notifySnapshots = () => backendHub.scheduleSnapshotPush();

  const handleHttpRequest = async function handler(request: Request, server?: Server<BackendWsData>): Promise<Response | undefined> {
    const parsedUrl = new URL(request.url);
    const { pathname: rawPathname, hostname, origin } = parsedUrl;
    const claude = rawPathname === "/v1/messages";
    if (supervisorToken && request.headers.get("x-playground-supervisor-token") !== supervisorToken) {
      return errorResponse(claude, 403, "Acesso interno restrito ao supervisor.");
    }
    if (supervisorToken && request.method === "GET" && rawPathname === "/_internal/ready") {
      return Response.json({ ok: true, pid: process.pid }, { headers: { "cache-control": "no-store" } });
    }
    const publicOrigin = (supervisorToken && request.headers.get("x-playground-public-origin")?.trim()) || origin;
    const isBackendAlias = rawPathname.startsWith("/api/backend/") && rawPathname !== "/api/backend/info";
    const pathname = isBackendAlias ? "/dashboard/" + rawPathname.slice("/api/backend/".length) : rawPathname;
    const dashboardAsset = dashboard && request.method === "GET" && (pathname === "/" || /^\/assets\/[\w.-]+$/.test(pathname));
    const dashboardRequest = dashboardAsset || pathname.startsWith("/dashboard/");
    const apiRequest = rawPathname === "/api" || rawPathname.startsWith("/api/");
    const originAllowed = ((Boolean(dashboard) && dashboardRequest) || apiRequest) && request.headers.get("origin") === publicOrigin;
    if (!["127.0.0.1", "localhost"].includes(hostname)
      || (request.headers.has("origin") && !originAllowed)
      || request.headers.get("sec-fetch-site") === "cross-site") {
      return errorResponse(claude, 403, "Use um cliente local.");
    }
    if (rawPathname === "/api/ws") {
      if (!server) {
        return errorResponse(false, 426, "Upgrade WebSocket disponível apenas no servidor ativo.");
      }
      if (!backendHub.upgradeWs(request, server)) {
        return errorResponse(false, 400, "Falha ao atualizar conexão WebSocket.");
      }
      return undefined;
    }
    if (apiRequest && !isBackendAlias) {
      const apiResponse = await backendHub.handleRequest(request);
      if (apiResponse) return apiResponse;
      return errorResponse(false, 404, "Endpoint desconhecido.");
    }
    if (dashboard && dashboardAsset) {
      const file = Bun.file(dashboard.directory + (pathname === "/" ? "/index.html" : pathname));
      if (!await file.exists()) return new Response(null, { status: 404 });
      return new Response(file, { headers: {
        "content-security-policy": "default-src 'self'; style-src 'self'; img-src 'self' data:; base-uri 'none'; frame-ancestors 'none'",
        "x-content-type-options": "nosniff",
      } });
    }
    if (dashboard && request.method === "GET" && pathname === "/dashboard/state") {
      return Response.json(await stateSnapshot(), { headers: { "cache-control": "no-store" } });
    }
    const chatStreamMatch = dashboard && request.method === "GET"
      ? pathname.match(/^\/dashboard\/chats\/([a-zA-Z0-9_-]+)\/stream$/)
      : null;
    if (chatStreamMatch) {
      let emitEvent: ((event: LiveChatStreamEvent) => void) | undefined;
      const sub = liveChats?.subscribe(chatStreamMatch[1], event => emitEvent?.(event));
      if (!sub) return errorResponse(false, 404, "Conversa não encontrada ou expirada.");
      let cleanup: (() => void) | undefined;
      const body = new ReadableStream<Uint8Array>({
        start(controller) {
          let closed = false;
          let heartbeat: ReturnType<typeof setInterval> | undefined;
          const finishStream = () => {
            if (closed) return;
            closed = true;
            if (heartbeat) clearInterval(heartbeat);
            request.signal.removeEventListener("abort", finishStream);
            sub.unsubscribe();
            try { controller.close(); } catch { /* já fechado */ }
          };
          cleanup = finishStream;
          const write = (text: string) => {
            if (closed) return false;
            try {
              controller.enqueue(encoder.encode(text));
              return true;
            } catch {
              finishStream();
              return false;
            }
          };
          write("event: snapshot\ndata: " + JSON.stringify(sub.snapshot) + "\n\n");
          if (sub.snapshot.status !== "running") {
            finishStream();
            return;
          }
          emitEvent = event => {
            write("event: " + event.type + "\ndata: " + JSON.stringify(event) + "\n\n");
            if (event.type === "done") finishStream();
          };
          heartbeat = setInterval(() => { write(": ping\n\n"); }, 15_000);
          (heartbeat as any).unref?.();
          request.signal.addEventListener("abort", finishStream, { once: true });
          if (request.signal.aborted) finishStream();
        },
        cancel() {
          cleanup?.();
        },
      });
      return new Response(body, {
        headers: streamHeaders,
      });
    }
    const chatMatch = dashboard && request.method === "GET"
      ? pathname.match(/^\/dashboard\/chats\/([a-zA-Z0-9_-]+)$/)
      : null;
    if (chatMatch) {
      const chat = liveChats?.get(chatMatch[1]);
      if (!chat) return errorResponse(false, 404, "Conversa não encontrada ou expirada.");
      return Response.json(chat, { headers: { "cache-control": "no-store" } });
    }
    const hasValidPostOrigin = () => {
      const reqOrigin = request.headers.get("origin");
      return reqOrigin === null || reqOrigin === publicOrigin;
    };
    if (dashboard && request.method === "POST" && pathname === "/dashboard/settings") {
      if (!hasValidPostOrigin() || request.headers.get("content-type") !== "application/json") {
        return errorResponse(false, 403, "Use o dashboard local.");
      }
      let input: Json;
      try { input = object(await request.json(), "settings"); }
      catch { return errorResponse(false, 400, "Configuração inválida."); }
      return saveSettings(input);
    }
    if (dashboard && request.method === "GET" && pathname === "/dashboard/logs") {
      return Response.json({ logs }, { headers: { "cache-control": "no-store" } });
    }
    if (dashboard && request.method === "GET" && pathname === "/dashboard/resources") {
      return Response.json(await resources!.snapshot(), { headers: { "cache-control": "no-store" } });
    }
    if (dashboard && request.method === "GET" && pathname === "/dashboard/benchmarks") {
      const params = new URL(request.url).searchParams;
      const rawLimit = Number(params.get("limit") || 500);
      const limit = Number.isInteger(rawLimit) && rawLimit > 0 ? Math.min(rawLimit, 2000) : 500;
      const filter: BenchmarkFilter = {
        model: params.get("model")?.trim() || undefined,
        transport: params.get("transport")?.trim() || undefined,
        account: params.get("account")?.trim() || undefined,
        source: params.get("source")?.trim() || undefined,
        page_mode: params.get("page_mode")?.trim() || undefined,
      };
      return Response.json(readBenchmarks(filter, limit), { headers: { "cache-control": "no-store" } });
    }
    if (dashboard && request.method === "POST" && pathname === "/dashboard/benchmarks") {
      if (!hasValidPostOrigin() || request.headers.get("content-type") !== "application/json") {
        return errorResponse(false, 403, "Use o dashboard local.");
      }
      let input: Json;
      try { input = object(await request.json(), "benchmarks"); }
      catch { return errorResponse(false, 400, "Ação inválida."); }
      return handleBenchmarksAction(input);
    }
    if (dashboard && request.method === "GET" && pathname === "/dashboard/orchestrator") {
      return Response.json(
        orchestrator.snapshot(availableModelsList(), model => gate.hasAvailableSlot(model), benchmarkRunning),
        { headers: { "cache-control": "no-store" } },
      );
    }
    if (dashboard && request.method === "POST" && pathname === "/dashboard/orchestrator") {
      if (!hasValidPostOrigin() || request.headers.get("content-type") !== "application/json") {
        return errorResponse(false, 403, "Use o dashboard local.");
      }
      let input: Json;
      try { input = object(await request.json(), "orchestrator"); }
      catch { return errorResponse(false, 400, "Ação inválida."); }
      return handleOrchestratorAction(input);
    }
    if (dashboard && request.method === "GET" && pathname === "/dashboard/vision") {
      return Response.json(visionManager.snapshot(), { headers: { "cache-control": "no-store" } });
    }
    if (dashboard && request.method === "GET" && pathname === "/dashboard/vision/stream") {
      let cleanup: (() => void) | undefined;
      const body = new ReadableStream<Uint8Array>({
        start(controller) {
          let closed = false;
          let heartbeat: ReturnType<typeof setInterval> | undefined;
          let unsubscribe: (() => void) | undefined;
          const finishStream = () => {
            if (closed) return;
            closed = true;
            if (heartbeat) clearInterval(heartbeat);
            request.signal.removeEventListener("abort", finishStream);
            unsubscribe?.();
            try { controller.close(); } catch { /* já fechado */ }
          };
          cleanup = finishStream;
          const write = (text: string) => {
            if (closed) return false;
            try {
              controller.enqueue(encoder.encode(text));
              return true;
            } catch {
              finishStream();
              return false;
            }
          };
          const emitSnapshot = (snap: VisionSnapshot) => {
            write("event: snapshot\ndata: " + JSON.stringify(snap) + "\n\n");
          };
          emitSnapshot(visionManager.snapshot());
          unsubscribe = visionManager.subscribe(emitSnapshot);
          heartbeat = setInterval(() => { write(": ping\n\n"); }, 15_000);
          (heartbeat as any).unref?.();
          request.signal.addEventListener("abort", finishStream, { once: true });
          if (request.signal.aborted) finishStream();
        },
        cancel() {
          cleanup?.();
        },
      });
      return new Response(body, { headers: streamHeaders });
    }
    if (dashboard && request.method === "POST" && pathname === "/dashboard/vision") {
      if (!hasValidPostOrigin() || request.headers.get("content-type") !== "application/json") {
        return errorResponse(false, 403, "Use o dashboard local.");
      }
      let input: Json;
      try { input = object(await request.json(), "vision"); }
      catch { return errorResponse(false, 400, "Ação inválida."); }
      return handleVisionAction(input);
    }
    if (dashboard && request.method === "POST" && pathname === "/dashboard/resources") {
      if (!hasValidPostOrigin() || request.headers.get("content-type") !== "application/json") {
        return errorResponse(false, 403, "Use o dashboard local.");
      }
      let input: Json;
      try { input = object(await request.json(), "request"); }
      catch { return errorResponse(false, 400, "Ação inválida."); }
      if (input.action !== "reset_peaks") return errorResponse(false, 400, "Ação inválida.");
      resources!.resetPeaks();
      notifySnapshots?.();
      return Response.json({ ok: true, ...(await resources!.snapshot()) }, { headers: { "cache-control": "no-store" } });
    }
    if (dashboard && request.method === "GET" && pathname === "/dashboard/telemetry") {
      const empty = { totals: {}, models: [], daily: [], items: [], runs: [], events: [] };
      return Response.json(telemetryStore?.telemetry?.() ?? empty, { headers: { "cache-control": "no-store" } });
    }
    if (dashboard && request.method === "POST" && pathname === "/dashboard/telemetry") {
      if (request.headers.get("content-type") !== "application/json") {
        return errorResponse(false, 403, "Use o dashboard local.");
      }
      let body: Json;
      try { body = object(await request.json(), "telemetry"); }
      catch { return errorResponse(false, 400, "Relato de telemetria inválido."); }
      const events = Array.isArray(body.events) ? body.events : [];
      const accepted = [];
      for (const event of events.slice(0, 500)) {
        const kind = String(event?.kind ?? "");
        const name = String(event?.name ?? "").trim();
        const model = String(event?.model ?? "").trim();
        const duration = Number(event?.duration_ms);
        const tokens = Number(event?.tokens ?? 0);
        if (!["tool", "mcp", "skill"].includes(kind) || !name || !model
          || !Number.isFinite(duration) || duration < 0) continue;
        const run: TelemetryRun = {
          at: typeof event.at === "string" ? event.at : undefined,
          model, account: typeof event.account === "string" ? event.account : undefined,
          kind: kind as ItemKind, name, duration_ms: duration,
          tokens: Number.isFinite(tokens) && tokens > 0 ? tokens : 0,
          source: "cliente", calls: 1,
        };
        try { telemetryStore?.recordRun?.(run); accepted.push(run); }
        catch (error) { console.error("Falha ao registrar telemetria do cliente:", error); }
      }
      notifySnapshots?.();
      return Response.json({ ok: true, accepted: accepted.length });
    }
    if (dashboard && request.method === "POST" && pathname === "/dashboard/accounts") {
      if (!hasValidPostOrigin() || request.headers.get("content-type") !== "application/json") {
        return errorResponse(false, 403, "Use o dashboard local.");
      }
      let input: Json;
      try { input = object(await request.json(), "request"); }
      catch { return errorResponse(false, 400, "Ação inválida."); }
      const { action, id, name } = input;
      if (action === "settings") return saveSettings(input.settings);
      if (action === "orchestrator") {
        let payload: Json;
        try { payload = object(input.payload, "orchestrator"); }
        catch { return errorResponse(false, 400, "Ação inválida."); }
        return handleOrchestratorAction(payload);
      }
      if (action === "benchmarks") {
        let payload: Json;
        try { payload = object(input.payload, "benchmarks"); }
        catch { return errorResponse(false, 400, "Ação inválida."); }
        return handleBenchmarksAction(payload);
      }
      if (action === "vision") {
        let payload: Json;
        try { payload = object(input.payload, "vision"); }
        catch { return errorResponse(false, 400, "Ação inválida."); }
        return handleVisionAction(payload);
      }
      const validName = (value: unknown) => typeof value === "string" && /^[a-z0-9][a-z0-9_-]{0,63}$/.test(value);
      if (!["add", "rename", "remove", "validate", "mascot", "sync"].includes(action)
        || (action !== "sync" && !validName(id))
        || (action === "rename" && !validName(name))) return errorResponse(false, 400, "Informe uma conta válida.");
      if (managing) return errorResponse(false, 409, "Aguarde a operação em andamento.");
      managing = true;
      const index = sources.findIndex((source, index) => !removed.has(index) && (source as BrowserSource).account === id);
      let paused = false;
      let closed = false;
      try {
        if (action === "sync") {
          const inventory = await keySources();
          const plan = planKeySync(sources, removed, inventory.sources, inventory.names);
          for (const { index, source } of plan.update) {
            sources[index] = source;
            gate.resetAccount(index);
          }
          for (const { index, source } of plan.resurrect) {
            const previous = sources[index];
            sources[index] = source;
            if (isNvidiaApi(previous) && previous.fingerprint !== source.fingerprint) gate.resetAccount(index);
            removed.delete(index);
            gate.pause(index, false);
          }
          for (const source of plan.add) {
            sources.push(source);
            browsers.push(undefined);
            gate.add(1);
          }
          const removedNames: string[] = [];
          const retiring: string[] = [];
          for (const index of plan.retire) {
            const name = (sources[index] as NvidiaApiSource).account;
            if (gate.retire(index)) {
              removed.add(index);
              removedNames.push(name);
            } else retiring.push(name);
          }
          for (const { source } of plan.update) log("info", "Chave da API atualizada", source.account);
          for (const source of plan.add) log("info", "Chave da API adicionada", source.account);
          for (const name of removedNames) log("info", "Chave da API removida", name);
          for (const name of retiring) log("info", "Chave da API sai do rodízio ao terminar", name);
          visionManager.notify();
          return Response.json({
            ok: true,
            added: plan.add.map(source => source.account),
            updated: plan.update.map(({ source }) => source.account),
            removed: removedNames,
            retiring,
            unchanged: plan.unchanged,
          });
        }
        if (action === "mascot") {
          if (!(await dashboard.list()).includes(id)) return errorResponse(false, 404, "Perfil não encontrado.");
          if (typeof name !== "string" || !name.trim() || name.length > 32
            || !["orb", "cat", "robot"].includes(input.shape) || !["mint", "blue", "peach", "lilac"].includes(input.color)) {
            return errorResponse(false, 400, "Escolha nome, forma e cor do mascote.");
          }
          dashboard.state.mascot(id, name.trim(), input.shape, input.color);
          log("info", "Mascote atualizado", id);
          return Response.json({ ok: true });
        }
        if (index !== -1 && ["add", "rename", "remove"].includes(action)) {
          if (!gate.pause(index, true)) return errorResponse(false, 409, "A conta tem requisições ativas. Tente novamente quando estiver livre.");
          paused = true;
          await browsers[index]?.close();
          closed = true;
        }
        const result = await dashboard.perform(action, id, name, adminLifecycle.signal,
          action === "validate" && index !== -1 ? await browsers[index]?.get() : undefined);
        if (action === "add" && index === -1) {
          const source = dashboard.source(id);
          sources.push(source);
          browsers.push(createBrowser(source, readSetting));
          gate.add();
        } else if (action === "rename") {
          if (index !== -1) sources[index] = dashboard.source(name);
          dashboard.state.rename(id, name);
        } else if (action === "remove") {
          if (index !== -1) removed.add(index);
          dashboard.state.remove(id);
        }
        log("info", ({
          add: "Sessão reconhecida", rename: "Perfil renomeado", remove: "Perfil removido",
          validate: result.authenticated ? "Sessão válida" : "Login necessário",
        } as Record<string, string>)[action], action === "rename" ? name : id);
        visionManager.notify();
        return Response.json(result);
      } catch (error) {
        return errorResponse(false, 409, error instanceof Error ? error.message : String(error));
      } finally {
        if (paused && !removed.has(index)) {
          const source = sources[index];
          if (closed && !isNvidiaApi(source)) browsers[index] = createBrowser(source, readSetting);
          gate.pause(index, false);
        }
        managing = false;
      }
    }
    if (request.method === "GET" && pathname === "/v1/accounts") {
      return Response.json(poolStatus(), { headers: { "cache-control": "no-store" } });
    }
    if (request.method === "GET" && ["/v1/models", "/api.json"].includes(pathname)) {
      const catalog = values.transportMode === "both" ? Object.entries(adapters)
        : Object.entries(adapters).filter(([id]) => modelAvailable(id as Model));
      const concrete = await Promise.all(catalog.map(async ([id]) => {
        const modelId = id as Model;
        const meta = await lookupModelMetadata(modelId);
        const supportsVision = resolveSupportsVision(modelId, meta.supportsVision);
        return {
          id,
          object: "model",
          owned_by: id.split("/")[0],
          created: 0,
          context_length: meta.contextLength,
          ...(meta.parameters !== undefined ? { parameters: meta.parameters } : {}),
          ...(meta.inputModalities !== undefined ? { input_modalities: meta.inputModalities } : {}),
          ...(meta.outputModalities !== undefined ? { output_modalities: meta.outputModalities } : {}),
          ...(supportsVision !== undefined ? { supports_vision: supportsVision } : {}),
          vision_policy: visionManager.getModelPolicy(modelId),
          vision_effective: visionManager.needsBridge(modelId, supportsVision) ? "bridge" : "native",
        };
      }));
      const orchModels = orchestrator.getConfig().models.filter(id => modelAvailable(id));
      const orchConcrete = concrete.filter(item => orchModels.includes(item.id as Model));
      const orchLengths = orchConcrete.map(item => item.context_length).filter((n): n is number => typeof n === "number" && n > 0);
      const orchContextLength = orchModels.length > 0 && orchLengths.length === orchModels.length
        ? Math.min(...orchLengths)
        : undefined;
      const data = orchModels.length > 0
        ? [
            ...concrete,
            {
              id: orchestratorModel,
              object: "model",
              owned_by: "nvidia-playground",
              created: 0,
              context_length: orchContextLength,
              orchestrator: true,
              models: orchModels,
            },
          ]
        : concrete;
      if (pathname === "/v1/models") return Response.json({ object: "list", data });
      if (data.some(model => model.context_length === undefined)) {
        return errorResponse(false, 503, "A janela de contexto de um ou mais modelos está indisponível na NVIDIA. Tente novamente em instantes.");
      }
      const id = "nvidia-playground";
      return Response.json({
        [id]: {
          id, name: "NVIDIA Playground", api: publicOrigin + "/v1", type: "openai",
          models: Object.fromEntries(data.map(model => [model.id, {
            id: model.id, limit: { context: model.context_length }, tool_call: true, reasoning: true,
          }])),
        },
      });
    }
    if (request.method !== "POST" || (!claude && pathname !== "/v1/chat/completions")) {
      return errorResponse(claude, 404, "Endpoint desconhecido.");
    }

    let requestedModel: RequestedModel;
    let input: Json;
    let streaming = false;
    const generationError = (status: number, message: string, headers?: HeadersInit) =>
      (streaming ? streamFailure : errorResponse)(claude, status, message, headers);
    try {
      input = object(await request.json(), "request");
      streaming = input.stream === true;
      requestedModel = selectRequestedModel(input.model);
      if (!Array.isArray(input.messages) || !input.messages.length) {
        throw new Error("messages deve ser uma lista não vazia.");
      }
      if (input.stream !== undefined && typeof input.stream !== "boolean") {
        throw new Error("stream deve ser um booleano.");
      }
      input = claude ? claudeRequest(input) : openAIRequest(input);
      input.model = requestedModel;
      input.stream ??= false;
    } catch (error) {
      return generationError(400, error instanceof SyntaxError ? "JSON inválido." : (error as Error).message);
    }

    /* O resultado que volta fecha a chamada pendente: a diferença de tempo é o custo real da execução. */
    if (dashboard && telemetryStore?.recordRun) {
      for (const message of input.messages ?? []) {
        if (message?.role !== "tool") continue;
        const id = message?.tool_call_id;
        const pending = typeof id === "string" ? pendingCalls.get(id) : undefined;
        if (!pending) continue;
        pendingCalls.delete(id);
        const run: TelemetryRun = {
          model: pending.model, account: pending.account, kind: pending.kind, name: pending.name,
          duration_ms: Date.now() - pending.at, tokens: estimateTokens(message.content),
          source: "observado", calls: 0,
        };
        try { telemetryStore.recordRun(run); }
        catch (error) { console.error("Falha ao registrar execução:", error); }
      }
    }

    if (sources.length === removed.size) return generationError(503, "Adicione uma conta para gerar respostas.");

    if (isOrchestratorModel(requestedModel)) {
      const configured = orchestrator.getConfig().models;
      const available = availableModelsList().filter(model => configured.includes(model));
      let blocked: ModelCircuitError | undefined;
      const dispatchable = available.filter(model => {
        const error = gate.circuitError(model);
        blocked ??= error;
        return !error;
      });
      if (!dispatchable.length && blocked) {
        return generationError(blocked.status, blocked.message, failureHeaders(blocked, gate));
      }
      let plan: ReturnType<typeof orchestrator.plan>;
      try {
        plan = orchestrator.plan(dispatchable, candidate => gate.hasAvailableSlot(candidate), undefined, {
          body: input,
          headers: request.headers,
        });
      } catch (error) {
        return generationError(503, (error as Error).message);
      }

      let preparedCandidates: { candidate: (typeof plan.candidates)[number]; payload: Json }[];
      try {
        preparedCandidates = plan.candidates.map(candidate => ({
          candidate,
          payload: prepareModelPayload(input, candidate.model),
        }));
      } catch (error) {
        const status = error instanceof UpstreamError ? error.status : 400;
        return generationError(status, (error as Error).message);
      }

      if (!input.stream) {
        let lastError: unknown;
        let failoverFrom: Model | undefined;
        for (let i = 0; i < preparedCandidates.length; i++) {
          const { candidate, payload } = preparedCandidates[i];
          const hasFallback = i < preparedCandidates.length - 1;
          try {
            const effectivePayload = await applyVisionIfNeeded(candidate.model, payload, request.signal);
            const attemptMeta = {
              policy: hasFallback ? fastFailoverPolicy : undefined,
              maxAccountSwitches: hasFallback ? 2 : 6,
              source: "orchestrator" as const,
              decisionReason: failoverFrom ? ("failover" as const) : candidate.reason,
              taskKind: plan.task,
              failoverFrom,
            };
            const result = await runOrchestratedAttempt(
              candidate.model,
              effectivePayload,
              request.signal,
              attemptMeta,
              null,
              undefined,
            );
            const { completion } = result;
            orchestrator.recordRequestResolution(true, Boolean(failoverFrom));
            notifySnapshots?.();
            const headers: Record<string, string> = {
              "x-orchestrator-model": candidate.model,
              "x-orchestrator-reason": failoverFrom ? "failover" : candidate.reason,
              "x-orchestrator-attempts": String(i + 1),
            };
            if (plan.task) headers["x-orchestrator-task"] = plan.task;
            return Response.json(
              claude ? claudeMessage(completion.result(), candidate.model) : completion.result(),
              { headers },
            );
          } catch (error) {
            lastError = error;
            if (request.signal.aborted) {
              return generationError(499, "O cliente cancelou a requisição.");
            }
            if (isClientRejection(error)) {
              const status = error instanceof UpstreamError ? error.status : 400;
              return generationError(status, (error as Error).message.split("\n")[0]);
            }
            if (hasFallback) {
              failoverFrom = candidate.model;
              log("warn", "Orquestrador alternando após falha (" + (error instanceof Error ? error.message : String(error)).split("\n")[0] + ")", undefined, candidate.model);
            }
          }
        }
        orchestrator.recordRequestResolution(false, preparedCandidates.length > 1);
        const status = lastError instanceof UpstreamError ? lastError.status : 502;
        return generationError(status, ((lastError as Error)?.message ?? "Todos os modelos falharam.").split("\n")[0], failureHeaders(lastError, gate));
      }

      const control = new AbortController();
      const signal = AbortSignal.any([request.signal, control.signal]);
      const isMeaningfulChunk = (event: Json) => Boolean(event?.choices?.some((choice: Json) =>
        choice?.finish_reason
        || choice?.delta?.content
        || choice?.delta?.tool_calls?.length
        || choice?.delta?.refusal
        || choice?.delta?.reasoning_content,
      ));
      const body = new ReadableStream<Uint8Array>({
        start(controller) {
          let closed = false;
          const write = (text: string) => {
            if (closed) return false;
            try {
              controller.enqueue(encoder.encode(text));
              return true;
            } catch {
              closed = true;
              return false;
            }
          };
          const send = (type: string, data: Json) => {
            write("event: " + type + "\ndata: " + JSON.stringify({ type, ...data }) + "\n\n");
          };
          write(": connected\n\n");
          const heartbeat = setInterval(() => {
            if (claude) send("ping", {});
            else write(": ping\n\n");
          }, 15_000);
          void (async () => {
            let committed = false;
            let failoverFrom: Model | undefined;
            let lastError: unknown;
            try {
              for (let i = 0; i < preparedCandidates.length; i++) {
                const { candidate, payload } = preparedCandidates[i];
                const hasFallback = i < preparedCandidates.length - 1;
                const reason = failoverFrom ? "failover" : candidate.reason;
                if (!claude) {
                  write(
                    ": orchestrator model=" + candidate.model
                      + (plan.task ? " task=" + plan.task : "")
                      + " reason=" + reason + "\n\n",
                  );
                }
                let preCommitBuffer: Json[] = [];
                const claudeStream = claude ? new ClaudeStream(candidate.model, (type, data) => {
                  committed = true;
                  send(type, data);
                }) : undefined;
                try {
                  const effectivePayload = await applyVisionIfNeeded(candidate.model, payload, signal);
                  const attemptMeta = {
                    policy: hasFallback ? fastFailoverPolicy : undefined,
                    maxAccountSwitches: hasFallback ? 2 : 6,
                    source: "orchestrator" as const,
                    decisionReason: reason,
                    taskKind: plan.task,
                    failoverFrom,
                  };
                  const streamSink = (event: Json) => {
                    if (claudeStream) {
                      claudeStream.chunk(event);
                      return committed;
                    }
                    if (!committed) {
                      preCommitBuffer.push(event);
                      if (isMeaningfulChunk(event)) {
                        committed = true;
                        for (const buffered of preCommitBuffer) {
                          write("data: " + JSON.stringify(buffered) + "\n\n");
                        }
                        preCommitBuffer = [];
                      }
                      return committed;
                    }
                    write("data: " + JSON.stringify(event) + "\n\n");
                    return true;
                  };
                  const result = await runOrchestratedAttempt(
                    candidate.model,
                    effectivePayload,
                    signal,
                    attemptMeta,
                    streamSink,
                    () => { preCommitBuffer = []; },
                  );
                  const { completion } = result;
                  if (claudeStream) {
                    claudeStream.finish(claudeMessage(completion.result(), candidate.model));
                  } else {
                    if (!committed && preCommitBuffer.length) {
                      committed = true;
                      for (const buffered of preCommitBuffer) {
                        write("data: " + JSON.stringify(buffered) + "\n\n");
                      }
                      preCommitBuffer = [];
                    }
                    write("data: [DONE]\n\n");
                  }
                  orchestrator.recordRequestResolution(true, Boolean(failoverFrom));
                  notifySnapshots?.();
                  lastError = undefined;
                  break;
                } catch (error) {
                  lastError = error;
                  if (signal.aborted) break;
                  if (committed || isClientRejection(error)) {
                    orchestrator.recordRequestResolution(false, Boolean(failoverFrom));
                    write(errorFrame(claude, error));
                    lastError = undefined;
                    break;
                  }
                  if (hasFallback) {
                    failoverFrom = candidate.model;
                    log("warn", "Orquestrador alternando após falha (" + (error instanceof Error ? error.message : String(error)).split("\n")[0] + ")", undefined, candidate.model);
                  }
                }
              }
              if (lastError && !signal.aborted) {
                orchestrator.recordRequestResolution(false, preparedCandidates.length > 1);
                write(errorFrame(claude, lastError));
              }
            } finally {
              clearInterval(heartbeat);
              closed = true;
              try { controller.close(); } catch { /* já fechado */ }
            }
          })();
        },
        cancel() {
          control.abort();
        },
      });
      return new Response(body, {
        headers: plan.task ? { ...streamHeaders, "x-orchestrator-task": plan.task } : streamHeaders,
      });
    }

    const model = requestedModel;
    // O Playground sempre gera em streaming; o `stream` do cliente só define a saída.
    let payload: Json;
    try {
      payload = prepareModelPayload(input, model);
    } catch (error) {
      const status = error instanceof UpstreamError ? error.status : 400;
      return generationError(status, (error as Error).message);
    }

    if (!modelAvailable(model)) {
      return generationError(503, values.transportMode === "both"
        ? "Nenhuma conexão configurada oferece este modelo." : "A origem selecionada não oferece este modelo.");
    }

    // Um pedido idêntico que ainda está em voo (ou acabou de terminar) é reusado:
    // cobre a retentativa depois do timeout do cliente sem entrar de novo na fila.
    const route = values.transportMode === "both" ? `both:${values.priority}` : String(values.transportMode);
    const acquireFlightFor = async (effectivePayload: Json, signal: AbortSignal) => {
      const key = flights.key(model, effectivePayload, route);
      let flight = flights.find(key);
      if (!flight) {
        const startWait = Date.now();
        const lease = await gate.enter(model, signal);
        const queueMs = Date.now() - startWait;
        const raced = flights.get(key);
        if (raced) {
          lease.release();
          flight = raced;
        } else {
          flight = flights.create(key, lease, model, effectivePayload, queueMs);
        }
      }
      return { flight, key };
    };

    if (!input.stream) {
      try {
        const executeDirect = async (targetPayload: Json) => {
          const { flight: current, key } = await acquireFlightFor(targetPayload, request.signal);
          flights.attach(current, false);
          try {
            await flights.wait(current, request.signal);
            if (current.failure) throw current.failure;
            return current.completion!.result();
          } finally {
            flights.detach(current, key, false);
          }
        };
        const effectivePayload = await applyVisionIfNeeded(model, payload, request.signal);
        const result = await executeDirect(effectivePayload);
        return Response.json(claude ? claudeMessage(result, model) : result);
      } catch (error) {
        if (request.signal.aborted) {
          return generationError(499, "O cliente cancelou a requisição.");
        }
        if (error instanceof BusyError) {
          return generationError(429, error.message, { "retry-after": String(error.retryAfter) });
        }
        const status = error instanceof UpstreamError ? error.status : 502;
        return generationError(status, (error as Error).message.split("\n")[0], failureHeaders(error, gate));
      }
    }

    /* Streaming: cabeçalhos saem na hora e um heartbeat cobre a espera. */
    const control = new AbortController();
    const signal = AbortSignal.any([request.signal, control.signal]);
    const body = new ReadableStream<Uint8Array>({
      start(controller) {
        let closed = false;
        const write = (text: string) => {
          if (closed) return false;
          try {
            controller.enqueue(encoder.encode(text));
            return true;
          } catch {
            closed = true;
            return false;
          }
        };
        const send = (type: string, data: Json) => { write("event: " + type + "\ndata: " + JSON.stringify({ type, ...data }) + "\n\n"); };
        write(": connected\n\n");
        const heartbeat = setInterval(() => {
          if (claude) send("ping", {});
          else write(": ping\n\n");
        }, 15_000);
        void (async () => {
          let current: Awaited<ReturnType<typeof acquireFlightFor>>["flight"] | undefined;
          let key: string | undefined;
          const executeDirectStream = async (targetPayload: Json) => {
            const acquired = await acquireFlightFor(targetPayload, signal);
            current = acquired.flight;
            key = acquired.key;
            flights.attach(current, true);
            if (claude) {
              const stream = new ClaudeStream(model, send);
              for await (const event of flights.follow(current, signal)) stream.chunk(event);
              stream.finish(claudeMessage(current.completion!.result(), model));
            } else {
              for await (const event of flights.follow(current, signal)) {
                write("data: " + JSON.stringify(event) + "\n\n");
              }
              write("data: [DONE]\n\n");
            }
          };
          try {
            const effectivePayload = await applyVisionIfNeeded(model, payload, signal);
            await executeDirectStream(effectivePayload);
          } catch (error) {
            if (!signal.aborted) write(errorFrame(claude, error instanceof BusyError
              ? new UpstreamError(429, error.message, { "retry-after": String(error.retryAfter) }) : error));
          } finally {
            clearInterval(heartbeat);
            closed = true;
            try { controller.close(); } catch { /* já fechado */ }
            if (current && key) flights.detach(current, key, true);
          }
        })();
      },
      cancel() {
        control.abort();
      },
    });
    return new Response(body, {
      headers: streamHeaders,
    });
  };

  const handler = async (request: Request): Promise<Response> =>
    (await handleHttpRequest(request)) ?? errorResponse(false, 426, "Upgrade WebSocket requerido.");

  return {
    handler,
    handleFetch: handleHttpRequest,
    websocket: backendHub.websocket,
    backendHub,
    configuration,
    warmMetadata: () => Promise.all(allModels.map(model => lookupModelMetadata(model))),
    /* Aquece só até o teto global no boot: mantém a resposta rápida sem abrir todas as contas. */
    warm: () => {
      if (!gate.transportEnabled(false) || (gate.transportEnabled(true) && values.priority === "api"
        && sources.some(source => isNvidiaApi(source) && source.models.includes(defaultModel)))) {
        return Promise.resolve([]);
      }
      const targets = browsers.filter((browser): browser is NonNullable<typeof browser> => Boolean(browser))
        .slice(0, warmPoolCapacity(readSetting));
      return Promise.all(targets.map(async browser => {
        const context = await browser.get();
        warmPage(context, defaultModel, undefined, readSetting);
      }));
    },
    close: async () => {
      adminLifecycle.abort();
      flights.close();
      resources?.close();
      await backendHub.close({ keepBackendFile: Boolean(supervisorToken) });
      await Promise.all(browsers.map(browser => browser?.close()));
      await options.onClose?.();
    },
  };
}

export async function serveProxy(source: BrowserSource | (BrowserSource | NvidiaApiSource)[], dashboard?: Dashboard, options: HandlerOptions = {}) {
  const supervisorOrigin = process.env.PLAYGROUND_SUPERVISOR_PUBLIC_ORIGIN?.trim();
  const supervisorPid = Number(process.env.PLAYGROUND_SUPERVISOR_PID);
  const hubDefaults: BackendHubOptions = options.backendHub && !("handleRequest" in options.backendHub)
    ? { autoSpawnHost: true, ...options.backendHub }
    : options.backendHub
      ? {}
      : { autoSpawnHost: true };
  const proxy = buildProxy(
    Array.isArray(source) ? source : [source],
    generate,
    options.backendHub && "handleRequest" in options.backendHub
      ? options
      : { ...options, backendHub: hubDefaults },
    dashboard,
  );
  const server = Bun.serve<BackendWsData>({
    hostname: "127.0.0.1",
    port: options.port ?? Number(process.env.PLAYGROUND_PORT ?? 8788),
    maxRequestBodySize: 16 * 1024 * 1024,
    fetch(request, server) {
      server.timeout(request, 0);
      return proxy.handleFetch(request, server);
    },
    websocket: proxy.websocket,
  });
  await proxy.backendHub.start({
    url: supervisorOrigin || server.url.origin,
    pid: Number.isSafeInteger(supervisorPid) && supervisorPid > 0 ? supervisorPid : process.pid,
  });
  printConfiguration("serve", proxy.configuration());
  if (options.onListening) {
    options.onListening({ port: server.port!, url: server.url });
  } else {
    console.error("Aurea Playground proxy at " + server.url);
    if (dashboard) console.error("Dashboard: " + server.url);
  }
  void proxy.warmMetadata();
  void proxy.warm().catch(error => {
    const detail = error instanceof Error ? error.message : String(error);
    console.error("Playground: falha ao abrir o navegador no boot (" + detail + "); nova tentativa na primeira request.");
  });
  await new Promise<void>(resolve => {
    const stop = () => {
      process.off("SIGINT", stop);
      process.off("SIGTERM", stop);
      // Sem isto o Chromium sobrevive ao proxy e segura o perfil.
      void proxy.close().finally(() => {
        dashboard?.state.close();
        void server.stop(true);
        resolve();
      });
    };
    process.on("SIGINT", stop);
    process.on("SIGTERM", stop);
  });
}
