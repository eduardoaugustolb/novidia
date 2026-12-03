import { expect, test } from "bun:test";
import type { BrowserContext } from "playwright";
import { defaultModel, type Model } from "./cli";
import { createHandler, loadNvidiaApiSources, type Predict, type Step } from "./http";

const success: Step[] = [
  { kind: "meta", status: 200, headers: {} },
  { kind: "event", event: { choices: [{ delta: { content: "ok" }, finish_reason: "stop" }] } },
];

function complete(handler: ReturnType<typeof createHandler>, model: Model = defaultModel) {
  return handler(new Request("http://localhost/v1/chat/completions", {
    method: "POST",
    body: JSON.stringify({ model, messages: [{ role: "user", content: "oi" }] }),
  }));
}

test("combina Chromium e API NVIDIA em paralelo sem expor a chave", async () => {
  const originalFetch = globalThis.fetch;
  const glm = "z-ai/glm-5.3-flash";
  const calls: string[] = [];
  const hold = Promise.withResolvers<void>();
  globalThis.fetch = Object.assign(async (input: string | URL | Request, options?: RequestInit) => {
    expect(options?.redirect).toBe("error");
    expect(new Headers(options?.headers).get("authorization")).toBe("Bearer fixture-secret");
    if (String(input).endsWith("/models")) {
      calls.push("catalog");
      return Response.json({ data: [{ id: glm }] });
    }
    expect(JSON.parse(String(options?.body)).model).toBe(glm);
    calls.push("api");
    await hold.promise;
    return new Response('data: {"choices":[{"delta":{"content":"API"},"finish_reason":"stop"}]}\n\ndata: [DONE]\n\n', {
      headers: { "content-type": "text/event-stream" },
    });
  }, { preconnect: originalFetch.preconnect });
  try {
    const api = await loadNvidiaApiSources({ NVIDIA_API_KEY: "fixture-secret", NVIDIA_API_KEY_2: "fixture-secret" });
    const handler = createHandler([{} as BrowserContext, ...api], async function* () {
      calls.push("playground");
      await hold.promise;
      yield* success;
    });
    const pending = [complete(handler, glm), complete(handler, glm)];
    try {
      await Bun.sleep(0);
      const snapshot = await (await handler(new Request("http://localhost/v1/accounts"))).text();
      expect(snapshot).not.toContain("fixture-secret");
      expect(JSON.parse(snapshot).accounts).toMatchObject([
        { id: "default", in_flight: 1 },
        { id: "NVIDIA_API_KEY", transport: "nvidia-api", in_flight: 1 },
      ]);
      expect(calls).toEqual(["catalog", "playground", "api"]);
    } finally {
      hold.resolve();
      expect((await Promise.all(pending)).map(response => response.status)).toEqual([200, 200]);
    }
    const apiOnly = createHandler(api);
    expect((await complete(apiOnly, defaultModel)).status).toBe(503);
  } finally {
    globalThis.fetch = originalFetch;
  }
});

test("distribui requisições em paralelo sem compartilhar perfis ocupados", async () => {
  const accounts = [{} as BrowserContext, {} as BrowserContext];
  const running = new Set<BrowserContext>();
  const starts: number[] = [];
  let peak = 0;
  const firstPair = Promise.withResolvers<void>();
  const hold = Promise.withResolvers<void>();
  const predict: Predict = async function* (profile) {
    expect(running.has(profile)).toBe(false);
    starts.push(accounts.indexOf(profile));
    running.add(profile);
    peak = Math.max(peak, running.size);
    if (running.size === 2) firstPair.resolve();
    try {
      await hold.promise;
      yield* success;
    } finally {
      running.delete(profile);
    }
  };
  const handler = createHandler(accounts, predict, { concurrency: 8, perModel: 8, queueTimeout: 200 });
  const status = async () => (await handler(new Request("http://localhost/v1/accounts"))).json();
  expect((await status()).accounts.map((account: { available: boolean }) => account.available)).toEqual([true, true]);
  const pending = [
    complete(handler),
    complete(handler),
    complete(handler, "z-ai/glm-5.3-flash"),
  ];
  try {
    await Promise.race([firstPair.promise, Bun.sleep(150)]);
    expect(starts).toEqual([0, 1]);
    expect(peak).toBe(2);
    const snapshot = await status();
    expect(snapshot.queued).toBe(1);
    expect(snapshot.accounts).toEqual([
      { id: "default", browser: "open", available: false, in_flight: 1 },
      { id: "2", browser: "open", available: false, in_flight: 1 },
    ]);
  } finally {
    hold.resolve();
  }
  expect((await Promise.all(pending)).map(response => response.status)).toEqual([200, 200, 200]);
  expect(starts).toEqual([0, 1, 0]);
});

test("mantém a conta durante o retry e respeita o cooldown nas demais", async () => {
  const accounts = [{} as BrowserContext, {} as BrowserContext];
  const starts: number[] = [];
  const predict: Predict = async function* (profile) {
    starts.push(accounts.indexOf(profile));
    if (starts.length === 1) {
      yield { kind: "meta", status: 429, headers: {} };
      return;
    }
    yield* success;
  };
  const handler = createHandler(accounts, predict, {
    concurrency: 2,
    queueTimeout: 20,
    retry: { rate_limit: { tries: 2, base: 100 } },
  });
  const first = complete(handler);
  // Outra conta tem uma vaga. Só o cooldown pode mantê-la na fila.
  await Bun.sleep(5);
  expect((await complete(handler)).status).toBe(429);
  expect((await first).status).toBe(200);
  expect((await complete(handler)).status).toBe(200);
  expect((await complete(handler)).status).toBe(200);
  expect(starts).toEqual([0, 0, 1, 0]);
});

test("uma geração em andamento aguarda o cooldown antes de repetir", async () => {
  const accounts = [{} as BrowserContext, {} as BrowserContext];
  const failFirst = Promise.withResolvers<void>();
  let firstRuns = 0;
  let retriedAt = 0;
  const predict: Predict = async function* (profile) {
    if (profile === accounts[1]) {
      yield { kind: "meta", status: 429, headers: {} };
      return;
    }
    if (++firstRuns === 1) {
      await failFirst.promise;
      yield { kind: "meta", status: 502, headers: {} };
      return;
    }
    retriedAt = performance.now();
    yield* success;
  };
  const handler = createHandler(accounts, predict, {
    retry: { rate_limit: { tries: 1, base: 100 }, server: { tries: 2, base: 0 } },
  });
  const first = complete(handler);
  const beforeLimit = performance.now();
  try {
    expect((await complete(handler)).status).toBe(429);
  } finally {
    failFirst.resolve();
  }
  expect((await first).status).toBe(200);
  expect(retriedAt - beforeLimit).toBeGreaterThanOrEqual(95);
});
