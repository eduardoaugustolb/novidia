import type { BrowserContext, Page } from "playwright";
import { adapters, selectModel, submitPrompt, type Model } from "./cli";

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
    if (typeof options.effort !== "string" || !["none", "low", "medium", "high"].includes(options.effort)) {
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

  push(text: string): Json[] {
    this.buffer += text;
    const blocks = this.buffer.split(/\r?\n\r?\n/);
    this.buffer = blocks.pop() ?? "";
    const events: Json[] = [];
    for (const block of blocks) {
      for (const line of block.split(/\r?\n/)) {
        if (!line.startsWith("data:")) continue;
        const data = line.slice(5).trim();
        if (!data || data === "[DONE]") continue;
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
    const response = await original.call(this, input, Object.assign({}, init, { body }));
    report({ type: "res", status: response.status, headers: {
      "content-type": response.headers.get("content-type") || "",
      "retry-after": response.headers.get("retry-after") || "",
    } });
    if (!response.body) return response;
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

const FIRST_BYTE_MS = 150_000;
const STALL_MS = 60_000;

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
  let contentType = "";
  let raw = "";

  /** Traduz o que sobrou do corpo em erro de upstream, quando for o caso. */
  const problem = () => {
    if (status >= 400) {
      return new UpstreamError(status, problemText(raw) || "O Playground recusou a requisição.");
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
        contentType = String(message.headers?.["content-type"] ?? "");
        arm(STALL_MS, "O Playground parou de enviar dados.");
        steps.push({ kind: "meta", status, headers: message.headers ?? {} });
      } else if (message.type === "data") {
        arm(STALL_MS, "O Playground parou de enviar dados.");
        const text = String(message.text ?? "");
        // Erro chega como JSON cru; só o sucesso é SSE.
        if (status >= 400 || contentType.includes("json")) raw += text;
        else for (const event of parser.push(text)) steps.push({ kind: "event", event });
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

    arm(FIRST_BYTE_MS, "O Playground não iniciou a geração.");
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
  private perModel = new Map<Model, number>();
  private queue = new Set<Waiter>();
  private until = 0;
  private cooldownTimer: ReturnType<typeof setTimeout> | undefined;

  constructor(
    private total: number,
    private perModelLimit: number,
    private capacity: number,
    private maxWait: number,
  ) {}

  private allows(model: Model) {
    return Date.now() >= this.until
      && this.active < this.total
      && (this.perModel.get(model) ?? 0) < this.perModelLimit;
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

  async enter(model: Model, signal: AbortSignal): Promise<() => void> {
    const deadline = Date.now() + this.maxWait;
    for (;;) {
      if (signal.aborted) throw new UpstreamError(499, "O cliente cancelou a requisição.");
      if (this.allows(model)) break;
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
    this.active++;
    this.perModel.set(model, (this.perModel.get(model) ?? 0) + 1);
    let released = false;
    return () => {
      if (released) return;
      released = true;
      this.active--;
      this.perModel.set(model, Math.max(0, (this.perModel.get(model) ?? 1) - 1));
      this.wake();
    };
  }
}

export type BrowserSource = { launch: () => Promise<BrowserContext> };
type ContextSource = BrowserContext | BrowserSource;

function createBrowser(source: ContextSource) {
  if (typeof (source as BrowserSource).launch !== "function") {
    const context = source as BrowserContext;
    return { get: async () => context, close: async () => { await context.close().catch(() => {}); } };
  }
  const open = (source as BrowserSource).launch;
  let current: BrowserContext | undefined;
  let opening: Promise<BrowserContext> | undefined;
  let retry: ReturnType<typeof setTimeout> | undefined;
  let backoff = 1_000;
  let disposed = false;

  const launch = async () => {
    const context = await open();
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
    get,
    close: async () => {
      disposed = true;
      if (retry) {
        clearTimeout(retry);
        retry = undefined;
      }
      await current?.close().catch(() => {});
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
};

const encoder = new TextEncoder();

function integer(value: string | undefined, fallback: number) {
  const parsed = Number(value);
  return Number.isInteger(parsed) && parsed > 0 ? parsed : fallback;
}

export function createHandler(source: ContextSource, predict: Predict = generate, options: HandlerOptions = {}) {
  return buildProxy(source, predict, options).handler;
}

function buildProxy(source: ContextSource, predict: Predict, options: HandlerOptions) {
  const browser = createBrowser(source);
  const gate = new Gate(
    options.concurrency ?? integer(process.env.PLAYGROUND_CONCURRENCY, 2),
    options.perModel ?? integer(process.env.PLAYGROUND_MODEL_CONCURRENCY, 1),
    options.queue ?? integer(process.env.PLAYGROUND_QUEUE, 16),
    options.queueTimeout ?? integer(process.env.PLAYGROUND_QUEUE_TIMEOUT, 60_000),
  );
  const policy = { ...defaults, ...options.retry };

  /** Executa uma tentativa completa, empurrando cada chunk para `sink`. */
  async function run(model: Model, payload: Json, signal: AbortSignal, sink: ((event: Json) => boolean) | null) {
    let attempt = 0;
    for (;;) {
      attempt++;
      const completion = new Completion();
      let status = 0;
      let headers: Record<string, string> = {};
      let detail = "";
      let sent = 0;
      try {
        const context = await browser.get();
        for await (const step of predict(context, model, payload, signal)) {
          if (step.kind === "meta") {
            status = step.status;
            headers = step.headers ?? {};
            continue;
          }
          const event = step.event;
          if (status >= 400) { detail ||= describe(event); continue; }
          if (event?.error) { detail ||= String(event.error?.message ?? event.error); continue; }
          completion.apply(event);
          if (status && sink && sink(event)) sent++;
        }
        if (signal.aborted) throw new UpstreamError(499, "O cliente cancelou a requisição.");
        if (status >= 400) throw new UpstreamError(status, detail || "O Playground recusou a requisição.", headers);
        if (detail) throw new UpstreamError(502, detail, headers);
        if (!completion.complete()) throw new UpstreamError(502, "Resposta de geração incompleta.", headers);
        completion.model = model;
        return completion;
      } catch (error) {
        const failure = classify(error);
        const reason = (error instanceof Error ? error.message : String(error)).split("\n")[0];
        const { tries, base } = policy[failure] ?? defaults[failure];
        const wait = retryDelay(failure, attempt, base, error);
        // A espera é compartilhada: pedidos de outros agentes entram na fila em
        // vez de criar uma nova página e desperdiçar outro captcha.
        if (failure === "rate_limit" && wait > 0) gate.cooldown(wait);
        // Depois de enviar bytes ao cliente não há como refazer a resposta.
        if (failure === "auth" || sent > 0 || attempt >= tries || signal.aborted) {
          console.error(`Playground: ${model} desistiu após ${attempt} tentativa(s) [${failure}${status ? " " + status : ""}]: ${reason}`);
          throw error;
        }
        console.error(`Playground: ${model} tentativa ${attempt} falhou [${failure}${status ? " " + status : ""}]: ${reason}; repetindo em ${Math.round(wait)} ms`);
        await sleep(wait, signal);
      }
    }
  }

  const handler = async function handler(request: Request): Promise<Response> {
    const { pathname, hostname } = new URL(request.url);
    const claude = pathname === "/v1/messages";
    if (!["127.0.0.1", "localhost"].includes(hostname)
      || request.headers.has("origin")
      || request.headers.get("sec-fetch-site") === "cross-site") {
      return errorResponse(claude, 403, "Use um cliente local.");
    }
    if (request.method === "GET" && pathname === "/v1/models") {
      return Response.json({
        object: "list",
        data: Object.keys(adapters).map(id => ({ id, object: "model", owned_by: id.split("/")[0], created: 0 })),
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
    if (!input.tools?.length) {
      delete payload.tools;
      delete payload.tool_choice;
    }

    let release: () => void;
    try {
      release = await gate.enter(model, request.signal);
    } catch (error) {
      if (error instanceof UpstreamError) {
        return errorResponse(claude, error.status, error.message);
      }
      const busy = error as BusyError;
      return errorResponse(claude, 429, busy.message, { "retry-after": String(busy.retryAfter) });
    }

    if (!claude && !input.stream) {
      try {
        const completion = await run(model, payload, request.signal, null);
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
        const completion = await run(model, payload, request.signal, null);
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
        const heartbeat = setInterval(() => write(": ping\n\n"), 15_000);
        void (async () => {
          try {
            if (claude) {
              const stream = new ClaudeStream(model, send);
              const completion = await run(model, payload, signal, event => {
                stream.chunk(event);
                return Boolean(event?.choices?.[0]?.delta?.content);
              });
              stream.finish(claudeMessage(completion.result(), model));
            } else {
              await run(model, payload, signal, event => write("data: " + JSON.stringify(event) + "\n\n"));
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
    /* Aquece o navegador no boot: a primeira request não paga a inicialização. */
    warm: async () => {
      const context = await browser.get();
      // Aquece também as páginas, que é o custo fixo de cada requisição.
      for (const model of Object.keys(adapters) as Model[]) warmPage(context, model);
    },
    close: () => browser.close(),
  };
}

export async function serveProxy(source: BrowserSource) {
  const proxy = buildProxy(source, generate, {});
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
        void server.stop(true);
        resolve();
      });
    };
    process.on("SIGINT", stop);
    process.on("SIGTERM", stop);
  });
}
