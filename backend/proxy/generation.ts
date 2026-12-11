import type { openDashboardState } from "../dashboard-state";
import type { AnyModel, Model } from "../models";
import { analyzeRequest, classifyName, estimateTokens, scaleToMeasured, type ItemKind, type NamedItem } from "../telemetry";
import { GLM_DEFAULT_MIN_OUTPUT_TOKENS } from "./config";
import { estimateMessagesTokens } from "./context";
import { abortError, isClientValidationMessage, ModelCircuitError, OrchestratorTimeoutError, OutputBudgetError, UpstreamError, classify, defaults, retryDelay, sleep, type Failure } from "./failures";
import type { Gate, GateLease } from "./gate";
import type { LiveChatStore } from "./live-chats";
import { Completion } from "./protocol";
import type { Json, Step, TimingBreakdown } from "./types";

export type PendingToolCall = { name: string; kind: ItemKind; model: AnyModel; account: string; at: number };

export type RunMetrics = {
  model: AnyModel;
  account: string;
  transport: "nvidia-api" | "playground";
  ttftMs?: number;
  durationMs: number;
  outputTokens: number;
  tokensPerSec?: number;
  timing?: TimingBreakdown;
};

export type RunOptions = {
  policy?: Partial<Record<Failure, { tries: number; base: number }>>;
  maxAccountSwitches?: number;
  queueMs?: number;
  skipTelemetry?: boolean;
  skipLiveChat?: boolean;
  onFirstEvent?: (ttftMs: number) => void;
  onEvent?: () => void;
  onComplete?: (metrics: RunMetrics) => void;
  onFailure?: (info: {
    model: AnyModel;
    account: string;
    transport: "nvidia-api" | "playground";
    failure: Failure;
    status?: number;
    durationMs: number;
    error: unknown;
    timing?: TimingBreakdown;
  }) => void;
};

type GenerationOptions = {
  accountId: (index: number) => string;
  gate: Pick<Gate, "cooldown" | "penalize" | "record" | "waitForCooldown"> & Partial<Pick<Gate, "circuitError" | "recordModelOutcome" | "revision">>;
  liveChats?: LiveChatStore;
  log: (level: "info" | "warn" | "error", message: string, account?: string, model?: AnyModel) => void;
  pendingCalls: Map<string, PendingToolCall>;
  policy: typeof defaults;
  state?: ReturnType<typeof openDashboardState>;
  showGlmReasoning: () => boolean;
  /** Troca a máscara após um stall local no Playground. */
  rotateDevice?: (index: number) => void | Promise<void>;
  transport: (index: number) => "nvidia-api" | "playground";
  upstream: (index: number, model: AnyModel, payload: Json, signal: AbortSignal) => Promise<{
    steps: AsyncGenerator<Step, void, void>;
  }>;
};

function describe(event: Json): string {
  if (!event || typeof event !== "object") return "";
  return String(event.detail ?? event.error?.message ?? event.title ?? event.message ?? "");
}

export function createRunner({ accountId, gate, liveChats, log, pendingCalls, policy, rotateDevice, state, showGlmReasoning, transport, upstream }: GenerationOptions) {
  /** Executa uma tentativa completa, empurrando cada chunk para `sink`. */
  return async function run(
    lease: GateLease, model: AnyModel, payload: Json, signal: AbortSignal,
    sink: ((event: Json) => boolean) | null, reset?: () => void, runOptions?: RunOptions,
  ) {
    const started = Date.now();
    const activePolicy = runOptions?.policy ? { ...policy, ...runOptions.policy } : policy;
    const maxSwitches = runOptions?.maxAccountSwitches ?? 6;
    const tried = new Set<number>([lease.index]);
    const chatId = runOptions?.skipLiveChat ? undefined : liveChats?.start({
      account: accountId(lease.index),
      transport: transport(lease.index),
      model: model as Model,
      messages: payload.messages,
    });
    log("info", runOptions?.skipTelemetry ? "Visão iniciada" : "Geração iniciada", accountId(lease.index), model);
    let sameAccountAttempt = 0;
    let switches = 0;
    let retriedOutput = false;
    let overloadSeen = false;
    let kimi503Retries = 0;
    let kimi503CooldownLeft = 5_000;
    let retryWait = 0;
    const guardReasoning = model === "z-ai/glm-5.3-flash";
    const reasoningVisible = guardReasoning && showGlmReasoning();
    for (;;) {
      const index = lease.index;
      const account = accountId(index);
      const activeTransport = transport(index);
      sameAccountAttempt++;
      const attemptStarted = Date.now();
      const totalQueueMs = runOptions?.queueMs ?? null;
      const completion = new Completion();
      let status = 0;
      let headers: Record<string, string> = {};
      let detail = "";
      let sent = 0;
      let measured = false;
      let firstEventTtftMs: number | undefined;
      let firstEventAt: number | undefined;
      let attemptTtftMs: number | undefined;
      let revision: number | undefined;
      const attemptTiming: TimingBreakdown = {
        page_mode: activeTransport === "nvidia-api" ? "api" : undefined,
        queue_ms: totalQueueMs,
      };
      let pending = guardReasoning && sink ? [] as Json[] : undefined;
      let pendingSize = 0;
      const flush = () => {
        for (const event of pending ?? []) if (sink?.(event)) sent++;
        pending = undefined;
      };
      try {
        if (retryWait > 0) {
          await sleep(retryWait, signal);
          retryWait = 0;
        }
        await gate.waitForCooldown(signal, index);
        if (signal.aborted) throw abortError(signal);
        const circuitError = gate.circuitError?.(model, lease.recoveryProbe ? "probe" : "active");
        if (circuitError) throw circuitError;
        const dispatchedAt = Date.now();
        let firstOutputMs: number | undefined;
        revision = gate.revision?.(index);
        const { steps } = await upstream(index, model, payload, signal);
        for await (const step of steps) {
          if (step.kind === "timing") {
            Object.assign(attemptTiming, step.timing);
            continue;
          }
          if (step.kind === "meta") {
            status = step.status;
            headers = step.headers ?? {};
            continue;
          }
          const event = step.event;
          if (status >= 400) { detail ||= describe(event); continue; }
          if (event?.error) { detail ||= String(event.error?.message ?? event.error); continue; }
          if (!measured) {
            measured = true;
            firstEventAt = Date.now();
            firstEventTtftMs = firstEventAt - started;
            attemptTtftMs = Math.max(1, firstEventAt - dispatchedAt);
            runOptions?.onFirstEvent?.(firstEventTtftMs);
          }
          if (firstOutputMs === undefined && event?.choices?.some(({ delta, message }: Json) => {
            const output = delta ?? message;
            return output?.content || output?.tool_calls?.length || output?.refusal
              || (reasoningVisible && output?.reasoning_content);
          })) {
            firstOutputMs = Date.now() - dispatchedAt;
          }
          completion.apply(event);
          if (chatId) liveChats?.pushEvent(chatId, event);
          runOptions?.onEvent?.();
          if (!status || !sink) continue;
          if (pending) {
            pending.push(event);
            pendingSize += JSON.stringify(event).length;
            // shortcut: acima de 2 milhões de caracteres, prioriza streaming e libera o buffer.
            if (pendingSize >= 2_000_000 || event?.choices?.some(({ delta }: Json) =>
              delta?.content?.trim() || delta?.tool_calls?.length || delta?.refusal
              || (reasoningVisible && delta?.reasoning_content),
            )) flush();
          } else if (sink(event)) sent++;
        }
        if (signal.aborted) throw abortError(signal);
        if (status >= 400) throw new UpstreamError(status, detail || "O Playground recusou a requisição.", headers);
        if (detail) throw new UpstreamError(isClientValidationMessage(detail) ? 400 : 502, detail, headers);
        if (!completion.complete()) throw new UpstreamError(502, "Resposta de geração incompleta.", headers);
        if (guardReasoning && !sent && completion.truncatedWithoutAnswer()) {
          const { max_completion_tokens, ...nextPayload } = payload;
          const requested = Math.max(payload.max_tokens ?? 0, max_completion_tokens ?? 0);
          // Limite local da recuperação automática. O teto da NVIDIA pode ser menor.
          const budget = Math.min(32_768, Math.max(GLM_DEFAULT_MIN_OUTPUT_TOKENS, requested * 2));
          if (!retriedOutput && budget > requested) {
            console.error(`Playground: ${model} terminou sem saída; repetindo uma vez com max_tokens=${budget}.`);
            log("warn", "Resposta vazia. Nova tentativa com " + budget + " tokens.", account, model);
            retriedOutput = true;
            payload = { ...nextPayload, max_tokens: budget };
            if (chatId) liveChats?.resetAssistant(chatId);
            reset?.();
            continue;
          }
          throw new OutputBudgetError();
        }
        gate.recordModelOutcome?.(model, true, lease.recoveryProbe === true);
        const attemptMs = Date.now() - dispatchedAt;
        flush();
        completion.model = model;
        const usage = completion.usage;
        const total = usage?.total_tokens ?? (Number.isSafeInteger(usage?.prompt_tokens)
          && Number.isSafeInteger(usage?.completion_tokens) ? usage!.prompt_tokens + usage!.completion_tokens : undefined);
        const tokens = Number.isSafeInteger(total) && total >= 0 ? total : undefined;
        const elapsed = Date.now() - started;
        const measuredInput = Number.isSafeInteger(usage?.prompt_tokens) ? Number(usage!.prompt_tokens) : undefined;
        const measuredOutput = Number.isSafeInteger(usage?.completion_tokens) ? Number(usage!.completion_tokens) : undefined;
        const analysis = analyzeRequest(payload);
        const outputText = completion.choices.map(choice => choice?.message?.content ?? "").join("");
        const outputTokens = measuredOutput ?? estimateTokens(outputText);
        if (attemptTtftMs !== undefined && revision === gate.revision?.(index)) {
          const streamMs = attemptMs - attemptTtftMs;
          const generationMs = Math.max(1, streamMs >= 50 ? streamMs : attemptMs);
          gate.record(index, model, attemptTtftMs, outputTokens > 0 ? generationMs / outputTokens : undefined);
        }
        const streamMs = firstEventTtftMs !== undefined ? elapsed - firstEventTtftMs : elapsed;
        // O navegador pode entregar todos os chunks SSE em rajada no fim da resposta;
        // quando o intervalo de stream é irrisório, usa a duração total para não distorcer tok/s.
        const genMs = Math.max(1, streamMs >= 50 || elapsed < 50 ? streamMs : elapsed);
        const tokensPerSec = outputTokens > 0 ? Number((outputTokens / (genMs / 1000)).toFixed(1)) : undefined;

        /* Categorias de entrada: prompts, skills, tools e MCPs. */
        const declaredByKind = (kind: ItemKind) => analysis.declared.filter(item => item.kind === kind);
        const resultsByKind = (kind: ItemKind) => analysis.results.filter(item => item.kind === kind);
        const sum = (items: { tokens: number }[]) => items.reduce((out, item) => out + item.tokens, 0);
        const buckets: { kind: NamedItem["kind"]; name: string; tokens: number }[] = [
          { kind: "prompt", name: "prompt", tokens: sum(analysis.prompts) },
          { kind: "skill", name: "skill", tokens: sum(analysis.skills) },
          { kind: "tool", name: "tool", tokens: sum(declaredByKind("tool")) + sum(resultsByKind("tool")) },
          { kind: "mcp", name: "mcp", tokens: sum(declaredByKind("mcp")) + sum(resultsByKind("mcp")) },
        ];
        const estimatedInput = buckets.reduce((out, bucket) => out + bucket.tokens, 0);
        const scaled = measuredInput !== undefined && estimatedInput > 0
          ? scaleToMeasured(buckets.map(bucket => ({ ...bucket })), measuredInput, estimatedInput)
          : buckets.map(bucket => ({ ...bucket }));
        const inputTokens = measuredInput ?? estimatedInput;

        /* Chamadas feitas pelo modelo nesta resposta. */
        const callCounts = new Map<string, { kind: ItemKind; name: string; calls: number }>();
        for (const choice of completion.choices) {
          for (const call of choice?.message?.tool_calls ?? []) {
            const raw = call?.function?.name ?? "";
            if (!raw) continue;
            const classified = classifyName(raw);
            const key = classified.kind + ":" + classified.name;
            const current = callCounts.get(key) ?? { ...classified, calls: 0 };
            current.calls++;
            callCounts.set(key, current);
            if (call?.id) {
              pendingCalls.set(call.id, {
                name: classified.name, kind: classified.kind, model, account, at: Date.now(),
              });
            }
          }
        }

        if (state && !runOptions?.skipTelemetry) {
          try { state.record(model, account, tokens, elapsed); }
          catch (error) {
            log("error", "Falha ao registrar uso", account, model);
            console.error("Falha ao registrar uso:", error);
          }
          const items = [
            ...analysis.prompts.map(item => ({ kind: "prompt", name: item.name, tokens: item.tokens, calls: 0 })),
            ...analysis.skills.map(item => ({ kind: "skill" as const, name: item.name, tokens: item.tokens, calls: 0 })),
            ...analysis.declared.map(item => ({ kind: item.kind, name: item.name, tokens: item.tokens, calls: 0 })),
            ...analysis.results.map(item => ({ kind: item.kind, name: item.name, tokens: item.tokens, calls: 0 })),
            ...[...callCounts.values()].map(item => ({ kind: item.kind, name: item.name, tokens: 0, calls: item.calls })),
          ];
          const scaledByKind = new Map(scaled.map(item => [item.kind, item.tokens]));
          const event = {
            model, account, transport: activeTransport,
            duration_ms: elapsed,
            measured: measuredInput !== undefined || measuredOutput !== undefined,
            input_tokens: inputTokens,
            output_tokens: outputTokens,
            total_tokens: inputTokens + outputTokens,
            prompt_tokens: scaledByKind.get("prompt") ?? 0,
            tool_tokens: scaledByKind.get("tool") ?? 0,
            skill_tokens: scaledByKind.get("skill") ?? 0,
            mcp_tokens: scaledByKind.get("mcp") ?? 0,
            declared_tools: declaredByKind("tool").length,
            declared_mcps: declaredByKind("mcp").length,
            declared_skills: declaredByKind("skill").length + analysis.skills.length,
            tool_calls: [...callCounts.values()].filter(item => item.kind === "tool").reduce((out, item) => out + item.calls, 0),
            mcp_calls: [...callCounts.values()].filter(item => item.kind === "mcp").reduce((out, item) => out + item.calls, 0),
            skill_calls: [...callCounts.values()].filter(item => item.kind === "skill").reduce((out, item) => out + item.calls, 0),
          };
          try { state.recordTelemetry?.(event, items); }
          catch (error) {
            log("error", "Falha ao registrar telemetria", account, model);
            console.error("Falha ao registrar telemetria:", error);
          }
          const promptTokens = measuredInput ?? estimateMessagesTokens(payload.messages ?? [], payload.tools);
          log("info", `Geração concluída em ${(elapsed / 1000).toFixed(1)} s (${activeTransport}, entrada ${promptTokens} tokens ${measuredInput === undefined ? "estimados" : "medidos"}, fila ${totalQueueMs ?? "?"} ms, primeiro evento ${attemptTtftMs ?? "?"} ms, primeira saída ${firstOutputMs ?? "?"} ms após despacho)`, account, model);
        }
        if (chatId) {
          liveChats?.finish(chatId, "completed", {
            usage: completion.usage,
            finish_reason: completion.choices[0]?.finish_reason ?? null,
          });
        }
        runOptions?.onComplete?.({
          model, account, transport: activeTransport,
          ttftMs: firstEventTtftMs, durationMs: elapsed, outputTokens, tokensPerSec,
          timing: {
            ...attemptTiming,
            first_byte_ms: firstEventAt !== undefined ? firstEventAt - attemptStarted : null,
            stream_ms: firstEventAt !== undefined ? Math.max(0, Date.now() - firstEventAt) : null,
            total_ms: Math.max(0, Date.now() - started) + (totalQueueMs ?? 0),
            http_status: attemptTiming.http_status ?? (status || 200),
          },
        });
        return completion;
      } catch (error) {
        const failureTiming: TimingBreakdown = {
          ...attemptTiming,
          first_byte_ms: firstEventAt !== undefined ? firstEventAt - attemptStarted : null,
          stream_ms: firstEventAt !== undefined ? Math.max(0, Date.now() - firstEventAt) : null,
          total_ms: Math.max(0, Date.now() - started) + (totalQueueMs ?? 0),
          http_status: attemptTiming.http_status ?? (error instanceof UpstreamError ? error.status : (status || null)),
        };
        if (error instanceof OutputBudgetError) {
          log("error", "Limite de saída atingido sem resposta", account, model);
          if (chatId) liveChats?.finish(chatId, "failed", { error: error.message });
          runOptions?.onFailure?.({
            model, account, transport: activeTransport,
            failure: "server", status: error.status, durationMs: Date.now() - started, error,
            timing: failureTiming,
          });
          throw error;
        }
        if (error instanceof ModelCircuitError) {
          if (chatId) liveChats?.finish(chatId, "failed", { error: error.message });
          throw error;
        }
        const failure = classify(error);
        const clientAborted = signal.aborted
          && !(signal.reason instanceof OrchestratorTimeoutError)
          && !(error instanceof OrchestratorTimeoutError);
        const code = error instanceof UpstreamError ? " · HTTP " + error.status : "";
        const reason = (error instanceof Error ? error.message : String(error)).split("\n")[0];
        const retry = activePolicy[failure] ?? defaults[failure];
        const { tries, base } = retry;
        const is429 = error instanceof UpstreamError && error.status === 429;
        const wait = retryDelay(sameAccountAttempt, base, error, is429 ? retry.cooldown429 : 0);
        // A API registra o status na telemetria e lança o erro antes de emitir meta.
        const upstreamStatus = status || attemptTiming.http_status;
        const kimi503 = model === "moonshotai/kimi-k3.1-pro"
          && (upstreamStatus === 503 || (error instanceof UpstreamError && error.status === 503));
        if (kimi503 && sent === 0 && !signal.aborted && kimi503Retries < 5) {
          kimi503Retries++;
          retryWait = Math.min(kimi503CooldownLeft, retryDelay(kimi503Retries, activePolicy.server.base, error));
          kimi503CooldownLeft -= retryWait;
          log("warn", "Nova tentativa em " + Math.round(retryWait) + " ms" + code, account, model);
          if (chatId) liveChats?.resetAssistant(chatId);
          reset?.();
          continue;
        }
        const upstreamOverload = kimi503 || upstreamStatus === 503 || upstreamStatus === 504;
        const probeFailed = lease.recoveryProbe && (failure === "server" || failure === "stall");
        const allowOverloadSwitch = upstreamOverload && !overloadSeen && !kimi503;
        overloadSeen ||= upstreamOverload;
        if (!clientAborted && (upstreamOverload || probeFailed)) {
          gate.recordModelOutcome?.(model, false, lease.recoveryProbe === true);
        }
        const modelUnavailable = lease.recoveryProbe && !probeFailed && !upstreamOverload
          ? undefined : gate.circuitError?.(model, "active");
        const currentSource = revision === gate.revision?.(index);
        if (currentSource && !clientAborted && failure !== "client") gate.record(index, model);
        if (failure === "rate_limit" && !clientAborted) {
          if (wait > 0) {
            if (currentSource) gate.cooldown(wait, index);
            if (is429) error.headers["retry-after"] = String(Math.ceil(wait / 1000));
          }
        } else if (currentSource && failure !== "client" && !clientAborted && !upstreamOverload) {
          gate.penalize(index, failure);
        }

        if (failure === "stall" && !upstreamOverload && !overloadSeen
          && !clientAborted && activeTransport === "playground") {
          try {
            await rotateDevice?.(index);
          } catch (error) {
            log("warn", "Falha ao trocar a máscara de dispositivo", account, model);
            console.error("Playground: falha ao trocar a máscara de dispositivo:", error);
          }
        }

        // Antes de enviar bytes ao cliente, tenta trocar imediatamente para outro perfil/API livre.
        if (sent === 0 && !signal.aborted && !modelUnavailable && failure !== "client"
          && (!overloadSeen || allowOverloadSwitch) && switches < maxSwitches) {
          const preferTier = activeTransport === "playground"
            ? 1
            : (!allowOverloadSwitch && (failure === "rate_limit" || failure === "auth") ? 1 : 0);
          const nextIndex = lease.switchAccount(tried, preferTier, allowOverloadSwitch);
          if (nextIndex !== null) {
            tried.add(nextIndex);
            switches++;
            sameAccountAttempt = 0;
            const nextAccount = accountId(nextIndex);
            if (chatId) liveChats?.switchAccount(chatId, nextAccount, transport(nextIndex));
            log("warn", "Falha em " + account + "; alternando para " + nextAccount + code, nextAccount, model);
            console.error(`Playground: ${model} falhou em ${account} [${failure}${upstreamStatus ? " " + upstreamStatus : ""}]: ${reason}; alternando para ${nextAccount}`);
            reset?.();
            continue;
          }
        }

        // Depois de enviar bytes ao cliente ou sem contas alternativas, respeita o limite na mesma conta.
        if (overloadSeen || modelUnavailable || lease.recoveryProbe || failure === "auth" || sent > 0 || sameAccountAttempt >= tries || signal.aborted || (is429 && wait >= 60_000)) {
          log(clientAborted ? "info" : "error", clientAborted ? "Geração cancelada" : "Geração falhou" + code, account, model);
          console.error(`Playground: ${model} desistiu após ${sameAccountAttempt} tentativa(s) [${failure}${upstreamStatus ? " " + upstreamStatus : ""}]: ${reason}`);
          if (chatId) liveChats?.finish(chatId, clientAborted ? "cancelled" : "failed", { error: reason });
          if (!clientAborted) {
            runOptions?.onFailure?.({
              model, account, transport: activeTransport,
              failure, status: error instanceof UpstreamError ? error.status : (status || undefined),
              durationMs: Date.now() - started, error,
              timing: failureTiming,
            });
          }
          throw modelUnavailable ?? error;
        }
        log("warn", "Nova tentativa em " + Math.round(wait) + " ms" + code, account, model);
        console.error(`Playground: ${model} tentativa ${sameAccountAttempt} falhou [${failure}${status ? " " + status : ""}]: ${reason}; repetindo em ${Math.round(wait)} ms`);
        if (chatId) liveChats?.resetAssistant(chatId);
        reset?.();
        await sleep(wait, signal);
      }
    }
  };
}
