import { expect, spyOn, test } from "bun:test";
import { EventEmitter } from "node:events";
import type { BrowserContext } from "playwright";
import { defaultModel, selectModel, type Model } from "../backend/cli";
import { openDashboardState } from "../backend/dashboard-state";
import { Gate } from "../backend/proxy/gate";
import { createHandler, loadNvidiaApiSources, type Dashboard, type NvidiaApiSource, type Predict, type Step } from "../backend/http";

const success: Step[] = [
  { kind: "meta", status: 200, headers: {} },
  { kind: "event", event: { choices: [{ delta: { content: "ok" }, finish_reason: "stop" }] } },
];

let sequence = 0;

function complete(handler: ReturnType<typeof createHandler>, model: Model = defaultModel) {
  // Conteúdo único: pedidos idênticos agora compartilham a mesma geração.
  return handler(new Request("http://localhost/v1/chat/completions", {
    method: "POST",
    body: JSON.stringify({ model, messages: [{ role: "user", content: "oi #" + ++sequence }] }),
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
      expect(calls.slice().sort()).toEqual(["api", "catalog", "playground"]);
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

test("limita gerações por chave NVIDIA em uma janela móvel, inclusive após recarregar as chaves", async () => {
  const originalFetch = globalThis.fetch;
  const now = spyOn(Date, "now").mockReturnValue(100_000);
  let generations = 0;
  globalThis.fetch = Object.assign(async (input: string | URL | Request) => {
    if (String(input).endsWith("/models")) return Response.json({ data: [{ id: defaultModel }] });
    generations++;
    return new Response("data: [DONE]\n\n", { headers: { "content-type": "text/event-stream" } });
  }, { preconnect: originalFetch.preconnect });
  const env = { NVIDIA_API_KEY: "quota-fixture", NVIDIA_API_KEY_2: "other-quota-fixture" };
  const generate = async (source: NvidiaApiSource) => {
    for await (const _ of source.predict({ model: defaultModel }, new AbortController().signal)) {}
  };
  try {
    const [first] = await loadNvidiaApiSources(env);
    await Promise.all(Array.from({ length: 40 }, () => generate(first)));
    const [reloaded, other] = await loadNvidiaApiSources(env);
    await expect(generate(reloaded)).rejects.toMatchObject({ status: 429, headers: { "retry-after": "60" } });
    expect(generations).toBe(40);
    await generate(other);
    now.mockReturnValue(160_000);
    await generate(reloaded);
    expect(generations).toBe(42);
  } finally {
    now.mockRestore();
    globalThis.fetch = originalFetch;
  }
});

test("prefere o Playground e recorre à API quando o perfil está ocupado", async () => {
  const calls: string[] = [];
  const hold = Promise.withResolvers<void>();
  let profileRuns = 0;
  const api: NvidiaApiSource = {
    kind: "nvidia-api", account: "NVIDIA_API_KEY", models: [defaultModel],
    predict: async function* () {
      calls.push("api");
      yield* success;
    },
  };
  const predict: Predict = async function* () {
    calls.push("account");
    if (++profileRuns === 1) await hold.promise;
    yield* success;
  };
  const handler = createHandler([{} as BrowserContext, api], predict, { concurrency: 4, perModel: 1 });
  const blocked = complete(handler);
  await Bun.sleep(5);
  expect((await complete(handler)).status).toBe(200);
  expect(calls).toEqual(["account", "api"]);
  hold.resolve();
  expect((await blocked).status).toBe(200);
  expect((await complete(handler)).status).toBe(200);
  expect(calls).toEqual(["account", "api", "account"]);
});

test("recupera a geração em um novo contexto após o fechamento do navegador", async () => {
  let launches = 0;
  const handler = createHandler({
    account: "default",
    async launch() {
      launches++;
      return new EventEmitter() as unknown as BrowserContext;
    },
  }, async function* (context) {
    if (launches === 1) {
      (context as unknown as EventEmitter).emit("close");
      throw new Error("exposeFunction: Target page, context or browser has been closed");
    }
    yield* success;
  }, { retry: { browser: { tries: 2, base: 0 } } });
  const response = await complete(handler);
  expect(response.status).toBe(200);
  expect((await response.json()).choices[0].message.content).toBe("ok");
  expect(launches).toBe(2);
});

test("altera a prioridade na API em execução e preserva a geração ativa", async () => {
  const state = openDashboardState(":memory:");
  const originalStall = process.env.PLAYGROUND_STALL_TIMEOUT;
  const observedStall: (string | undefined)[] = [];
  const calls: string[] = [];
  const started = Promise.withResolvers<void>();
  const hold = Promise.withResolvers<void>();
  const api: NvidiaApiSource = {
    kind: "nvidia-api", account: "NVIDIA_API_KEY", models: [defaultModel],
    async *predict() {
      calls.push("api");
      started.resolve();
      await hold.promise;
      yield* success;
    },
  };
  const predict: Predict = async function* (_context, _model, _payload, _signal, settings) {
    calls.push("playground");
    observedStall.push(settings?.("PLAYGROUND_STALL_TIMEOUT"));
    yield* success;
  };
  const dashboard = { state, list: async () => [] } as unknown as Dashboard;
  const makeHandler = () => createHandler([{} as BrowserContext, api], predict, {}, dashboard);
  const handler = makeHandler();
  const edit = (body: object, origin = "http://localhost") => handler(new Request("http://localhost/dashboard/settings", {
    method: "POST", headers: { origin, "content-type": "application/json" }, body: JSON.stringify(body),
  }));
  expect((await edit({ priority: "api" })).status).toBe(200);
  const active = complete(handler);
  try {
    await started.promise;
    expect((await edit({ priority: "playground" }, "https://example.com")).status).toBe(403);
    expect((await edit({ priority: "playground", queue: -1 })).status).toBe(400);
    expect(state.settings()).toEqual({ priority: "api" });
    expect((await edit({ priority: "playground", perModel: 2, PLAYGROUND_STALL_TIMEOUT: 1234 })).status).toBe(200);
    expect((await complete(handler)).status).toBe(200);
    expect(calls).toEqual(["api", "playground"]);
    expect(state.settings()).toEqual({ priority: "playground", perModel: 2, PLAYGROUND_STALL_TIMEOUT: 1234 });
    expect((await complete(makeHandler())).status).toBe(200);
    expect(calls.at(-1)).toBe("playground");
    expect(observedStall).toEqual(["1234", "1234"]);
    expect(process.env.PLAYGROUND_STALL_TIMEOUT).toBe(originalStall);
    const legacy = await handler(new Request("http://localhost/dashboard/accounts", {
      method: "POST", headers: { origin: "http://localhost", "content-type": "application/json" },
      body: JSON.stringify({ action: "settings", settings: { transportMode: "playground", priority: "api" } }),
    }));
    expect(legacy.status).toBe(200);
    expect((await complete(handler)).status).toBe(200);
    expect(calls.at(-1)).toBe("playground");
    expect((await edit({ transportMode: "api", priority: "playground" })).status).toBe(200);
    const unsupportedByApi = selectModel("minimaxai/minimax-m3.1-flash");
    expect((await complete(handler, unsupportedByApi)).status).toBe(503);
    hold.resolve();
    expect((await active).status).toBe(200);
    expect((await complete(handler)).status).toBe(200);
    expect(calls.at(-1)).toBe("api");
  } finally {
    hold.resolve();
    expect((await active).status).toBe(200);
    state.close();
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
  // A terceira geração vai para uma conta livre; qual delas é decide a latência medida.
  expect(starts.slice(0, 2)).toEqual([0, 1]);
  expect(starts).toHaveLength(3);
});

test("troca imediatamente para outra conta livre após 429 e respeita cooldown por conta", async () => {
  const accounts = [{} as BrowserContext, {} as BrowserContext];
  const starts: number[] = [];
  const predict: Predict = async function* (profile) {
    const idx = accounts.indexOf(profile);
    starts.push(idx);
    if (idx === 0 && starts.filter(item => item === 0).length === 1) {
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
  expect((await complete(handler)).status).toBe(200);
  // Conta 0 tomou 429 e entrou em cooldown isolado; conta 1 assumiu de imediato e segue atendendo.
  expect((await complete(handler)).status).toBe(200);
  expect(starts).toEqual([0, 1, 1]);
});

test("falha no Playground alterna para API NVIDIA livre sem dormir e degrada o perfil falho", async () => {
  const pg1 = {} as BrowserContext;
  const pg2 = {} as BrowserContext;
  const calls: string[] = [];
  const api: NvidiaApiSource = {
    kind: "nvidia-api", account: "NVIDIA_API_KEY", models: [defaultModel],
    async *predict() {
      calls.push("api");
      yield* success;
    },
  };
  const predict: Predict = async function* (profile) {
    calls.push(profile === pg1 ? "pg1" : "pg2");
    if (profile === pg1) {
      throw new Error("waitFor: Timeout 30000ms exceeded.");
    }
    yield* success;
  };
  const handler = createHandler([pg1, pg2, api], predict, {
    concurrency: 4,
    perModel: 2,
    retry: { stall: { tries: 2, base: 1_000 } },
  });
  const started = performance.now();
  const res = await complete(handler);
  const elapsed = performance.now() - started;
  expect(res.status).toBe(200);
  // Trocou imediatamente de pg1 para a API sem esperar 1000ms de backoff.
  expect(elapsed).toBeLessThan(250);
  expect(calls).toEqual(["pg1", "api"]);

  // Na próxima requisição, pg1 está degradado e pg2 (saudável) é escolhido antes dele.
  expect((await complete(handler)).status).toBe(200);
  expect(calls.at(-1)).toBe("pg2");
});

test("cooldown de uma chave de API não trava as demais chaves", async () => {
  const calls: string[] = [];
  let failKey1 = true;
  const key1: NvidiaApiSource = {
    kind: "nvidia-api", account: "NVIDIA_API_KEY", models: [defaultModel],
    async *predict() {
      calls.push("key1");
      if (failKey1) {
        failKey1 = false;
        yield { kind: "meta", status: 429, headers: {} };
        return;
      }
      yield* success;
    },
  };
  const key2: NvidiaApiSource = {
    kind: "nvidia-api", account: "NVIDIA_API_KEY_2", models: [defaultModel],
    async *predict() {
      calls.push("key2");
      yield* success;
    },
  };
  const handler = createHandler([key1, key2], undefined, {
    concurrency: 2,
    retry: { rate_limit: { tries: 2, base: 500 } },
  });
  const started = performance.now();
  const res = await complete(handler);
  expect(res.status).toBe(200);
  expect(performance.now() - started).toBeLessThan(200);
  expect(calls).toEqual(["key1", "key2"]);
});

test("respeita cooldown quando a única conta disponível toma 429 antes de repetir", async () => {
  const accounts = [{} as BrowserContext];
  let runs = 0;
  let retriedAt = 0;
  const predict: Predict = async function* () {
    runs++;
    if (runs === 1) {
      yield { kind: "meta", status: 429, headers: {} };
      return;
    }
    retriedAt = performance.now();
    yield* success;
  };
  const handler = createHandler(accounts, predict, {
    retry: { rate_limit: { tries: 2, base: 100 } },
  });
  const before = performance.now();
  expect((await complete(handler)).status).toBe(200);
  expect(runs).toBe(2);
  expect(retriedAt - before).toBeGreaterThanOrEqual(95);
});

test("503 e 504 em transportes distintos interrompem a fila apenas do modelo afetado", async () => {
  const calls: string[] = [];
  const affectedModel = "z-ai/glm-5.3-flash";
  const healthyModel = "minimaxai/minimax-m3.1-flash";
  const fetchMock = spyOn(globalThis, "fetch").mockImplementation(async (input) => {
    if (String(input).endsWith("/models")) return Response.json({ data: [{ id: affectedModel }] });
    calls.push("api");
    return Response.json({ error: "upstream timeout" }, { status: 504 });
  });
  try {
    const api = await loadNvidiaApiSources({ NVIDIA_API_KEY: "fixture-overload" });
    const predict: Predict = async function* (_profile, model) {
      calls.push(model);
      if (model === affectedModel) yield { kind: "meta", status: 503, headers: {} };
      else yield* success;
    };
    const handler = createHandler([{} as BrowserContext, {} as BrowserContext, ...api], predict, {
      concurrency: 1, perModel: 1, queue: 128, orchestrator: { models: [affectedModel, healthyModel] },
    });
    const responses = await Promise.all(Array.from({ length: 100 }, () => complete(handler, affectedModel)));
    for (const response of responses) {
      expect(response.status).toBe(503);
      expect(Number(response.headers.get("retry-after"))).toBeGreaterThan(0);
    }
    expect(calls).toEqual([affectedModel, "api"]);
    const routed = await handler(new Request("http://localhost/v1/chat/completions", {
      method: "POST",
      body: JSON.stringify({ model: "orchestrator", messages: [{ role: "user", content: "oi" }] }),
    }));
    expect(routed.status).toBe(200);
    expect(routed.headers.get("x-orchestrator-model")).toBe(healthyModel);
  } finally {
    fetchMock.mockRestore();
  }
});

test("cooldown acima do prazo responde 429 apenas para o modelo sem origem disponível", async () => {
  const healthyModel = "minimaxai/minimax-m3.1-flash";
  const gate = new Gate(2, 1, 8, 1_000, [true, false], (index, model) =>
    index === (model === defaultModel ? 0 : 1));
  const signal = new AbortController().signal;
  gate.cooldown(30_000, 0);
  await expect(gate.enter(defaultModel, signal)).rejects.toMatchObject({ retryAfter: 30 });
  expect(gate.snapshot().queued).toBe(0);
  const healthy = await gate.enter(healthyModel, signal);
  expect(healthy.index).toBe(1);
  healthy.release();
});

test("circuito admite uma única geração de recuperação após o cooldown", async () => {
  const clock = spyOn(Date, "now");
  const now = Date.now();
  clock.mockReturnValue(now);
  try {
    const gate = new Gate(4, 4, 8, 60_000, [false, false], () => true);
    const signal = new AbortController().signal;
    gate.recordModelOutcome(defaultModel, false, false);
    gate.recordModelOutcome(defaultModel, false, false);
    await expect(gate.enter(defaultModel, signal)).rejects.toMatchObject({ status: 503 });
    clock.mockReturnValue(now + 15_001);
    const probe = await gate.enter(defaultModel, signal);
    expect(probe.recoveryProbe).toBe(true);
    await expect(gate.enter(defaultModel, signal)).rejects.toMatchObject({ status: 503 });
    gate.recordModelOutcome(defaultModel, true, true);
    probe.release();
    const regular = await gate.enter(defaultModel, signal);
    expect(regular.recoveryProbe).toBe(false);
    regular.release();
  } finally {
    clock.mockRestore();
  }
});

test("ranking pondera sucesso recente e latência para cada modelo", async () => {
  const gate = new Gate(3, 1, 8, 100, [false, false, false], () => true);
  gate.record(0, defaultModel, 100);
  for (let i = 0; i < 5; i++) gate.record(0, defaultModel);
  gate.record(1, defaultModel, 140);
  gate.record(2, defaultModel, 200);
  const best = await gate.enter(defaultModel, new AbortController().signal);
  expect(best.index).toBe(1);
  best.release();
});

test("rodízio avalia a velocidade de geração entre chaves e perfis e volta a amostrar o mais lento", async () => {
  const state = openDashboardState(":memory:");
  let now = Date.now();
  const clock = spyOn(Date, "now").mockImplementation(() => now);
  const calls: string[] = [];
  async function* generate(id: string, firstByteMs: number, streamMs: number): AsyncGenerator<Step> {
    calls.push(id);
    now += firstByteMs;
    yield success[0];
    yield { kind: "event", event: { choices: [{ delta: { content: "ok" } }] } };
    now += streamMs;
    yield { kind: "event", event: { choices: [{ delta: {}, finish_reason: "stop" }], usage: { completion_tokens: 128 } } };
  }
  try {
    const key: NvidiaApiSource = {
      kind: "nvidia-api", account: "NVIDIA_API_KEY", models: [defaultModel],
      predict: () => generate("api", 150, 100),
    };
    const handler = createHandler([{} as BrowserContext, key], () => generate("playground", 50, 1000),
      {}, { state, list: async () => [] } as unknown as Dashboard);
    const settings = await handler(new Request("http://localhost/dashboard/settings", {
      method: "POST", headers: { origin: "http://localhost", "content-type": "application/json" },
      body: JSON.stringify({ priority: "balanced" }),
    }));
    expect(settings.status).toBe(200);
    for (let attempt = 0; attempt < 18; attempt++) expect((await complete(handler)).status).toBe(200);
    expect(calls).toEqual(["playground", ...Array(16).fill("api"), "playground"]);
  } finally {
    clock.mockRestore();
    state.close();
  }
});
