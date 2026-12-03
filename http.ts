import type { BrowserContext, Page } from "playwright";
import { adapters, selectModel, submitPrompt, type Model } from "./cli";
import { createContextLengthLookup } from "./model-metadata";
import { openDashboardState } from "./dashboard-state";

type Json = Record<string, any>;

/* ------------------------------------------------------------------ *
 * Normalização da entrada
 * ------------------------------------------------------------------ */

function object(value: unknown, field: string): Json {
  if (!value || typeof value !== "object" || Array.isArray(value)) {
    throw new Error(field + " deve ser um objeto.");
  }
  return value as Json;
}

function blocks(value: unknown): Json[] {
  if (typeof value === "string") return [{ type: "text", text: value }];
  if (!Array.isArray(value)) throw new Error("content deve ser texto ou uma lista de blocos.");
  return value.map(block => object(block, "content block"));
}

function textBlock(block: Json): string {
  if (block.type !== "text" || typeof block.text !== "string") {
    throw new Error("Bloco de texto inválido ou não suportado.");
  }
  return block.text;
}

function openAIRequest(input: Json): Json {
  const { reasoning, include, prompt_cache_key, ...result } = input;
  if (reasoning === undefined) return result;
  const options = object(reasoning, "reasoning");
  if (options.effort !== undefined) {
    if (!["none", "low", "medium", "high"].includes(options.effort)
      && !(result.model === "z-ai/glm-5.3-flash" && options.effort === "max")) {
      throw new Error("reasoning.effort deve ser none, low, medium ou high.");
    }
    result.reasoning_effort ??= options.effort;
  } else if (options.enabled === false) {
    result.reasoning_effort ??= "none";
  }
  return result;
}

function claudeRequest(input: Json): Json {
  const { messages, system, tools, tool_choice, stop_sequences, ...options } = input;
  const result: Json = {
    model: options.model,
    max_tokens: options.max_tokens,
    temperature: options.temperature,
    top_p: options.top_p,
    stream: options.stream,
    stop: stop_sequences,
    messages: [],
  };
  if (system !== undefined) {
    result.messages.push({ role: "system", content: blocks(system).map(textBlock).join("\n") });
  }
  for (const item of messages) {
    const { role, content } = object(item, "message");
    if (role !== "assistant" && role !== "user") throw new Error("role inválido.");
    const parts = blocks(content);
    const text: string[] = [];
    const calls: Json[] = [];
    for (const part of parts) {
      if (part.type === "tool_use" && role === "assistant") {
        calls.push({
          id: part.id, type: "function",
          function: { name: part.name, arguments: JSON.stringify(object(part.input, "tool input")) },
        });
      } else if (part.type === "tool_result" && role === "user") {
        if (typeof part.tool_use_id !== "string") throw new Error("tool_use_id inválido.");
        const output = part.content === undefined ? "" : blocks(part.content).map(textBlock).join("\n");
        result.messages.push({
          role: "tool", tool_call_id: part.tool_use_id,
          content: part.is_error ? "Error: " + output : output,
        });
      } else {
        text.push(textBlock(part));
      }
    }
    if (text.length || calls.length) {
      result.messages.push({
        role, content: text.length ? text.join("\n") : null,
        ...(calls.length ? { tool_calls: calls } : {}),
      });
    }
  }
  if (tools !== undefined) {
    if (!Array.isArray(tools)) throw new Error("tools deve ser uma lista.");
    result.tools = tools.map(item => {
      const tool = object(item, "tool");
      if ((tool.type && tool.type !== "custom") || typeof tool.name !== "string" || !tool.name) {
        throw new Error("Use ferramentas personalizadas com nome e input_schema.");
      }
      return {
        type: "function",
        function: { name: tool.name, description: tool.description, parameters: object(tool.input_schema, "input_schema") },
      };
    });
  }
  if (tool_choice !== undefined) {
    const choice = object(tool_choice, "tool_choice");
    if (choice.type === "tool" && typeof choice.name === "string") {
      result.tool_choice = { type: "function", function: { name: choice.name } };
    } else if (["auto", "any", "none"].includes(choice.type)) {
      result.tool_choice = choice.type === "any" ? "required" : choice.type;
    } else {
      throw new Error("tool_choice inválido.");
    }
    if (choice.disable_parallel_tool_use) result.parallel_tool_calls = false;
  }
  return result;
}

/* ------------------------------------------------------------------ *
 * Falhas, classificação e retry
 * ------------------------------------------------------------------ */

class UpstreamError extends Error {
  constructor(public status: number, message: string, public headers: Record<string, string> = {}) {
    super(message);
  }
}

class OutputBudgetError extends UpstreamError {
  constructor() {
    super(502, "O GLM atingiu o limite de saída sem gerar texto nem ferramentas. Aumente --glm-min-output-tokens ou compacte a conversa.");
  }
}

class BusyError extends Error {
  constructor(public retryAfter: number, message = "O Playground está ocupado.") {
    super(message);
  }
}

type Failure = "captcha" | "rate_limit" | "consent" | "auth" | "client" | "browser" | "stall" | "server";

/** Cada tentativa cunha um token de captcha novo, logo o custo não é zero. */
const defaults: Record<Failure, { tries: number; base: number }> = {
  captcha: { tries: 3, base: 0 },        // token inválido/expirado: página nova, sem espera
  // O 529 é a plataforma congestionada; esperar 8 s e depois 16 s castiga o cliente.
  rate_limit: { tries: 4, base: 2_000 },
  stall: { tries: 2, base: 1_000 },
  browser: { tries: 4, base: 2_000 },
  server: { tries: 3, base: 1_500 },
  consent: { tries: 2, base: 1_000 },
  auth: { tries: 0, base: 0 },
  client: { tries: 1, base: 0 },         // 4xx que não é captcha/rate limit: repetir não ajuda
};

function classify(error: unknown): Failure {
  const status = error instanceof UpstreamError ? error.status : 0;
  const message = error instanceof Error ? error.message : String(error);
  if (/captcha|token is invalid/i.test(message)) return "captcha";
  if (status === 429 || status === 529 || /rate.?limit|too many|queue/i.test(message)) return "rate_limit";
  if (status === 401 || status === 403) return "auth";
  if (/Aviso de uso pendente|aviso de privacidade|Acknowledge/i.test(message)) return "consent";
  if (/parou de enviar|não iniciou a geração|Timeout/i.test(message)) return "stall";
  if (/interrompeu|Target closed|has been closed|crash|browser|Navegador indisponível/i.test(message)) return "browser";
  if (status >= 400 && status < 500) return "client";
  return "server";
}

function sleep(ms: number, signal?: AbortSignal) {
  return new Promise<void>((resolve, reject) => {
    if (signal?.aborted) {
      reject(new UpstreamError(499, "O cliente cancelou a requisição."));
      return;
    }
    const done = () => {
      if (timer) clearTimeout(timer);
      signal?.removeEventListener("abort", onAbort);
      resolve();
    };
    const onAbort = () => {
      if (timer) clearTimeout(timer);
      signal?.removeEventListener("abort", onAbort);
      reject(new UpstreamError(499, "O cliente cancelou a requisição."));
    };
    const timer = ms > 0 ? setTimeout(done, ms) : undefined;
    signal?.addEventListener("abort", onAbort, { once: true });
    if (ms <= 0) done();
  });
}

function retryDelay(failure: Failure, attempt: number, base: number, error: unknown) {
  if (!base) return 0;
  const header = error instanceof UpstreamError ? error.headers["retry-after"] : undefined;
  const suggested = header && /^\d+$/.test(header) ? Number(header) * 1_000 : 0;
  const exponential = base * 2 ** (attempt - 1);
  return Math.min(60_000, Math.max(suggested, exponential)) * (1 + Math.random() * 0.25);
}

/* ------------------------------------------------------------------ *
 * SSE
 * ------------------------------------------------------------------ */

class SseParser {
  private buffer = "";
  done = false;

  push(text: string): Json[] {
    this.buffer += text;
    const blocks = this.buffer.split(/\r?\n\r?\n/);
    this.buffer = blocks.pop() ?? "";
    const events: Json[] = [];
    for (const block of blocks) {
      for (const line of block.split(/\r?\n/)) {
        if (!line.startsWith("data:")) continue;
        const data = line.slice(5).trim();
        if (!data) continue;
        if (data === "[DONE]") {
          this.done = true;
          return events;
        }
        try {
          events.push(JSON.parse(data));
        } catch {
          // Fragmento incompleto: o Playground só emite JSON por evento.
        }
      }
    }
    return events;
  }
}

function describe(event: Json): string {
  if (!event || typeof event !== "object") return "";
  return String(event.detail ?? event.error?.message ?? event.title ?? event.message ?? "");
}

/* ------------------------------------------------------------------ *
 * Canal assíncrono (binding do navegador -> proxy)
 * ------------------------------------------------------------------ */

function channel<T>() {
  const buffer: T[] = [];
  let wake: (() => void) | null = null;
  let closed = false;
  let failure: unknown = null;
  const ping = () => { const fn = wake; wake = null; fn?.(); };
  const iterator = async function* (): AsyncGenerator<T> {
    for (;;) {
      if (buffer.length) { yield buffer.shift() as T; continue; }
      if (failure) throw failure;
      if (closed) return;
      await new Promise<void>(resolve => { wake = resolve; });
    }
  };
  return {
    push(value: T) { if (closed) return; buffer.push(value); ping(); },
    fail(error: unknown) { if (closed) return; failure = error; closed = true; ping(); },
    close() { if (closed) return; closed = true; ping(); },
    [Symbol.asyncIterator]: iterator,
  };
}

/* ------------------------------------------------------------------ *
 * Captura incremental dentro da página
 *
 * `route.continue` do Playwright só entrega o corpo depois que o stream
 * termina. Aqui o próprio fetch do Playground é instrumentado: ele recebe o
 * nosso payload, entrega uma cópia do stream para o site (intacta) e empurra
 * os bytes do SSE para o proxy enquanto chegam.
 * ------------------------------------------------------------------ */

const TAP = `(payloadJson) => {
  window.__aureaPayload = payloadJson ? JSON.parse(payloadJson) : null;
  const original = window.fetch;
  let reporting = Promise.resolve();
  const report = (message) => {
    reporting = reporting.then(() => {
      if (typeof window.__aurea === "function") return window.__aurea(message);
    }).catch(() => {});
  };
  window.fetch = async function (input, init) {
    let url = "";
    try { url = typeof input === "string" ? input : (input && input.url) || ""; } catch (error) { url = ""; }
    const method = String((init && init.method) || (input && input.method) || "GET").toUpperCase();
    if (method !== "POST" || url.indexOf("/v2/predict/") === -1) return original.apply(this, arguments);
    const payload = window.__aureaPayload;
    if (!payload) return original.apply(this, arguments);
    let originalBody = {};
    try { originalBody = typeof init.body === "string" ? JSON.parse(init.body) : {}; } catch (error) { originalBody = {}; }
    // O Playground anexa ferramentas de exemplo; só as do cliente chegam ao upstream.
    if (!payload.tools) { delete originalBody.tools; delete originalBody.tool_choice; }
    const body = JSON.stringify({ ...originalBody, ...payload });
    let response;
    try {
      response = await original.call(this, input, Object.assign({}, init, { body }));
    } catch (error) {
      report({ type: "fail", message: String((error && error.message) || error) });
      throw error;
    }
    report({ type: "res", status: response.status, headers: {
      "content-type": response.headers.get("content-type") || "",
      "retry-after": response.headers.get("retry-after") || "",
    } });
    if (!response.body) {
      report({ type: "end" });
      return response;
    }
    const pair = response.body.tee();
    (async () => {
      const reader = pair[1].getReader();
      const decoder = new TextDecoder();
      for (;;) {
        const chunk = await reader.read();
        if (chunk.done) break;
        report({ type: "data", text: decoder.decode(chunk.value, { stream: true }) });
      }
      report({ type: "end" });
    })().catch((error) => report({ type: "fail", message: String((error && error.message) || error) }));
    return new Response(pair[0], { status: response.status, statusText: response.statusText, headers: response.headers });
  };
}`;

export type Step =
  | { kind: "meta"; status: number; headers: Record<string, string> }
  | { kind: "event"; event: Json };

export type Predict = (
  context: BrowserContext, model: Model, input: Json, signal: AbortSignal,
) => AsyncGenerator<Step, void, void>;

function chatText(input: Json): string {
  const messages = Array.isArray(input.messages) ? input.messages : [];
  const last = messages.findLast((message: Json | null) => message?.role === "user");
  const content = typeof last?.content === "string"
    ? last.content
    : Array.isArray(last?.content)
      ? last.content.filter((part: Json) => part?.type === "text").map((part: Json) => String(part.text ?? "")).join("\n")
      : "";
  return content.trim().slice(0, 1000) || "Continue.";
}

/**
 * Extrai a mensagem de um corpo de erro, que pode ser JSON ou texto puro.
 * O Playground devolve `{detail}` em 4xx e `{error:{message}}` em falhas do stream.
 */
function problemText(raw: string) {
  const text = raw.trim();
  if (!text) return "";
  try {
    const body = JSON.parse(text);
    return String(body?.detail ?? body?.error?.message ?? body?.message ?? "").slice(0, 300);
  } catch {
    return text.slice(0, 300);
  }
}

/* ------------------------------------------------------------------ *
 * Pool de páginas pré-hidratadas
 *
 * A navegação é o custo fixo da requisição: o React hidrata e o hCaptcha sobe
 * de novo (~2 s) a cada página nova. Manter uma página já hidratada por modelo
 * e repor a reserva em background tira esse custo do caminho crítico.
 * ------------------------------------------------------------------ */

const spares = new WeakMap<BrowserContext, Map<Model, Promise<Page>>>();

function spareMap(context: BrowserContext) {
  let map = spares.get(context);
  if (!map) {
    map = new Map();
    spares.set(context, map);
  }
  return map;
}

/** Deixa uma página pronta para o próximo pedido. Idempotente por modelo. */
export function warmPage(context: BrowserContext, model: Model) {
  const map = spareMap(context);
  if (map.has(model)) return;
  const pending = (async () => {
    const page = await context.newPage();
    await page.addInitScript({ content: "(" + TAP + ")(null);" });
    await page.goto(adapters[model].page, { waitUntil: "domcontentloaded", timeout: 30_000 });
    // O textarea existe no HTML; ele basta para saber que dá para preencher.
    await page.getByRole("textbox", { name: "chat prompt", exact: true })
      .waitFor({ state: "attached", timeout: 20_000 });
    return page;
  })();
  map.set(model, pending);
  void pending.catch(() => {
    if (map.get(model) === pending) map.delete(model);
  });
}

async function takePage(context: BrowserContext, model: Model): Promise<{ page: Page; warm: boolean }> {
  const map = spareMap(context);
  const pending = map.get(model);
  if (pending) {
    map.delete(model);
    try {
      const page = await pending;
      if (!page.isClosed()) return { page, warm: true };
    } catch {
      // A reserva falhou (contexto reiniciado, por exemplo): abre uma nova.
    }
  }
  return { page: await context.newPage(), warm: false };
}

export async function* generate(
  context: BrowserContext, model: Model, input: Json, signal: AbortSignal,
): AsyncGenerator<Step, void, void> {
  if (signal.aborted) throw new UpstreamError(499, "O cliente cancelou a requisição.");
  const { page, warm } = await takePage(context, model);
  const steps = channel<Step>();
  const parser = new SseParser();
  const closePage = () => { void page.close().catch(() => {}); };
  let settled = false;
  let timer: ReturnType<typeof setTimeout> | undefined;
  let status = 0;
  let headers: Record<string, string> = {};
  let contentType = "";
  let raw = "";
  const stallMs = integer(process.env.PLAYGROUND_STALL_TIMEOUT, 300_000);

  /** Traduz o que sobrou do corpo em erro de upstream, quando for o caso. */
  const problem = () => {
    if (status >= 400) {
      return new UpstreamError(status, problemText(raw) || "O Playground recusou a requisição.", headers);
    }
    // Com a fila cheia a plataforma responde 200 JSON em vez do stream.
    if (raw && contentType.includes("json")) {
      try {
        const body = JSON.parse(raw);
        if (Array.isArray(body?.queues)) {
          const depth = Number(body.queues[0]?.queueDepth ?? 0);
          return new UpstreamError(529, "O Playground enfileirou a requisição (" + depth + " na fila).", { "retry-after": "5" });
        }
      } catch { /* corpo não é JSON */ }
    }
    return null;
  };

  const arm = (ms: number, reason: string) => {
    if (timer) clearTimeout(timer);
    timer = setTimeout(() => {
      if (settled) return;
      settled = true;
      steps.fail(new UpstreamError(504, reason));
    }, ms);
  };

  const onAbort = () => {
    if (settled) return;
    settled = true;
    steps.fail(new UpstreamError(499, "O cliente cancelou a requisição."));
    closePage();
  };

  signal.addEventListener("abort", onAbort, { once: true });
  try {
    await page.exposeFunction("__aurea", (message: Json) => {
      if (!message || typeof message !== "object" || settled) return;
      if (message.type === "res") {
        status = Number(message.status) || 0;
        headers = message.headers ?? {};
        contentType = headers["content-type"] ?? "";
        arm(stallMs, "O Playground parou de enviar dados.");
        steps.push({ kind: "meta", status, headers });
      } else if (message.type === "data") {
        arm(stallMs, "O Playground parou de enviar dados.");
        const text = String(message.text ?? "");
        // Erro chega como JSON cru; só o sucesso é SSE.
        if (status >= 400 || contentType.includes("json")) raw += text;
        else {
          for (const event of parser.push(text)) steps.push({ kind: "event", event });
          if (parser.done) {
            settled = true;
            steps.close();
          }
        }
      } else if (message.type === "end") {
        settled = true;
        const failure = problem();
        if (failure) steps.fail(failure);
        else steps.close();
      } else if (message.type === "fail") {
        // O site aborta o corpo em respostas de erro; o status manda mais que o aborto.
        settled = true;
        steps.fail(problem() ?? new UpstreamError(502, "O navegador interrompeu a requisição do Playground."));
      }
    });

    if (!warm) {
      await page.addInitScript({ content: "(" + TAP + ")(null);" });
      await page.goto(adapters[model].page, { waitUntil: "domcontentloaded", timeout: 30_000 });
    }
    await page.evaluate(payload => { (window as any).__aureaPayload = payload; }, input);
    if (signal.aborted) throw new UpstreamError(499, "O cliente cancelou a requisição.");

    arm(integer(process.env.PLAYGROUND_FIRST_BYTE_TIMEOUT, 300_000), "O Playground não iniciou a geração.");
    void submitPrompt(page, chatText(input), false, false).catch(error => {
      if (settled) return;
      settled = true;
      steps.fail(error);
    });

    yield* steps;
  } finally {
    if (timer) clearTimeout(timer);
    signal.removeEventListener("abort", onAbort);
    closePage();
    warmPage(context, model);
  }
}

/* ------------------------------------------------------------------ *
 * Acumulação de chunks (equivalente ao antigo completionFromStream)
 * ------------------------------------------------------------------ */

class Completion {
  id?: string;
  created?: number;
  model?: string;
  usage?: Json;
  choices: Json[] = [];

  apply(chunk: Json) {
    if (!chunk || typeof chunk !== "object") return;
    this.id ??= chunk.id;
    this.created ??= chunk.created;
    this.model ??= chunk.model;
    if (chunk.usage) this.usage = chunk.usage;
    for (const part of chunk.choices ?? []) {
      const index = part.index ?? 0;
      const choice = this.choices[index] ??= {
        index, finish_reason: null, message: { role: "assistant", content: null },
      };
      if (part.finish_reason) choice.finish_reason = part.finish_reason;
      if (part.stop_reason != null) choice.stop_reason = part.stop_reason;
      const message = choice.message;
      if (part.delta?.content) message.content = (message.content ?? "") + part.delta.content;
      if (part.delta?.refusal) message.refusal = (message.refusal ?? "") + part.delta.refusal;
      if (part.delta?.reasoning_content) {
        message.reasoning_content = (message.reasoning_content ?? "") + part.delta.reasoning_content;
      }
      for (const delta of part.delta?.tool_calls ?? []) {
        message.tool_calls ??= [];
        const tool = message.tool_calls[delta.index ?? 0] ??= {
          type: "function", function: { name: "", arguments: "" },
        };
        tool.id ??= delta.id;
        tool.function.name += delta.function?.name ?? "";
        tool.function.arguments += delta.function?.arguments ?? "";
      }
    }
  }

  complete() {
    return this.choices.length > 0 && Array.from(this.choices).every(choice => choice?.finish_reason);
  }

  truncatedWithoutAnswer() {
    return this.choices.length > 0 && this.choices.every(({ message, finish_reason }) =>
      finish_reason === "length" && !message.content?.trim() && !message.tool_calls?.length && !message.refusal,
    );
  }

  result(): Json {
    return {
      object: "chat.completion",
      id: this.id, created: this.created, model: this.model,
      choices: this.choices,
      ...(this.usage ? { usage: this.usage } : {}),
    };
  }
}

function claudeMessage(result: Json, model: Model): Json {
  const choice = result.choices?.[0];
  if (!choice?.message || !choice.finish_reason) throw new Error("Resposta de geração incompleta.");
  const message = choice.message;
  const content: Json[] = [];
  if (message.content) content.push({ type: "text", text: message.content });
  for (const tool of message.tool_calls ?? []) {
    const args = tool.function.arguments;
    let input: Json = {};
    try {
      input = object(JSON.parse(args || "{}"), "tool input");
    } catch (error) {
      if (choice.finish_reason !== "length") throw error;
    }
    content.push({ type: "tool_use", id: tool.id, name: tool.function.name, input });
  }
  const sequence = choice.finish_reason === "stop" && typeof choice.stop_reason === "string"
    ? choice.stop_reason : null;
  const reasons: Record<string, string> = {
    stop: "end_turn", length: "max_tokens", tool_calls: "tool_use", content_filter: "refusal",
  };
  return {
    id: result.id ?? "msg_" + crypto.randomUUID(),
    type: "message", role: "assistant", model, content,
    stop_reason: sequence ? "stop_sequence" : reasons[choice.finish_reason] ?? "end_turn",
    stop_sequence: sequence,
    usage: { input_tokens: result.usage?.prompt_tokens ?? 0, output_tokens: result.usage?.completion_tokens ?? 0 },
  };
}

/** Emite eventos do protocolo Claude conforme os chunks chegam. */
class ClaudeStream {
  private started = false;
  private index = 0;
  private textOpen = false;

  constructor(private model: Model, private send: (type: string, data: Json) => void) {}

  private start(message: Json) {
    if (this.started) return;
    this.started = true;
    this.send("message_start", {
      message: {
        ...message, content: [], stop_reason: null, stop_sequence: null,
        usage: { ...message.usage, output_tokens: 0 },
      },
    });
  }

  chunk(event: Json) {
    const delta = event?.choices?.[0]?.delta;
    if (!delta?.content) return;
    this.start({
      id: event.id, type: "message", role: "assistant", model: this.model, content: [],
      stop_reason: null, stop_sequence: null, usage: { input_tokens: 0, output_tokens: 0 },
    });
    if (!this.textOpen) {
      this.send("content_block_start", { index: this.index, content_block: { type: "text", text: "" } });
      this.textOpen = true;
    }
    this.send("content_block_delta", {
      index: this.index, delta: { type: "text_delta", text: delta.content },
    });
  }

  finish(message: Json) {
    if (this.textOpen) {
      this.send("content_block_stop", { index: this.index });
      this.textOpen = false;
      this.index++;
    }
    const already = this.index > 0;
    this.start(message);
    for (const block of message.content ?? []) {
      if (already && block.type === "text") continue;
      const isTool = block.type === "tool_use";
      this.send("content_block_start", {
        index: this.index, content_block: isTool ? { ...block, input: {} } : { ...block, text: "" },
      });
      this.send("content_block_delta", {
        index: this.index,
        delta: isTool
          ? { type: "input_json_delta", partial_json: JSON.stringify(block.input) }
          : { type: "text_delta", text: block.text },
      });
      this.send("content_block_stop", { index: this.index });
      this.index++;
    }
    this.send("message_delta", {
      delta: { stop_reason: message.stop_reason, stop_sequence: message.stop_sequence },
      usage: { output_tokens: message.usage?.output_tokens ?? 0 },
    });
    this.send("message_stop", {});
  }
}

/* ------------------------------------------------------------------ *
 * Fila, disjuntor e ciclo de vida do navegador
 * ------------------------------------------------------------------ */

type Waiter = { wake: () => void };

/**
 * Semáforo com fila e cooldown compartilhado.
 *
 * Não há intervalo mínimo entre requisições: em uso normal `enter` resolve sem
 * esperar. Só 429/529 abre um cooldown temporário, impedindo que vários agentes
 * disparem novos captchas ao mesmo tempo depois de um rate limit.
 */
class Gate {
  private active = 0;
  private accounts: { active: number; perModel: Map<Model, number>; paused?: boolean; exclusive?: boolean }[];
  private next = 0;
  private queue = new Set<Waiter>();
  private until = 0;
  private cooldownTimer: ReturnType<typeof setTimeout> | undefined;

  constructor(
    private total: number | undefined,
    private perModelLimit: number,
    private capacity: number,
    private maxWait: number,
    exclusive: boolean[],
    private supports: (index: number, model: Model) => boolean,
  ) {
    this.accounts = exclusive.map(exclusive => ({ active: 0, perModel: new Map(), exclusive }));
  }

  add() {
    this.accounts.push({ active: 0, perModel: new Map() });
    this.wake();
  }

  pause(index: number, paused: boolean) {
    const account = this.accounts[index];
    if (paused && account.active) return false;
    account.paused = paused;
    this.wake();
    return true;
  }

  get capacityLimit() {
    return this.total ?? Math.max(2, this.accounts.length);
  }

  private availableAccount(model: Model) {
    if (Date.now() < this.until || this.active >= this.capacityLimit) return -1;
    for (let offset = 0; offset < this.accounts.length; offset++) {
      const index = (this.next + offset) % this.accounts.length;
      if (this.hasSlot(index, model)) return index;
    }
    return -1;
  }

  private hasSlot(index: number, model: Model) {
    const account = this.accounts[index];
    return !account.paused && this.supports(index, model)
      && (account.active === 0 || (this.accounts.length === 1 && !account.exclusive))
      && (account.perModel.get(model) ?? 0) < this.perModelLimit;
  }

  snapshot() {
    const cooldownMs = Math.max(0, this.until - Date.now());
    const canDispatch = cooldownMs === 0 && this.active < this.capacityLimit;
    return {
      queued: this.queue.size,
      cooldown_ms: cooldownMs,
      accounts: this.accounts.map((account, index) => ({
        in_flight: account.active,
        available: canDispatch && (Object.keys(adapters) as Model[]).some(model => this.hasSlot(index, model)),
      })),
    };
  }

  private wake() {
    // Acordar todos é necessário porque o primeiro da fila pode ser de um modelo
    // que ainda está no limite. Os waiters só saem do conjunto no `finally` da
    // própria espera; removê-los aqui abriria uma janela para perder um wake.
    for (const waiter of this.queue) waiter.wake();
  }

  cooldown(ms: number) {
    this.until = Math.max(this.until, Date.now() + ms);
    if (this.cooldownTimer) clearTimeout(this.cooldownTimer);
    // Uma vaga pode abrir poucos milissegundos antes do fim do cooldown. Sem
    // este despertar, o waiter voltaria a dormir até estourar o prazo da fila.
    this.cooldownTimer = setTimeout(() => {
      this.cooldownTimer = undefined;
      this.wake();
    }, Math.max(0, this.until - Date.now()) + 1);
    (this.cooldownTimer as any).unref?.();
    this.wake();
  }

  retryAfter() {
    return Math.max(1, Math.ceil((this.until - Date.now()) / 1_000));
  }

  async waitForCooldown(signal: AbortSignal) {
    while (Date.now() < this.until) {
      await sleep(this.until - Date.now(), signal);
    }
  }

  async enter(model: Model, signal: AbortSignal): Promise<{ index: number; release: () => void }> {
    const deadline = Date.now() + this.maxWait;
    let index: number;
    for (;;) {
      if (signal.aborted) throw new UpstreamError(499, "O cliente cancelou a requisição.");
      if (!this.accounts.length) throw new UpstreamError(503, "Adicione uma conta para gerar respostas.");
      index = this.availableAccount(model);
      if (index !== -1) break;
      if (Date.now() >= deadline) {
        throw new BusyError(this.retryAfter(), "O Playground não atendeu a requisição dentro do tempo da fila.");
      }
      if (this.queue.size >= this.capacity) {
        throw new BusyError(this.retryAfter(), "O Playground está com a fila cheia.");
      }
      const waiter: Waiter = { wake: () => {} };
      let timer: ReturnType<typeof setTimeout> | undefined;
      let expired = false;
      const onAbort = () => waiter.wake();
      try {
        await new Promise<void>(resolve => {
          waiter.wake = resolve;
          this.queue.add(waiter);
          timer = setTimeout(() => { expired = true; resolve(); }, Math.max(0, deadline - Date.now()));
          signal.addEventListener("abort", onAbort, { once: true });
        });
      } finally {
        if (timer) clearTimeout(timer);
        signal.removeEventListener("abort", onAbort);
        this.queue.delete(waiter);
      }
      if (expired) {
        throw new BusyError(this.retryAfter(), "O Playground não atendeu a requisição dentro do tempo da fila.");
      }
    }
    const account = this.accounts[index];
    this.next = (index + 1) % this.accounts.length;
    this.active++;
    account.active++;
    account.perModel.set(model, (account.perModel.get(model) ?? 0) + 1);
    let released = false;
    const release = () => {
      if (released) return;
      released = true;
      this.active--;
      account.active--;
      account.perModel.set(model, (account.perModel.get(model) ?? 1) - 1);
      this.wake();
    };
    return { index, release };
  }
}

export type BrowserSource = { account?: string; launch: (signal?: AbortSignal) => Promise<BrowserContext> };
export type NvidiaApiSource = {
  kind: "nvidia-api";
  account: string;
  models: readonly Model[];
  predict: (input: Json, signal: AbortSignal) => AsyncGenerator<Step, void, void>;
};
type ContextSource = BrowserContext | BrowserSource | NvidiaApiSource;

function isNvidiaApi(source: ContextSource): source is NvidiaApiSource {
  return (source as NvidiaApiSource).kind === "nvidia-api";
}

const nvidiaApi = "https://integrate.api.nvidia.com/v1";

async function* predictNvidiaApi(key: string, payload: Json, signal: AbortSignal): AsyncGenerator<Step, void, void> {
  const timeout = new AbortController();
  const controller = AbortSignal.any([signal, timeout.signal]);
  const stallMs = integer(process.env.PLAYGROUND_STALL_TIMEOUT, 300_000);
  let timer: ReturnType<typeof setTimeout> | undefined;
  const arm = (ms: number) => {
    clearTimeout(timer);
    timer = setTimeout(() => timeout.abort(), ms);
  };
  let reader: ReadableStreamDefaultReader<Uint8Array> | undefined;
  let response: Response | undefined;
  try {
    arm(integer(process.env.PLAYGROUND_FIRST_BYTE_TIMEOUT, 300_000));
    response = await fetch(nvidiaApi + "/chat/completions", {
      method: "POST",
      headers: { authorization: "Bearer " + key, "content-type": "application/json", accept: "text/event-stream" },
      body: JSON.stringify(payload),
      redirect: "error",
      signal: controller,
    });
    const retryAfter = response.headers.get("retry-after");
    const headers: Record<string, string> = retryAfter === null ? {} : { "retry-after": retryAfter };
    if (!response.ok) throw new UpstreamError(response.status, "A API da NVIDIA recusou a requisição (HTTP " + response.status + ").", headers);
    if (!response.body || !response.headers.get("content-type")?.includes("text/event-stream")) {
      throw new UpstreamError(502, "A API da NVIDIA retornou uma resposta fora do formato SSE.");
    }
    const parser = new SseParser();
    const decoder = new TextDecoder();
    reader = response.body.getReader();
    arm(stallMs);
    yield { kind: "meta", status: response.status, headers };
    while (!parser.done) {
      const chunk = await reader.read();
      if (chunk.done) break;
      arm(stallMs);
      for (const event of parser.push(decoder.decode(chunk.value, { stream: true }))) {
        if (event?.error) throw new UpstreamError(502, "A API da NVIDIA interrompeu o stream com erro.");
        yield { kind: "event", event };
      }
    }
  } catch (error) {
    if (signal.aborted) throw new UpstreamError(499, "O cliente cancelou a requisição.");
    if (timeout.signal.aborted) throw new UpstreamError(504, "A API da NVIDIA parou de enviar dados.");
    if (error instanceof UpstreamError) throw error;
    throw new UpstreamError(502, "Não foi possível conectar à API da NVIDIA.");
  } finally {
    clearTimeout(timer);
    void (reader ? reader.cancel() : response?.body?.cancel())?.catch(() => {});
  }
}

export async function loadNvidiaApiSources(env = process.env): Promise<NvidiaApiSource[]> {
  const keys = new Set<string>();
  const candidates = Object.keys(env).filter(name => /^NVIDIA_API_KEY(?:_[1-9]\d*)?$/.test(name)).sort();
  const results = await Promise.all(candidates.map(async (name): Promise<NvidiaApiSource | undefined> => {
    const key = env[name]?.trim();
    if (!key || keys.has(key)) return;
    keys.add(key);
    try {
      const response = await fetch(nvidiaApi + "/models", {
        headers: { authorization: "Bearer " + key },
        redirect: "error",
        signal: AbortSignal.timeout(12_000),
      });
      if (!response.ok) {
        void response.body?.cancel().catch(() => {});
        console.error("API NVIDIA: " + name + " não carregada (HTTP " + response.status + ").");
        return;
      }
      const catalog = await response.json();
      const models = (Object.keys(adapters) as Model[]).filter(id => catalog.data?.some((model: Json) => model.id === id));
      if (!models.length) {
        console.error("API NVIDIA: " + name + " não oferece modelos do proxy no catálogo.");
        return;
      }
      return {
        kind: "nvidia-api" as const, account: name, models,
        predict: (payload: Json, signal: AbortSignal) => predictNvidiaApi(key, payload, signal),
      };
    } catch {
      console.error("API NVIDIA: falha ao consultar catálogo para " + name + ".");
    }
  }));
  return results.filter((source): source is NvidiaApiSource => source !== undefined);
}

function createBrowser(source: BrowserContext | BrowserSource) {
  if (typeof (source as BrowserSource).launch !== "function") {
    const context = source as BrowserContext;
    return { state: () => "open", get: async () => context, close: async () => { await context.close().catch(() => {}); } };
  }
  const open = (source as BrowserSource).launch;
  const lifecycle = new AbortController();
  let current: BrowserContext | undefined;
  let opening: Promise<BrowserContext> | undefined;
  let retry: ReturnType<typeof setTimeout> | undefined;
  let backoff = 1_000;
  let disposed = false;

  const launch = async () => {
    const context = await open(lifecycle.signal);
    if (disposed) {
      await context.close().catch(() => {});
      throw new Error("O proxy está encerrando.");
    }
    context.on("close", () => {
      if (current !== context) return;
      current = undefined;
      if (disposed || retry) return;
      console.error("Playground: navegador caiu; reabrindo em " + backoff + "ms.");
      retry = setTimeout(() => {
        retry = undefined;
        void get().catch(() => {});
      }, backoff);
      backoff = Math.min(backoff * 2, 30_000);
    });
    current = context;
    backoff = 1_000;
    return context;
  };

  const get = async () => {
    if (disposed) throw new Error("O proxy está encerrando.");
    if (current) return current;
    if (!opening) opening = launch().finally(() => { opening = undefined; });
    return await opening;
  };

  return {
    state: () => current ? "open" : opening ? "opening" : "closed",
    get,
    close: async () => {
      disposed = true;
      lifecycle.abort();
      if (retry) {
        clearTimeout(retry);
        retry = undefined;
      }
      await current?.close().catch(() => {});
      await opening?.catch(() => {});
      current = undefined;
    },
  };
}

/* ------------------------------------------------------------------ *
 * Respostas de erro
 * ------------------------------------------------------------------ */

function normalizeStatus(status: number) {
  if (status === 529) return 503;
  if (status === 499) return 499;
  if (status < 400 || status > 599) return 502;
  return status;
}

function errorResponse(claude: boolean, status: number, message: string, headers?: HeadersInit) {
  const code = normalizeStatus(status);
  const type = ({
    400: "invalid_request_error", 401: "authentication_error", 403: "permission_error",
    404: "not_found_error", 413: "request_too_large", 422: "invalid_request_error",
    429: "rate_limit_error", 503: "overloaded_error", 504: "timeout_error",
  } as Record<number, string>)[code] ?? "api_error";
  const error = { type, message };
  return Response.json(claude ? { type: "error", error } : { error }, { status: code, headers });
}

function failureHeaders(error: unknown, gate: Gate): HeadersInit | undefined {
  if (!(error instanceof UpstreamError)) return undefined;
  if (![429, 503, 529].includes(error.status)) return undefined;
  return { "retry-after": error.headers["retry-after"] || String(gate.retryAfter()) };
}

function errorFrame(claude: boolean, error: unknown) {
  const status = error instanceof UpstreamError ? normalizeStatus(error.status) : 502;
  const type = ({
    400: "invalid_request_error", 401: "authentication_error", 403: "permission_error",
    429: "rate_limit_error", 503: "overloaded_error", 504: "timeout_error",
  } as Record<number, string>)[status] ?? "api_error";
  const message = (error instanceof Error ? error.message : String(error)).split("\n")[0];
  if (claude) {
    return "event: error\ndata: " + JSON.stringify({ type: "error", error: { type, message } }) + "\n\n";
  }
  return "data: " + JSON.stringify({ error: { type, message } }) + "\n\ndata: [DONE]\n\n";
}

/* ------------------------------------------------------------------ *
 * Handler
 * ------------------------------------------------------------------ */

export type HandlerOptions = {
  retry?: Partial<Record<Failure, { tries: number; base: number }>>;
  concurrency?: number;
  perModel?: number;
  queue?: number;
  queueTimeout?: number;
  glmMinOutputTokens?: number;
};

const encoder = new TextEncoder();
const GLM_DEFAULT_MIN_OUTPUT_TOKENS = 16_384;

function integer(value: string | undefined, fallback: number) {
  const parsed = Number(value);
  return Number.isInteger(parsed) && parsed > 0 ? parsed : fallback;
}

export function createHandler(source: ContextSource | ContextSource[], predict: Predict = generate, options: HandlerOptions = {}, dashboard?: Dashboard) {
  return buildProxy(Array.isArray(source) ? source : [source], predict, options, dashboard).handler;
}

export type Dashboard = {
  directory: string;
  state: ReturnType<typeof openDashboardState>;
  list: () => Promise<string[]>;
  source: (id: string) => BrowserSource;
  perform: (action: string, id: string, name: string, signal: AbortSignal, context?: BrowserContext) =>
    Promise<{ authenticated?: boolean }>;
};

function buildProxy(sources: ContextSource[], predict: Predict, options: HandlerOptions, dashboard?: Dashboard) {
  const browsers = sources.map(source => isNvidiaApi(source) ? undefined : createBrowser(source));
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
      return !isNvidiaApi(source) || source.models.includes(model);
    },
  );
  const policy = { ...defaults, ...options.retry };
  const contextLength = createContextLengthLookup();
  const logs: { id: number; at: number; level: "info" | "warn" | "error"; message: string; account?: string; model?: Model }[] = [];
  let logSequence = 0;
  const log = (level: typeof logs[number]["level"], message: string, account?: string, model?: Model) => {
    if (!dashboard) return;
    logs.push({ id: ++logSequence, at: Date.now(), level, message, account, model });
    if (logs.length > 150) logs.shift();
  };
  const accountId = (index: number) => (sources[index] as BrowserSource).account ?? (index === 0 ? "default" : String(index + 1));
  log("info", "Proxy iniciado com " + sources.length + " conexões.");

  /** Executa uma tentativa completa, empurrando cada chunk para `sink`. */
  async function run(index: number, model: Model, payload: Json, signal: AbortSignal, sink: ((event: Json) => boolean) | null) {
    const started = Date.now();
    const account = accountId(index);
    log("info", "Geração iniciada", account, model);
    let attempt = 0;
    let retriedOutput = false;
    const guardReasoning = model === "z-ai/glm-5.3-flash";
    for (;;) {
      attempt++;
      const completion = new Completion();
      let status = 0;
      let headers: Record<string, string> = {};
      let detail = "";
      let sent = 0;
      let pending = guardReasoning && sink ? [] as Json[] : undefined;
      let pendingSize = 0;
      const flush = () => {
        for (const event of pending ?? []) if (sink?.(event)) sent++;
        pending = undefined;
      };
      try {
        const source = sources[index];
        const context = await browsers[index]?.get();
        await gate.waitForCooldown(signal);
        const steps = isNvidiaApi(source) ? source.predict(payload, signal) : predict(context!, model, payload, signal);
        for await (const step of steps) {
          if (step.kind === "meta") {
            status = step.status;
            headers = step.headers ?? {};
            continue;
          }
          const event = step.event;
          if (status >= 400) { detail ||= describe(event); continue; }
          if (event?.error) { detail ||= String(event.error?.message ?? event.error); continue; }
          completion.apply(event);
          if (!status || !sink) continue;
          if (pending) {
            pending.push(event);
            pendingSize += JSON.stringify(event).length;
            // shortcut: acima de 2 milhões de caracteres, prioriza streaming e libera o buffer.
            if (pendingSize >= 2_000_000 || event?.choices?.some(({ delta }: Json) =>
              delta?.content?.trim() || delta?.tool_calls?.length || delta?.refusal,
            )) flush();
          } else if (sink(event)) sent++;
        }
        if (signal.aborted) throw new UpstreamError(499, "O cliente cancelou a requisição.");
        if (status >= 400) throw new UpstreamError(status, detail || "O Playground recusou a requisição.", headers);
        if (detail) throw new UpstreamError(502, detail, headers);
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
            continue;
          }
          throw new OutputBudgetError();
        }
        flush();
        completion.model = model;
        if (dashboard) {
          const usage = completion.usage;
          const total = usage?.total_tokens ?? (Number.isSafeInteger(usage?.prompt_tokens)
            && Number.isSafeInteger(usage?.completion_tokens) ? usage!.prompt_tokens + usage!.completion_tokens : undefined);
          const tokens = Number.isSafeInteger(total) && total >= 0 ? total : undefined;
          const elapsed = Date.now() - started;
          try { dashboard.state.record(model, account, tokens, elapsed); }
          catch (error) {
            log("error", "Falha ao registrar uso", account, model);
            console.error("Falha ao registrar uso:", error);
          }
          log("info", "Geração concluída em " + (elapsed / 1000).toFixed(1) + " s", account, model);
        }
        return completion;
      } catch (error) {
        if (error instanceof OutputBudgetError) {
          log("error", "Limite de saída atingido sem resposta", account, model);
          throw error;
        }
        const failure = classify(error);
        const code = error instanceof UpstreamError ? " · HTTP " + error.status : "";
        const reason = (error instanceof Error ? error.message : String(error)).split("\n")[0];
        const { tries, base } = policy[failure] ?? defaults[failure];
        const wait = retryDelay(failure, attempt, base, error);
        // A espera é compartilhada: pedidos de outros agentes entram na fila em
        // vez de criar uma nova página e desperdiçar outro captcha.
        if (failure === "rate_limit" && wait > 0) gate.cooldown(wait);
        // Depois de enviar bytes ao cliente não há como refazer a resposta.
        if (failure === "auth" || sent > 0 || attempt >= tries || signal.aborted) {
          log(signal.aborted ? "info" : "error", signal.aborted ? "Geração cancelada" : "Geração falhou" + code, account, model);
          console.error(`Playground: ${model} desistiu após ${attempt} tentativa(s) [${failure}${status ? " " + status : ""}]: ${reason}`);
          throw error;
        }
        log("warn", "Nova tentativa em " + Math.round(wait) + " ms" + code, account, model);
        console.error(`Playground: ${model} tentativa ${attempt} falhou [${failure}${status ? " " + status : ""}]: ${reason}; repetindo em ${Math.round(wait)} ms`);
        await sleep(wait, signal);
      }
    }
  }

  const poolStatus = () => {
    const { accounts, ...pool } = gate.snapshot();
    return {
      ...pool,
      accounts: accounts.map((status, index) => ({
        id: accountId(index),
        ...(browsers[index] ? { browser: browsers[index]!.state() } : { transport: "nvidia-api" }),
        ...status,
      })).filter((_account, index) => !removed.has(index)),
    };
  };

  const handler = async function handler(request: Request): Promise<Response> {
    const { pathname, hostname, origin } = new URL(request.url);
    const claude = pathname === "/v1/messages";
    const dashboardAsset = dashboard && request.method === "GET" && (pathname === "/" || /^\/assets\/[\w.-]+$/.test(pathname));
    const dashboardRequest = dashboardAsset || pathname === "/dashboard/accounts" || pathname === "/dashboard/state" || pathname === "/dashboard/logs";
    if (!["127.0.0.1", "localhost"].includes(hostname)
      || (request.headers.has("origin") && !(dashboard && dashboardRequest && request.headers.get("origin") === origin))
      || request.headers.get("sec-fetch-site") === "cross-site") {
      return errorResponse(claude, 403, "Use um cliente local.");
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
      return Response.json({
        ...poolStatus(), profiles: await dashboard.list(), usage: dashboard.state.usage(), mascots: dashboard.state.mascots(),
      }, { headers: { "cache-control": "no-store" } });
    }
    if (dashboard && request.method === "GET" && pathname === "/dashboard/logs") {
      return Response.json({ logs }, { headers: { "cache-control": "no-store" } });
    }
    if (dashboard && request.method === "POST" && pathname === "/dashboard/accounts") {
      if (request.headers.get("origin") !== origin || request.headers.get("content-type") !== "application/json") {
        return errorResponse(false, 403, "Use o dashboard local.");
      }
      let input: Json;
      try { input = object(await request.json(), "request"); }
      catch { return errorResponse(false, 400, "Ação inválida."); }
      const { action, id, name } = input;
      const validName = (value: unknown) => typeof value === "string" && /^[a-z0-9][a-z0-9_-]{0,63}$/.test(value);
      if (!validName(id) || !["add", "rename", "remove", "validate", "mascot"].includes(action)
        || (action === "rename" && !validName(name))) return errorResponse(false, 400, "Informe uma conta válida.");
      if (managing) return errorResponse(false, 409, "Aguarde a operação em andamento.");
      managing = true;
      const index = sources.findIndex((source, index) => !removed.has(index) && (source as BrowserSource).account === id);
      let paused = false;
      let closed = false;
      try {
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
          browsers.push(createBrowser(source));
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
        return Response.json(result);
      } catch (error) {
        return errorResponse(false, 409, error instanceof Error ? error.message : String(error));
      } finally {
        if (paused && !removed.has(index)) {
          const source = sources[index];
          if (closed && !isNvidiaApi(source)) browsers[index] = createBrowser(source);
          gate.pause(index, false);
        }
        managing = false;
      }
    }
    if (request.method === "GET" && pathname === "/v1/accounts") {
      return Response.json(poolStatus(), { headers: { "cache-control": "no-store" } });
    }
    if (request.method === "GET" && ["/v1/models", "/api.json"].includes(pathname)) {
      const data = await Promise.all(Object.entries(adapters).map(async ([id, adapter]) => ({
        id, object: "model", owned_by: id.split("/")[0], created: 0, context_length: await contextLength(adapter.page),
      })));
      if (pathname === "/v1/models") return Response.json({ object: "list", data });
      if (data.some(model => model.context_length === undefined)) {
        return errorResponse(false, 503, "A janela de contexto de um ou mais modelos está indisponível na NVIDIA. Tente novamente em instantes.");
      }
      const id = "nvidia-playground";
      return Response.json({
        [id]: {
          id, name: "NVIDIA Playground", api: origin + "/v1", type: "openai",
          models: Object.fromEntries(data.map(model => [model.id, {
            id: model.id, limit: { context: model.context_length }, tool_call: true, reasoning: true,
          }])),
        },
      });
    }
    if (request.method !== "POST" || (!claude && pathname !== "/v1/chat/completions")) {
      return errorResponse(claude, 404, "Endpoint desconhecido.");
    }

    let model: Model;
    let input: Json;
    try {
      input = object(await request.json(), "request");
      model = selectModel(input.model);
      if (!Array.isArray(input.messages) || !input.messages.length) {
        throw new Error("messages deve ser uma lista não vazia.");
      }
      if (input.stream !== undefined && typeof input.stream !== "boolean") {
        throw new Error("stream deve ser um booleano.");
      }
      input = claude ? claudeRequest(input) : openAIRequest(input);
      input.model = model;
      input.stream ??= false;
    } catch (error) {
      return errorResponse(claude, 400, error instanceof SyntaxError ? "JSON inválido." : (error as Error).message);
    }

    // O Playground sempre gera em streaming; o `stream` do cliente só define a saída.
    const payload: Json = { ...input, model, stream: true };
    if (model === "z-ai/glm-5.3-flash" && payload.reasoning_effort !== "none") {
      payload.reasoning_effort = "low";
    }
    if (model === "z-ai/glm-5.3-flash") {
      const limits = [payload.max_tokens, payload.max_completion_tokens].filter(value => value != null);
      if (limits.some(value => !Number.isSafeInteger(value) || value <= 0)) {
        return errorResponse(claude, 400, "O limite de saída deve ser um inteiro positivo.");
      }
      payload.max_tokens = Math.max(options.glmMinOutputTokens ?? GLM_DEFAULT_MIN_OUTPUT_TOKENS, ...limits);
      delete payload.max_completion_tokens;
    }
    if (!input.tools?.length) {
      delete payload.tools;
      delete payload.tool_choice;
    }

    if (sources.length === removed.size) return errorResponse(claude, 503, "Adicione uma conta para gerar respostas.");
    if (!sources.some((source, index) => !removed.has(index) && (!isNvidiaApi(source) || source.models.includes(model)))) {
      return errorResponse(claude, 503, "Nenhuma conexão configurada oferece este modelo.");
    }
    let lease: Awaited<ReturnType<Gate["enter"]>>;
    try {
      lease = await gate.enter(model, request.signal);
    } catch (error) {
      if (error instanceof UpstreamError) {
        return errorResponse(claude, error.status, error.message);
      }
      const busy = error as BusyError;
      return errorResponse(claude, 429, busy.message, { "retry-after": String(busy.retryAfter) });
    }
    const { index, release } = lease;

    if (!claude && !input.stream) {
      try {
        const completion = await run(index, model, payload, request.signal, null);
        return Response.json(completion.result());
      } catch (error) {
        const status = error instanceof UpstreamError ? error.status : 502;
        return errorResponse(false, status, (error as Error).message.split("\n")[0], failureHeaders(error, gate));
      } finally {
        release();
      }
    }

    if (claude && !input.stream) {
      try {
        const completion = await run(index, model, payload, request.signal, null);
        return Response.json(claudeMessage(completion.result(), model));
      } catch (error) {
        const status = error instanceof UpstreamError ? error.status : 502;
        return errorResponse(true, status, (error as Error).message.split("\n")[0], failureHeaders(error, gate));
      } finally {
        release();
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
          try {
            if (claude) {
              const stream = new ClaudeStream(model, send);
              const completion = await run(index, model, payload, signal, event => {
                stream.chunk(event);
                return Boolean(event?.choices?.[0]?.delta?.content);
              });
              stream.finish(claudeMessage(completion.result(), model));
            } else {
              await run(index, model, payload, signal, event => write("data: " + JSON.stringify(event) + "\n\n"));
              write("data: [DONE]\n\n");
            }
          } catch (error) {
            write(errorFrame(claude, error));
          } finally {
            clearInterval(heartbeat);
            closed = true;
            try { controller.close(); } catch { /* já fechado */ }
            release();
          }
        })();
      },
      cancel() {
        control.abort();
      },
    });
    return new Response(body, {
      headers: {
        "content-type": "text/event-stream",
        "cache-control": "no-cache",
        "x-accel-buffering": "no",
      },
    });
  };

  return {
    handler,
    warmMetadata: () => Promise.all(Object.values(adapters).map(adapter => contextLength(adapter.page))),
    /* Aquece o navegador no boot: a primeira request não paga a inicialização. */
    warm: () => Promise.all(browsers.map(async browser => {
      if (!browser) return;
      const context = await browser.get();
      // Aquece também as páginas, que é o custo fixo de cada requisição.
      for (const model of Object.keys(adapters) as Model[]) warmPage(context, model);
    })),
    close: () => {
      adminLifecycle.abort();
      return Promise.all(browsers.map(browser => browser?.close()));
    },
  };
}

export async function serveProxy(source: BrowserSource | (BrowserSource | NvidiaApiSource)[], dashboard?: Dashboard, options: HandlerOptions = {}) {
  const proxy = buildProxy(Array.isArray(source) ? source : [source], generate, options, dashboard);
  const server = Bun.serve({
    hostname: "127.0.0.1",
    port: Number(process.env.PLAYGROUND_PORT ?? 8788),
    maxRequestBodySize: 16 * 1024 * 1024,
    fetch(request, server) {
      server.timeout(request, 0);
      return proxy.handler(request);
    },
  });
  console.error("Aurea Playground proxy at " + server.url);
  if (dashboard) console.error("Dashboard: " + server.url);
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
