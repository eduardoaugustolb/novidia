import { expect, test } from "bun:test";
import { chromium } from "playwright";
import type { BrowserContext } from "playwright";
import { adapters, defaultModel } from "../backend/cli";
import { createHandler } from "../backend/http";

test("OpenAI e Anthropic recebem SSE HTTP 200 durante fila e falhas de geração", async () => {
  const request = (path: string, content: string) => new Request("http://localhost" + path, {
    method: "POST",
    body: JSON.stringify({
      model: "minimaxai/minimax-m3.1-flash", max_tokens: 32, stream: true, messages: [{ role: "user", content }],
    }),
  });
  const running = Promise.withResolvers<void>();
  const release = Promise.withResolvers<void>();
  const handler = createHandler({} as BrowserContext, async function* () {
    running.resolve();
    await release.promise;
    yield { kind: "meta", status: 503, headers: {} };
  }, { concurrency: 1, queue: 0 });

  const first = await handler(request("/v1/chat/completions", "primeiro"));
  const reader = first.body!.getReader();
  const decoder = new TextDecoder();
  try {
    expect(first.status).toBe(200);
    expect(decoder.decode((await reader.read()).value)).toBe(": connected\n\n");
    await running.promise;

    const busy = await handler(request("/v1/messages", "segundo"));
    expect(busy.status).toBe(200);
    expect(busy.headers.get("content-type")).toBe("text/event-stream");
    expect(await busy.text()).toContain('event: error\ndata: {"type":"error","error":{"type":"rate_limit_error"');
  } finally {
    release.resolve();
  }
  let frame = "";
  for (let chunk = await reader.read(); !chunk.done; chunk = await reader.read()) {
    frame += decoder.decode(chunk.value, { stream: true });
  }
  frame += decoder.decode();
  expect(frame).toContain('"type":"overloaded_error"');
  expect(frame).toEndWith("data: [DONE]\n\n");

  const unavailable = await createHandler([])(request("/v1/messages", "sem conta"));
  expect(unavailable.status).toBe(200);
  expect(unavailable.headers.get("content-type")).toBe("text/event-stream");
  expect(await unavailable.text()).toContain('"type":"overloaded_error"');
});

test("entrega tool calls após uma pausa e termina pelo marcador SSE", async () => {
  const browser = await chromium.launch({ executablePath: process.env.CHROMIUM_PATH || Bun.which("chromium") || undefined });
  const previousStallTimeout = process.env.PLAYGROUND_STALL_TIMEOUT;
  const previousWarmPages = process.env.PLAYGROUND_WARM_PAGES;
  const previousWarmPool = process.env.PLAYGROUND_WARM_POOL;
  process.env.PLAYGROUND_STALL_TIMEOUT = "500";
  process.env.PLAYGROUND_WARM_PAGES = "1";
  process.env.PLAYGROUND_WARM_POOL = "1";
  const spareOpened = Promise.withResolvers<boolean>();
  let navigations = 0;
  let replenishedDuringPost = false;
  const origin = Bun.serve({
    hostname: "127.0.0.1",
    port: 0,
    async fetch(request) {
      if (request.method !== "POST") {
        if (new URL(request.url).pathname === "/" && ++navigations === 2) spareOpened.resolve(true);
        return new Response(`
          <textarea aria-label="chat prompt"></textarea>
          <button aria-label="Send">Send</button>
          <script>
            document.querySelector('button[aria-label="Send"]').onclick = async () => {
              const response = await fetch("/v2/predict/test", { method: "POST", body: "{}" });
              await response.text();
            };
          </script>
        `, { headers: { "content-type": "text/html" } });
      }
      const payload = await request.json();
      const shouldStall = payload.messages[0].content === "stall";
      if (!shouldStall) {
        replenishedDuringPost = await Promise.race([spareOpened.promise, Bun.sleep(5_000).then(() => false)]);
      }
      return new Response(new ReadableStream({
        async start(controller) {
          const encode = (value: string) => new TextEncoder().encode(value);
          controller.enqueue(encode('data: {"choices":[{"delta":{"reasoning_content":"pensando"}}]}\n\n'));
          if (shouldStall) return;
          await Bun.sleep(100);
          controller.enqueue(encode('data: {"choices":[{"finish_reason":"tool_calls","delta":{"tool_calls":[{"index":0,"id":"call_1","function":{"name":"lookup","arguments":"{}"}}]}}]}\n\n'));
          controller.enqueue(encode("data: [DONE]\n\n"));
          // O upstream deixa a conexão aberta após o marcador final.
        },
      }), { headers: { "content-type": "text/event-stream" } });
    },
  });
  try {
    const context = await browser.newContext();
    await context.route(adapters[defaultModel].page, route =>
      route.fulfill({ status: 302, headers: { location: origin.url.href } }),
    );
    const handler = createHandler(context, undefined, { retry: { stall: { tries: 1, base: 0 } } });
    const request = (content: string, stream: boolean) => handler(new Request("http://localhost/v1/chat/completions", {
      method: "POST",
      body: JSON.stringify({ model: defaultModel, messages: [{ role: "user", content }], stream }),
    }));
    const stream = await (await request("tool", true)).text();
    expect(replenishedDuringPost).toBe(true);
    expect(stream).toContain('"reasoning_content":"pensando"');
    expect(stream).toContain('"finish_reason":"tool_calls"');
    expect(stream).toEndWith("data: [DONE]\n\n");
    expect(stream).not.toContain('"error"');
    expect((await request("stall", false)).status).toBe(504);
  } finally {
    if (previousStallTimeout === undefined) delete process.env.PLAYGROUND_STALL_TIMEOUT;
    else process.env.PLAYGROUND_STALL_TIMEOUT = previousStallTimeout;
    if (previousWarmPages === undefined) delete process.env.PLAYGROUND_WARM_PAGES;
    else process.env.PLAYGROUND_WARM_PAGES = previousWarmPages;
    if (previousWarmPool === undefined) delete process.env.PLAYGROUND_WARM_POOL;
    else process.env.PLAYGROUND_WARM_POOL = previousWarmPool;
    await browser.close();
    await origin.stop(true);
  }
}, 60_000);

test("recicla aba hidratada via Reset entre requisições e fecha em caso de falha", async () => {
  const browser = await chromium.launch({ executablePath: process.env.CHROMIUM_PATH || Bun.which("chromium") || undefined });
  const previousWarmPages = process.env.PLAYGROUND_WARM_PAGES;
  const previousWarmPool = process.env.PLAYGROUND_WARM_POOL;
  const previousStallTimeout = process.env.PLAYGROUND_STALL_TIMEOUT;
  process.env.PLAYGROUND_WARM_PAGES = "1";
  process.env.PLAYGROUND_WARM_POOL = "1";
  process.env.PLAYGROUND_STALL_TIMEOUT = "500";
  let navigations = 0;
  let resets = 0;
  let posts = 0;
  const origin = Bun.serve({
    hostname: "127.0.0.1",
    port: 0,
    async fetch(request) {
      if (request.method !== "POST") {
        if (new URL(request.url).pathname === "/") navigations++;
        return new Response(`
          <textarea aria-label="chat prompt"></textarea>
          <button aria-label="Reset">Reset</button>
          <button aria-label="Send" disabled>Send</button>
          <script>
            const field = document.querySelector('textarea');
            const send = document.querySelector('button[aria-label="Send"]');
            const reset = document.querySelector('button[aria-label="Reset"]');
            field.addEventListener("input", () => { send.disabled = !field.value.trim(); });
            reset.onclick = () => {
              window.__resetCount = (window.__resetCount || 0) + 1;
              field.value = "";
              send.disabled = true;
            };
            send.onclick = async () => {
              const controller = new AbortController();
              const response = await fetch("/v2/predict/test", { method: "POST", body: "{}", signal: controller.signal });
              if (!response.ok) { controller.abort(); return; }
              await response.text();
            };
          </script>
        `, { headers: { "content-type": "text/html" } });
      }
      posts++;
      const payload = await request.json();
      const shouldFail = payload.messages[0].content === "fail";
      if (shouldFail) {
        return new Response(new ReadableStream({
          async start(controller) {
            controller.enqueue(new TextEncoder().encode('{"detail":'));
            await Bun.sleep(100);
            controller.enqueue(new TextEncoder().encode(JSON.stringify([{
              loc: ["body", "messages", 0], msg: "Formato inválido", input: "conteúdo privado",
            }]) + "}"));
            controller.close();
          },
        }), {
          status: 400,
          headers: { "content-type": "application/json" },
        });
      }
      return new Response(
        `data: ${JSON.stringify({ choices: [{ finish_reason: "stop", delta: { content: "ok-" + posts } }] })}\n\ndata: [DONE]\n\n`,
        { headers: { "content-type": "text/event-stream" } },
      );
    },
  });
  try {
    const context = await browser.newContext();
    await context.route(adapters[defaultModel].page, route =>
      route.fulfill({ status: 302, headers: { location: origin.url.href } }),
    );
    const handler = createHandler(context, undefined, { retry: { server: { tries: 1, base: 0 } } });
    const askOnce = (content: string) => handler(new Request("http://localhost/v1/chat/completions", {
      method: "POST",
      body: JSON.stringify({ model: defaultModel, messages: [{ role: "user", content }], stream: false }),
    }));

    const r1 = await askOnce("um");
    expect(r1.status).toBe(200);
    expect((await r1.json()).choices[0].message.content).toBe("ok-1");

    const r2 = await askOnce("dois");
    expect(r2.status).toBe(200);
    expect((await r2.json()).choices[0].message.content).toBe("ok-2");
    expect(navigations).toBe(1);

    const pages = context.pages();
    if (pages[0]) {
      resets = await pages[0].evaluate(() => (window as any).__resetCount ?? 0).catch(() => 0);
    }
    expect(resets).toBeGreaterThanOrEqual(1);

    const r3 = await askOnce("fail");
    expect(r3.status).toBe(400);
    expect((await r3.json()).error.message).toBe("body.messages.0: Formato inválido");
    await Bun.sleep(50);
    expect(context.pages().length).toBe(0);
  } finally {
    if (previousWarmPages === undefined) delete process.env.PLAYGROUND_WARM_PAGES;
    else process.env.PLAYGROUND_WARM_PAGES = previousWarmPages;
    if (previousWarmPool === undefined) delete process.env.PLAYGROUND_WARM_POOL;
    else process.env.PLAYGROUND_WARM_POOL = previousWarmPool;
    if (previousStallTimeout === undefined) delete process.env.PLAYGROUND_STALL_TIMEOUT;
    else process.env.PLAYGROUND_STALL_TIMEOUT = previousStallTimeout;
    await browser.close();
    await origin.stop(true);
  }
}, 20_000);
