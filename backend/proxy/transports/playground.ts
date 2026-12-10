import type { BrowserContext, Page, Request } from "playwright";
import { playgroundPageForModel, type AnyModel } from "../../models";
import { integer, readEnvironmentSetting, type SettingsReader } from "../config";
import { abortError, UpstreamError } from "../failures";
import { SseParser } from "../sse";
import type { BrowserSource, Json, Step, TimingPageMode } from "../types";
import { acceptConsent, submitPrompt } from "../../playground/page";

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
  if (window.__aureaTapInstalled) return;
  window.__aureaTapInstalled = true;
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
    // O site pode abortar o fetch assim que recebe um erro HTTP.
    if (!response.ok) {
      try {
        const text = await response.text();
        report({ type: "data", text });
        report({ type: "end" });
        return new Response(text, { status: response.status, statusText: response.statusText, headers: response.headers });
      } catch (error) {
        report({ type: "fail" });
        throw error;
      }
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
  let text = raw.trim();
  // O serviço de inferência embrulha o problema em SSE (`data:{...}`).
  if (text.startsWith("data:")) text = text.slice(5).trim();
  if (!text) return "";
  try {
    const body = JSON.parse(text);
    const detail = body?.detail ?? body?.error?.message ?? body?.error ?? body?.message ?? body?.title;
    if (Array.isArray(detail)) {
      return detail
        .filter(issue => typeof issue?.msg === "string")
        .map(issue => Array.isArray(issue.loc) ? issue.loc.join(".") + ": " + issue.msg : issue.msg)
        .join("; ").slice(0, 300);
    }
    return typeof detail === "string" ? detail.slice(0, 300) : "";
  } catch {
    return text.slice(0, 300);
  }
}

/* ------------------------------------------------------------------ *
 * Pool de páginas pré-hidratadas
 *
 * A navegação é o custo fixo da requisição: o React hidrata e o hCaptcha sobe
 * de novo (~2 s) a cada página nova. Uma página aquecida por perfil tira esse
 * custo do caminho crítico sem manter um renderer pesado para cada modelo.
 * ------------------------------------------------------------------ */

type Spare = {
  model: AnyModel;
  page: Promise<Page>;
  timer?: ReturnType<typeof setTimeout>;
  taken?: boolean;
  recycled?: boolean;
};

const spares = new WeakMap<BrowserContext, Spare[]>();
const globalSpares: { context: BrowserContext; spare: Spare }[] = [];
const watchedContexts = new WeakSet<BrowserContext>();
const pageSinks = new WeakMap<Page, (message: Json) => void>();
const exposedPages = new WeakSet<Page>();
const pageReuses = new WeakMap<Page, number>();
const MAX_PAGE_REUSES = 20;

async function ensureBridge(page: Page, sink: (message: Json) => void) {
  pageSinks.set(page, sink);
  if (exposedPages.has(page)) return;
  await page.exposeFunction("__aurea", (message: Json) => {
    pageSinks.get(page)?.(message);
  });
  exposedPages.add(page);
}

async function waitPageReady(page: Page) {
  await page.getByRole("textbox", { name: "chat prompt", exact: true })
    .waitFor({ state: "attached", timeout: 20_000 });
  if (typeof (page as any).locator !== "function" || typeof (page as any).evaluate !== "function") return;
  await page.locator('button[aria-controls="tools-side-panel"]')
    .or(page.getByRole("button", { name: "Send", exact: true, disabled: false }))
    .first()
    .waitFor({ state: "attached", timeout: 25_000 })
    .catch(() => {});
  await acceptConsent(page, 5_000).catch(() => {});
  if (typeof (page as any).url === "function"
    && URL.parse(page.url())?.origin === "https://build.nvidia.com"
    && typeof (page as any).waitForFunction === "function") {
    await page.waitForFunction(() => typeof (window as any).hcaptcha !== "undefined", undefined, { timeout: 5_000 })
      .catch(() => {});
  }
}

function spareMap(context: BrowserContext) {
  let list = spares.get(context);
  if (!list) {
    list = [];
    spares.set(context, list);
  }
  return list;
}

function watchContext(context: BrowserContext) {
  if (watchedContexts.has(context)) return;
  watchedContexts.add(context);
  if (typeof (context as any).on === "function") {
    context.on("close", () => closeSpares(context));
  }
}

/** Quantas páginas ociosas manter por perfil. O padrão evita um renderer por modelo. */
function spareTarget(settings: SettingsReader) {
  const value = Number(settings("PLAYGROUND_WARM_PAGES"));
  return Number.isInteger(value) && value >= 0 ? Math.min(value, 6) : 1;
}

/** Limite global de renderers aquecidos somando todas as contas ativas. */
export function warmPoolCapacity(settings: SettingsReader = readEnvironmentSetting) {
  const perContext = spareTarget(settings);
  if (perContext <= 0) return 0;
  const raw = settings("PLAYGROUND_WARM_POOL");
  if (raw !== undefined && raw.trim() !== "") {
    const value = Number(raw);
    if (Number.isInteger(value) && value >= 0) return Math.min(value, 16);
  }
  return Math.max(2, perContext);
}

/** Tempo que uma página ociosa permanece pronta antes de liberar sua memória. */
function spareTtl(settings: SettingsReader) {
  const value = Number(settings("PLAYGROUND_WARM_TTL"));
  return Number.isFinite(value) && value >= 0 ? value : 120_000;
}

/** Tempo de inatividade antes de persistir e fechar um contexto ocioso. */
function contextIdleTtl(settings: SettingsReader) {
  const raw = settings("PLAYGROUND_CONTEXT_IDLE_TTL");
  if (raw !== undefined && raw.trim() !== "") {
    const value = Number(raw);
    if (Number.isFinite(value) && value >= 0) return value;
  }
  return 300_000;
}

export function hasWarmPage(context: BrowserContext) {
  return (spares.get(context)?.length ?? 0) > 0;
}

export function warmPageCount(context: BrowserContext) {
  return spares.get(context)?.length ?? 0;
}

function removeSpare(context: BrowserContext, spare: Spare) {
  const list = spareMap(context);
  const index = list.indexOf(spare);
  if (index >= 0) list.splice(index, 1);
  const globalIndex = globalSpares.findIndex(entry => entry.spare === spare);
  if (globalIndex >= 0) globalSpares.splice(globalIndex, 1);
  if (spare.timer) clearTimeout(spare.timer);
}

function closeSpare(context: BrowserContext, spare: Spare) {
  removeSpare(context, spare);
  void spare.page.then(page => page.close()).catch(() => {});
}

export function closeSpares(context: BrowserContext) {
  const list = spares.get(context);
  if (!list) return;
  for (const spare of [...list]) closeSpare(context, spare);
}

/**
 * Deixa até `target` páginas prontas no perfil, respeitando o teto global
 * `PLAYGROUND_WARM_POOL`. Uma página pode ser reaproveitada entre modelos;
 * páginas concorrentes são criadas sob demanda.
 */
export function warmPage(context: BrowserContext, model: AnyModel, target?: number, settings: SettingsReader = readEnvironmentSetting) {
  const pageUrl = playgroundPageForModel(model);
  if (!pageUrl) return;
  target ??= spareTarget(settings);
  watchContext(context);
  const list = spareMap(context);
  const poolLimit = warmPoolCapacity(settings);
  if (target <= 0 || poolLimit <= 0) {
    closeSpares(context);
    return;
  }
  while (list.length > target) closeSpare(context, list[0]!);

  if (list.length >= target) {
    const matching = list.findIndex(spare => spare.model === model);
    if (matching >= 0) return;
    closeSpare(context, list[0]!);
  }
  while (globalSpares.length >= poolLimit) {
    const oldest = globalSpares[0]!;
    closeSpare(oldest.context, oldest.spare);
  }

  const page = (async () => {
    const opened = await context.newPage();
    try {
      await opened.addInitScript({ content: "(" + TAP + ")(null);" });
      await opened.goto(pageUrl, { waitUntil: "domcontentloaded", timeout: 30_000 });
      await waitPageReady(opened);
      return opened;
    } catch (error) {
      await opened.close().catch(() => {});
      throw error;
    }
  })();
  const spare: Spare = { model, page };
  list.push(spare);
  globalSpares.push({ context, spare });
  void page.then(opened => {
    if (spare.taken) return;
    if (!list.includes(spare)) {
      void opened.close().catch(() => {});
      return;
    }
    const ttl = spareTtl(settings);
    if (ttl === 0) {
      closeSpare(context, spare);
      return;
    }
    spare.timer = setTimeout(() => closeSpare(context, spare), ttl);
    (spare.timer as any).unref?.();
  }).catch(() => removeSpare(context, spare));
}

function recyclePage(
  context: BrowserContext, model: AnyModel, page: Page, settings: SettingsReader = readEnvironmentSetting,
): boolean {
  const target = spareTarget(settings);
  const poolLimit = warmPoolCapacity(settings);
  if (target <= 0 || poolLimit <= 0 || page.isClosed()) return false;
  const reuses = (pageReuses.get(page) ?? 0) + 1;
  if (reuses > MAX_PAGE_REUSES) return false;
  watchContext(context);
  const list = spareMap(context);
  while (list.length > target) closeSpare(context, list[0]!);
  if (list.length >= target) {
    if (list.some(spare => spare.model === model)) return false;
    closeSpare(context, list[0]!);
  }
  while (globalSpares.length >= poolLimit) {
    const oldest = globalSpares[0]!;
    closeSpare(oldest.context, oldest.spare);
  }

  const resetTask = (async () => {
    try {
      await page.evaluate(() => { (window as any).__aureaPayload = null; });
      await page.locator('button[aria-label="Reset"]:not([disabled])').first().waitFor({ state: "visible", timeout: 5_000 });
      await page.getByRole("button", { name: "Reset", exact: true }).click({ timeout: 5_000 });
      await acceptConsent(page, 2_000).catch(() => {});
      await page.getByRole("textbox", { name: "chat prompt", exact: true }).waitFor({ state: "attached", timeout: 5_000 });
      pageReuses.set(page, reuses);
      return page;
    } catch (error) {
      await page.close().catch(() => {});
      throw error;
    }
  })();
  const spare: Spare = { model, page: resetTask, recycled: true };
  list.push(spare);
  globalSpares.push({ context, spare });
  void resetTask.then(opened => {
    if (spare.taken) return;
    if (!list.includes(spare)) {
      void opened.close().catch(() => {});
      return;
    }
    const ttl = spareTtl(settings);
    if (ttl === 0) {
      closeSpare(context, spare);
      return;
    }
    spare.timer = setTimeout(() => closeSpare(context, spare), ttl);
    (spare.timer as any).unref?.();
  }).catch(() => {
    removeSpare(context, spare);
    warmPage(context, model, undefined, settings);
  });
  return true;
}

async function takePage(context: BrowserContext, model: AnyModel): Promise<{ page: Page; warm: boolean; recycled: boolean }> {
  const pageUrl = playgroundPageForModel(model);
  if (!pageUrl) throw new UpstreamError(502, "O modelo " + model + " não possui página do Playground.");
  const list = spareMap(context);
  const index = list.findIndex(spare => spare.model === model);
  const spare = list[index >= 0 ? index : 0];
  if (spare) {
    spare.taken = true;
    removeSpare(context, spare);
    let page: Page | undefined;
    try {
      page = await spare.page;
      if (!page.isClosed()) {
        let recycled = Boolean(spare.recycled);
        if (spare.model !== model) {
          await page.goto(pageUrl, { waitUntil: "domcontentloaded", timeout: 30_000 });
          await waitPageReady(page);
          recycled = false;
        }
        return { page, warm: true, recycled };
      }
    } catch {
      await page?.close().catch(() => {});
    }
  }
  return { page: await context.newPage(), warm: false, recycled: false };
}

export async function* generate(
  context: BrowserContext, model: AnyModel, input: Json, signal: AbortSignal, settings: SettingsReader = readEnvironmentSetting,
): AsyncGenerator<Step, void, void> {
  if (signal.aborted) throw abortError(signal);
  const tStart = Date.now();
  const { page, warm, recycled } = await takePage(context, model);
  const pageMode: TimingPageMode = recycled ? "recycled" : warm ? "warm" : "cold";
  const steps = channel<Step>();
  const parser = new SseParser();
  const closePage = () => { void page.close().catch(() => {}); };
  let settled = false;
  let timer: ReturnType<typeof setTimeout> | undefined;
  let status = 0;
  let headers: Record<string, string> = {};
  let contentType = "";
  let raw = "";
  let tPrepEnd: number | undefined;
  let tSubmitStart: number | undefined;
  let tSubmitDone: number | undefined;
  let tPostSent: number | undefined;
  let tRes: number | undefined;
  const stallMs = integer(settings("PLAYGROUND_STALL_TIMEOUT"), 300_000);

  const timingSnapshot = () => ({
    page_mode: pageMode,
    page_prep_ms: tPrepEnd !== undefined ? tPrepEnd - tStart : Date.now() - tStart,
    submit_ms: tSubmitStart !== undefined && tSubmitDone !== undefined ? tSubmitDone - tSubmitStart : null,
    dispatch_ms: tPostSent !== undefined && (tSubmitDone ?? tSubmitStart) !== undefined
      ? tPostSent - (tSubmitDone ?? tSubmitStart)!
      : null,
    upstream_wait_ms: tRes !== undefined && tPostSent !== undefined ? tRes - tPostSent : null,
    http_status: status || null,
  });

  const failWithTiming = (error: unknown) => {
    steps.push({ kind: "timing", timing: timingSnapshot() });
    steps.fail(error);
  };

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
      failWithTiming(new UpstreamError(504, reason));
    }, ms);
  };

  const onAbort = () => {
    if (settled) return;
    settled = true;
    failWithTiming(abortError(signal));
    closePage();
  };

  const onPageLost = () => {
    if (settled) return;
    settled = true;
    failWithTiming(problem() ?? new UpstreamError(502, "O navegador interrompeu a requisição do Playground."));
  };
  let canRecycle = false;
  const onPrediction = (request: Request) => {
    if (request.method() !== "POST" || !new URL(request.url()).pathname.startsWith("/v2/predict/")) return;
    tPostSent = Date.now();
    page.off("request", onPrediction);
    if (!canRecycle || spareTarget(settings) > 1) {
      warmPage(context, model, undefined, settings);
    }
  };

  let failed = false;
  signal.addEventListener("abort", onAbort, { once: true });
  page.on("close", onPageLost);
  page.on("crash", onPageLost);
  try {
    await ensureBridge(page, (message: Json) => {
      if (!message || typeof message !== "object" || settled) return;
      if (message.type === "res") {
        tRes = Date.now();
        status = Number(message.status) || 0;
        headers = message.headers ?? {};
        contentType = headers["content-type"] ?? "";
        arm(stallMs, "O Playground parou de enviar dados.");
        steps.push({ kind: "timing", timing: timingSnapshot() });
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
        if (failure) failWithTiming(failure);
        else steps.close();
      } else if (message.type === "fail") {
        // O site aborta o corpo em respostas de erro; o status manda mais que o aborto.
        settled = true;
        failWithTiming(problem() ?? new UpstreamError(502, "O navegador interrompeu a requisição do Playground."));
      }
    });

    if (!warm) {
      const pageUrl = playgroundPageForModel(model);
      if (!pageUrl) throw new UpstreamError(502, "O modelo " + model + " não possui página do Playground.");
      await page.addInitScript({ content: "(" + TAP + ")(null);" });
      await page.goto(pageUrl, { waitUntil: "domcontentloaded", timeout: 30_000 });
    }
    if (typeof (page as any).locator === "function") {
      canRecycle = (await page.locator('button[aria-label="Reset"]').count().catch(() => 0)) > 0;
    }
    await page.evaluate(payload => { (window as any).__aureaPayload = payload; }, input);
    tPrepEnd = Date.now();
    if (signal.aborted) throw abortError(signal);

    arm(integer(settings("PLAYGROUND_FIRST_BYTE_TIMEOUT"), 300_000), "O Playground não iniciou a geração.");
    page.on("request", onPrediction);
    tSubmitStart = Date.now();
    void submitPrompt(page, chatText(input), false, false, stage => {
      if (stage === "aguardar a requisição de geração") tSubmitDone = Date.now();
    }).catch(error => {
      if (settled) return;
      settled = true;
      failWithTiming(error);
    });

    yield* steps;
  } catch (error) {
    failed = true;
    if (signal.aborted) throw abortError(signal);
    if (page.isClosed()) throw problem() ?? new UpstreamError(502, "O navegador interrompeu a requisição do Playground.");
    throw error;
  } finally {
    if (timer) clearTimeout(timer);
    signal.removeEventListener("abort", onAbort);
    page.off("request", onPrediction);
    page.off("close", onPageLost);
    page.off("crash", onPageLost);
    pageSinks.delete(page);
    let recycled = false;
    if (!failed && !signal.aborted && status >= 200 && status < 400 && canRecycle && !page.isClosed()) {
      recycled = recyclePage(context, model, page, settings);
    }
    if (!recycled) {
      closePage();
      if (!failed && !signal.aborted) warmPage(context, model, undefined, settings);
    }
  }
}

function contextGone(error: unknown) {
  const text = error instanceof Error ? error.message : String(error);
  return /browserContextId|Target closed|has been closed|context or browser has been closed|Browser has been closed/i.test(text);
}

export function createBrowser(source: BrowserContext | BrowserSource, settings: SettingsReader = readEnvironmentSetting) {
  if (typeof (source as BrowserSource).launch !== "function") {
    const context = source as BrowserContext;
    return {
      state: () => "open",
      pages: () => (typeof (context as any).pages === "function" ? context.pages().length : 0),
      warmPages: () => warmPageCount(context),
      get: async () => context,
      acquire: async () => ({ context, release: () => {} }),
      rotate: async () => false,
      close: async () => {
        closeSpares(context);
        if (typeof (context as any).close === "function") await context.close().catch(() => {});
      },
    };
  }
  const browserSource = source as BrowserSource;
  const open = browserSource.launch;
  const lifecycle = new AbortController();
  let current: BrowserContext | undefined;
  let opening: Promise<BrowserContext> | undefined;
  let idleTimer: ReturnType<typeof setTimeout> | undefined;
  let activeUses = 0;
  let lastPersist = 0;
  let persisting: Promise<void> | undefined;
  let disposed = false;
  let pendingRotate = false;

  const clearIdle = () => {
    if (idleTimer) {
      clearTimeout(idleTimer);
      idleTimer = undefined;
    }
  };

  const persistNow = async (force: boolean) => {
    const target = current;
    if (!target || !browserSource.persist) return;
    if (!force && Date.now() - lastPersist < 30_000) return;
    if (persisting) {
      await persisting;
      if (!force || current !== target) return;
    }
    lastPersist = Date.now();
    const task = browserSource.persist(target)
      .catch(error => {
        // O contexto pode ter sido fechado por um crash ou por outra rotação
        // concorrente; nesse caso não há sessão para salvar.
        if (!contextGone(error)) console.error("Playground: falha ao salvar sessão:", error);
      })
      .finally(() => {
        if (persisting === task) persisting = undefined;
      });
    persisting = task;
    await task;
  };

  const evictIdle = async () => {
    idleTimer = undefined;
    if (disposed || !current || activeUses > 0) return;
    const target = current;
    closeSpares(target);
    await persistNow(true);
    if (disposed || current !== target || activeUses > 0) return;
    current = undefined;
    if (typeof (target as any).close === "function") await target.close().catch(() => {});
  };

  const scheduleIdle = () => {
    clearIdle();
    const ttl = contextIdleTtl(settings);
    if (disposed || !current || activeUses > 0 || ttl <= 0) return;
    idleTimer = setTimeout(() => { void evictIdle(); }, ttl);
    (idleTimer as any).unref?.();
  };

  const launch = async () => {
    const context = await open(lifecycle.signal);
    if (disposed) {
      if (typeof (context as any).close === "function") await context.close().catch(() => {});
      throw new Error("O proxy está encerrando.");
    }
    if (typeof (context as any).on === "function") {
      context.on("close", () => {
        if (current !== context) return;
        clearIdle();
        closeSpares(context);
        current = undefined;
      });
    }
    current = context;
    lastPersist = Date.now();
    if (activeUses === 0) scheduleIdle();
    return context;
  };

  const get = async () => {
    if (disposed) throw new Error("O proxy está encerrando.");
    if (current) {
      if (activeUses === 0) scheduleIdle();
      return current;
    }
    if (!opening) opening = launch().finally(() => { opening = undefined; });
    return await opening;
  };

  /**
   * Descarta o contexto atual para que a próxima aquisição o reabra com a
   * identidade já rotacionada em `identity.ts`. A sessão é persistida antes,
   * então a conta continua autenticada. Com gerações simultâneas na conta, a
   * troca fica pendente até a última terminar.
   */
  const rotate = async () => {
    if (disposed) return false;
    // Se o contexto está sendo aberto, espera ele terminar para não descartar
    // uma abertura que ainda vai virar o contexto atual.
    if (opening) await opening.catch(() => {});
    if (disposed) return false;
    if (activeUses > 0) {
      pendingRotate = true;
      return false;
    }
    pendingRotate = false;
    const target = current;
    if (!target) return false;
    closeSpares(target);
    // Persiste com `current` ainda apontando para o contexto: salvar depois de
    // limpá-lo encerraria o navegador no meio da gravação e perderia a sessão.
    await persistNow(true);
    if (current !== target) return false;
    current = undefined;
    clearIdle();
    if (typeof (target as any).close === "function") await (target as any).close().catch(() => {});
    return true;
  };

  const acquire = async () => {
    activeUses++;
    clearIdle();
    let context: BrowserContext;
    try {
      context = await get();
    } catch (error) {
      activeUses = Math.max(0, activeUses - 1);
      if (activeUses === 0) scheduleIdle();
      throw error;
    }
    let released = false;
    return {
      context,
      release: () => {
        if (released) return;
        released = true;
        activeUses = Math.max(0, activeUses - 1);
        if (activeUses === 0 && pendingRotate) {
          void rotate();
          return;
        }
        void persistNow(false);
        if (activeUses === 0) scheduleIdle();
      },
    };
  };

  return {
    state: () => current ? "open" : opening ? "opening" : "closed",
    pages: () => (current && typeof (current as any).pages === "function" ? current.pages().length : 0),
    warmPages: () => (current ? warmPageCount(current) : 0),
    get,
    acquire,
    rotate,
    close: async () => {
      disposed = true;
      lifecycle.abort();
      clearIdle();
      const target = current;
      if (target) {
        closeSpares(target);
        await persistNow(true);
        current = undefined;
        if (typeof (target as any).close === "function") await target.close().catch(() => {});
      }
      await opening?.catch(() => {});
      current = undefined;
    },
  };
}
