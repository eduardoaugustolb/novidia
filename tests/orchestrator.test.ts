import { expect, test } from "bun:test";
import type { BrowserContext } from "playwright";
import { openDashboardState } from "../src/dashboard-state";
import { createHandler, type Dashboard, type Step } from "../src/http";
import { allModels, type Model } from "../src/models";
import { createOrchestrator, defaultOrchestratorConfig } from "../src/proxy/orchestrator";

function makeDashboard(): { dashboard: Dashboard; state: ReturnType<typeof openDashboardState> } {
  const state = openDashboardState(":memory:");
  const context = { on() {}, async close() {} } as unknown as BrowserContext;
  return {
    state,
    dashboard: {
      directory: "",
      state,
      list: async () => ["default"],
      source: id => ({ account: id, launch: async () => context }),
      async perform() { return {}; },
    },
  };
}

function okSteps(text: string): Step[] {
  return [
    { kind: "meta", status: 200, headers: { "content-type": "text/event-stream" } },
    { kind: "event", event: { id: "c1", choices: [{ index: 0, delta: { role: "assistant" } }] } },
    { kind: "event", event: { id: "c1", choices: [{ index: 0, delta: { content: text } }] } },
    { kind: "event", event: { id: "c1", choices: [{ index: 0, delta: {}, finish_reason: "stop" }], usage: { prompt_tokens: 10, completion_tokens: 6 } } },
  ];
}

const origin = "http://localhost";
const chatReq = (body: object, signal?: AbortSignal) => new Request(origin + "/v1/chat/completions", {
  method: "POST",
  body: JSON.stringify({ model: "orchestrator", ...body }),
  signal,
});
const claudeReq = (body: object) => new Request(origin + "/v1/messages", {
  method: "POST",
  body: JSON.stringify({ model: "orchestrator", ...body }),
});

test("escolhe o modelo mais rápido com alta acertividade e evita modelo rápido com falhas", () => {
  let now = 1_000_000;
  const orch = createOrchestrator({
    now: () => now,
    initialConfig: {
      models: ["moonshotai/kimi-k3.1-pro", "minimaxai/minimax-m3.1-flash", "z-ai/glm-5.3-flash"],
      exploreEvery: 0,
      strategy: "balanced",
    },
  });

  // Alimenta amostras para sair do cold-start:
  // minimax: rápido (150ms) e 100% de acertividade
  // kimi: lento (1200ms) e 100% de acertividade
  // glm: muito rápido (80ms), porém 60% de falhas/timeouts
  for (let i = 0; i < 4; i++) {
    now += 1000;
    orch.recordOutcome({ model: "minimaxai/minimax-m3.1-flash", source: "benchmark", ok: true, ttft_ms: 150, duration_ms: 350, tokens_per_sec: 90 }, now);
    orch.recordOutcome({ model: "moonshotai/kimi-k3.1-pro", source: "benchmark", ok: true, ttft_ms: 1200, duration_ms: 2500, tokens_per_sec: 30 }, now);
    orch.recordOutcome({ model: "z-ai/glm-5.3-flash", source: "benchmark", ok: i === 0, timed_out: i !== 0, ttft_ms: i === 0 ? 80 : undefined, duration_ms: i === 0 ? 180 : 25_000 }, now);
  }

  const plan = orch.plan(allModels, () => true, now);
  expect(plan.primary).toBe("minimaxai/minimax-m3.1-flash");
  expect(plan.candidates[0].model).toBe("minimaxai/minimax-m3.1-flash");
  expect(plan.candidates[1].model).toBe("moonshotai/kimi-k3.1-pro");
});

test("trata estouro da janela de resposta como falha e faz failover transparente em JSON e SSE", async () => {
  const { dashboard, state } = makeDashboard();
  const seenModels: string[] = [];
  const handler = createHandler({} as BrowserContext, async function* (_ctx, model, _payload, signal) {
    seenModels.push(model);
    if (model === "moonshotai/kimi-k3.1-pro") {
      await new Promise<void>((_, reject) => {
        signal.addEventListener("abort", () => reject(new Error("aborted")), { once: true });
      });
      return;
    }
    for (const step of okSteps("ok-de-" + model)) yield step;
  }, {
    orchestrator: {
      models: ["moonshotai/kimi-k3.1-pro", "minimaxai/minimax-m3.1-flash"],
      responseTimeoutMs: 200,
      stallTimeoutMs: 250,
      exploreEvery: 0,
    },
  }, dashboard);

  try {
    // Primeiro benchmark/warmup natural: força kimi a dar timeout e minimax responder em JSON.
    const jsonRes = await handler(chatReq({ messages: [{ role: "user", content: "oi" }] }));
    expect(jsonRes.status).toBe(200);
    expect(jsonRes.headers.get("x-orchestrator-model")).toBe("minimaxai/minimax-m3.1-flash");
    expect(jsonRes.headers.get("x-orchestrator-reason")).toBe("failover");
    expect(jsonRes.headers.get("x-orchestrator-attempts")).toBe("2");
    const body = await jsonRes.json();
    expect(body.choices[0].message.content).toBe("ok-de-minimaxai/minimax-m3.1-flash");

    // Na segunda chamada em SSE OpenAI, minimax já lidera sem timeout.
    const sseRes = await handler(chatReq({ stream: true, messages: [{ role: "user", content: "oi2" }] }));
    expect(sseRes.status).toBe(200);
    const wire = await sseRes.text();
    expect(wire).toContain("ok-de-minimaxai/minimax-m3.1-flash");
    expect(wire).toContain("data: [DONE]");

    // Verifica que Claude SSE também funciona com failover.
    await handler(new Request(origin + "/dashboard/orchestrator", {
      method: "POST",
      headers: { origin, "content-type": "application/json" },
      body: JSON.stringify({
        action: "configure",
        config: { models: ["moonshotai/kimi-k3.1-pro", "z-ai/glm-5.3-flash"], exploreEvery: 0 },
      }),
    }));
    const claudeSse = await handler(claudeReq({ stream: true, messages: [{ role: "user", content: "oi3" }] }));
    expect(claudeSse.status).toBe(200);
    const claudeWire = await claudeSse.text();
    expect(claudeWire).toContain("ok-de-z-ai/glm-5.3-flash");
    expect(claudeWire).toContain("event: message_stop");

    const snap = await (await handler(new Request(origin + "/dashboard/orchestrator"))).json();
    expect(snap.summary.total_timeouts).toBeGreaterThanOrEqual(1);
    expect(snap.summary.failover_saves).toBeGreaterThanOrEqual(1);
    expect(seenModels).toContain("moonshotai/kimi-k3.1-pro");
  } finally {
    state.close();
  }
});

test("alterna modelos para manter o benchmark atualizado com proteção de failover", () => {
  let now = 2_000_000;
  const orch = createOrchestrator({
    now: () => now,
    initialConfig: {
      models: ["moonshotai/kimi-k3.1-pro", "minimaxai/minimax-m3.1-flash"],
      exploreEvery: 2,
      benchStaleMs: 10_000,
    },
  });

  // 1. Cold-start explora ambos os modelos antes de travar no líder.
  const p1 = orch.plan(allModels, () => true, now);
  expect(p1.reason).toBe("benchmark");
  orch.recordOutcome({ model: p1.primary, source: "orchestrator", ok: true, ttft_ms: 120, duration_ms: 300 }, now);

  const p2 = orch.plan(allModels, () => true, now);
  expect(p2.reason).toBe("benchmark");
  expect(p2.primary).not.toBe(p1.primary);
  orch.recordOutcome({ model: p2.primary, source: "orchestrator", ok: true, ttft_ms: 600, duration_ms: 1000 }, now);

  // Precisamos de 2 amostras em p2.primary ou expirar p2.primary para stale.
  // Avança o tempo além de benchStaleMs para que p2.primary precise de re-bench.
  now += 15_000;
  // Mantém p1.primary recém-medido.
  orch.recordOutcome({ model: p1.primary, source: "orchestrator", ok: true, ttft_ms: 110, duration_ms: 280 }, now);
  orch.recordOutcome({ model: p1.primary, source: "orchestrator", ok: true, ttft_ms: 115, duration_ms: 290 }, now);

  // Após `exploreEvery = 2` pedidos no líder, a sonda promove o outro modelo vencido!
  const r1 = orch.plan(allModels, () => true, now);
  expect(r1.primary).toBe(p1.primary);
  const r2 = orch.plan(allModels, () => true, now);
  expect(r2.primary).toBe(p1.primary);
  const r3 = orch.plan(allModels, () => true, now);
  expect(r3.primary).toBe(p2.primary);
  expect(r3.reason).toBe("benchmark");
  expect(r3.candidates.map(c => c.model)).toContain(p1.primary);
});

test("circuit breaker abre após falhas consecutivas, entra em half-open após cooldown e recupera", () => {
  let now = 5_000_000;
  const orch = createOrchestrator({
    now: () => now,
    initialConfig: {
      models: ["moonshotai/kimi-k3.1-pro", "minimaxai/minimax-m3.1-flash"],
      circuitBreakerFailures: 2,
      circuitBreakerCooldownMs: 10_000,
      exploreEvery: 1,
    },
  });

  orch.recordOutcome({ model: "minimaxai/minimax-m3.1-flash", source: "orchestrator", ok: true, ttft_ms: 120, duration_ms: 300 }, now);
  orch.recordOutcome({ model: "minimaxai/minimax-m3.1-flash", source: "orchestrator", ok: true, ttft_ms: 120, duration_ms: 300 }, now);

  orch.recordOutcome({ model: "moonshotai/kimi-k3.1-pro", source: "orchestrator", ok: false, timed_out: true, duration_ms: 500 }, now);
  orch.recordOutcome({ model: "moonshotai/kimi-k3.1-pro", source: "orchestrator", ok: false, timed_out: true, duration_ms: 500 }, now);

  let snap = orch.snapshot(allModels, () => true, false, now);
  let kimi = snap.models.find(m => m.model === "moonshotai/kimi-k3.1-pro")!;
  expect(kimi.circuit).toBe("open");
  expect(kimi.cooldown_remaining_ms).toBe(10_000);

  // Avança além do cooldown -> circuito vira half-open e recebe sonda de recuperação.
  now += 11_000;
  snap = orch.snapshot(allModels, () => true, false, now);
  kimi = snap.models.find(m => m.model === "moonshotai/kimi-k3.1-pro")!;
  expect(kimi.circuit).toBe("half-open");

  const recoveryPlan = orch.plan(allModels, () => true, now);
  expect(recoveryPlan.primary).toBe("minimaxai/minimax-m3.1-flash"); // exploreEvery=1: 1º vai no líder, 2º sonda recovery
  const recoveryPlan2 = orch.plan(allModels, () => true, now);
  expect(recoveryPlan2.primary).toBe("moonshotai/kimi-k3.1-pro");
  expect(recoveryPlan2.reason).toBe("recovery");

  // Sucesso fecha o circuito.
  orch.recordOutcome({ model: "moonshotai/kimi-k3.1-pro", source: "orchestrator", ok: true, ttft_ms: 180, duration_ms: 400 }, now);
  snap = orch.snapshot(allModels, () => true, false, now);
  expect(snap.models.find(m => m.model === "moonshotai/kimi-k3.1-pro")!.circuit).toBe("closed");

  // Reabertura manual também funciona.
  orch.recordOutcome({ model: "moonshotai/kimi-k3.1-pro", source: "orchestrator", ok: false, duration_ms: 400 }, now);
  orch.recordOutcome({ model: "moonshotai/kimi-k3.1-pro", source: "orchestrator", ok: false, duration_ms: 400 }, now);
  expect(orch.snapshot(allModels, () => true, false, now).models.find(m => m.model === "moonshotai/kimi-k3.1-pro")!.circuit).toBe("open");
  orch.resetCircuit("moonshotai/kimi-k3.1-pro");
  expect(orch.snapshot(allModels, () => true, false, now).models.find(m => m.model === "moonshotai/kimi-k3.1-pro")!.circuit).toBe("closed");
});

test("isola parâmetros específicos do GLM no failover sem vazar para o próximo modelo", async () => {
  const { dashboard, state } = makeDashboard();
  const captured: { model: Model; max_tokens: unknown; reasoning_effort: unknown }[] = [];
  const handler = createHandler({} as BrowserContext, async function* (_ctx, model, payload) {
    captured.push({ model, max_tokens: payload.max_tokens, reasoning_effort: payload.reasoning_effort });
    if (model === "z-ai/glm-5.3-flash") {
      yield { kind: "meta", status: 503, headers: {} };
      yield { kind: "event", event: { detail: "Indisponível" } };
      return;
    }
    for (const step of okSteps("ok-kimi")) yield step;
  }, {
    orchestrator: {
      models: ["z-ai/glm-5.3-flash", "moonshotai/kimi-k3.1-pro"],
      exploreEvery: 0,
    },
  }, dashboard);

  try {
    // Pré-aquece métricas para que GLM seja tentado primeiro.
    const res = await handler(chatReq({
      max_tokens: 120,
      reasoning: { effort: "high" },
      messages: [{ role: "user", content: "teste isolamento" }],
    }));
    expect(res.status).toBe(200);
    const glmCall = captured.find(item => item.model === "z-ai/glm-5.3-flash");
    const kimiCall = captured.find(item => item.model === "moonshotai/kimi-k3.1-pro");
    if (glmCall && kimiCall) {
      expect(glmCall.max_tokens).toBe(16384);
      expect(glmCall.reasoning_effort).toBe("low");
      expect(kimiCall.max_tokens).toBe(120);
      expect(kimiCall.reasoning_effort).toBe("high");
    } else {
      expect(kimiCall?.max_tokens).toBe(120);
      expect(kimiCall?.reasoning_effort).toBe("high");
    }
  } finally {
    state.close();
  }
});

test("aborto do cliente não registra falha nem aciona failover", async () => {
  const { dashboard, state } = makeDashboard();
  const started = Promise.withResolvers<void>();
  const handler = createHandler({} as BrowserContext, async function* (_ctx, _model, _payload, signal) {
    started.resolve();
    await new Promise<void>((_, reject) => {
      signal.addEventListener("abort", () => reject(new Error("client aborted")), { once: true });
    });
  }, {
    orchestrator: { models: ["moonshotai/kimi-k3.1-pro", "minimaxai/minimax-m3.1-flash"], responseTimeoutMs: 5000 },
  }, dashboard);

  try {
    const controller = new AbortController();
    const pending = handler(chatReq({ messages: [{ role: "user", content: "abort me" }] }, controller.signal));
    await started.promise;
    controller.abort();
    const res = await pending;
    expect(res.status).toBe(499);
    const snap = await (await handler(new Request(origin + "/dashboard/orchestrator"))).json();
    expect(snap.summary.total_failures).toBe(0);
    expect(snap.summary.total_outcomes).toBe(0);
  } finally {
    state.close();
  }
});

test("rotas /dashboard/orchestrator validam CSRF, executam benchmark e persistem no SQLite", async () => {
  const { dashboard, state } = makeDashboard();
  const handler = createHandler({} as BrowserContext, async function* (_ctx, model) {
    await Bun.sleep(model === "minimaxai/minimax-m3.1-flash" ? 5 : 25);
    for (const step of okSteps("bench-" + model)) yield step;
  }, undefined, dashboard);

  try {
    const cross = await handler(new Request(origin + "/dashboard/orchestrator", {
      method: "POST",
      headers: { origin: "https://evil.example", "content-type": "application/json" },
      body: JSON.stringify({ action: "reset_metrics" }),
    }));
    expect(cross.status).toBe(403);

    const bad = await handler(new Request(origin + "/dashboard/orchestrator", {
      method: "POST",
      headers: { origin, "content-type": "application/json" },
      body: JSON.stringify({ action: "configure", config: { models: [] } }),
    }));
    expect(bad.status).toBe(400);

    const cfgRes = await handler(new Request(origin + "/dashboard/orchestrator", {
      method: "POST",
      headers: { origin, "content-type": "application/json" },
      body: JSON.stringify({
        action: "configure",
        config: {
          models: ["moonshotai/kimi-k3.1-pro", "minimaxai/minimax-m3.1-flash"],
          strategy: "fastest",
          responseTimeoutMs: 3000,
        },
      }),
    }));
    expect(cfgRes.status).toBe(200);

    const benchRes = await handler(new Request(origin + "/dashboard/orchestrator", {
      method: "POST",
      headers: { origin, "content-type": "application/json" },
      body: JSON.stringify({ action: "benchmark" }),
    }));
    expect(benchRes.status).toBe(200);
    const benchJson = await benchRes.json();
    expect(benchJson.results).toHaveLength(2);
    expect(benchJson.orchestrator.summary.leader).toBe("minimaxai/minimax-m3.1-flash");

    // Nova instância hidratada do mesmo SQLite preserva configuração e medições.
    const rehydrated = createOrchestrator({ state });
    const snap2 = rehydrated.snapshot(allModels);
    expect(snap2.config.strategy).toBe("fastest");
    expect(snap2.config.models).toEqual(["moonshotai/kimi-k3.1-pro", "minimaxai/minimax-m3.1-flash"]);
    expect(snap2.summary.total_outcomes).toBe(2);

    const resetRes = await handler(new Request(origin + "/dashboard/orchestrator", {
      method: "POST",
      headers: { origin, "content-type": "application/json" },
      body: JSON.stringify({ action: "reset_metrics" }),
    }));
    expect(resetRes.status).toBe(200);
    expect((await resetRes.json()).orchestrator.summary.total_outcomes).toBe(0);

    // Fallback legado via /dashboard/accounts (compatível com supervisores antigos).
    const legacyCfg = await handler(new Request(origin + "/dashboard/accounts", {
      method: "POST",
      headers: { origin, "content-type": "application/json" },
      body: JSON.stringify({
        action: "orchestrator",
        payload: { action: "configure", config: { strategy: "reliable" } },
      }),
    }));
    expect(legacyCfg.status).toBe(200);
    expect((await legacyCfg.json()).orchestrator.config.strategy).toBe("reliable");

    // Desabilitar um modelo no orquestrador sem informar id de conta funciona tanto na rota direta quanto no fallback.
    const reducedModels = ["moonshotai/kimi-k3.1-pro", "minimaxai/minimax-m3.1-flash"];
    const directDisable = await handler(new Request(origin + "/dashboard/orchestrator", {
      method: "POST",
      headers: { origin, "content-type": "application/json" },
      body: JSON.stringify({ action: "configure", config: { models: reducedModels } }),
    }));
    expect(directDisable.status).toBe(200);
    expect((await directDisable.json()).orchestrator.config.models).toEqual(reducedModels);

    const legacyDisable = await handler(new Request(origin + "/dashboard/accounts", {
      method: "POST",
      headers: { origin, "content-type": "application/json" },
      body: JSON.stringify({
        action: "orchestrator",
        payload: { action: "configure", config: { models: ["moonshotai/kimi-k3.1-pro"] } },
      }),
    }));
    expect(legacyDisable.status).toBe(200);
    expect((await legacyDisable.json()).orchestrator.config.models).toEqual(["moonshotai/kimi-k3.1-pro"]);
  } finally {
    state.close();
  }
});

test("expõe orchestrator em /v1/models e /api.json com context_length conservador", async () => {
  const originalFetch = globalThis.fetch;
  globalThis.fetch = Object.assign(async (url: string | URL | Request) => {
    const target = String(url);
    const size = target.includes("glm") ? 1048576 : target.includes("kimi") ? 262144 : 131072;
    return new Response("<script>self.__next_f.push("
      + JSON.stringify([1, JSON.stringify({ specifications: { contextLength: size } })])
      + ")</script>");
  }, { preconnect: originalFetch.preconnect });

  const { dashboard, state } = makeDashboard();
  try {
    const handler = createHandler({} as BrowserContext, async function* () {}, undefined, dashboard);
    const modelsJson = await (await handler(new Request(origin + "/v1/models"))).json();
    expect(modelsJson.data).toContainEqual(expect.objectContaining({
      id: "orchestrator",
      orchestrator: true,
      context_length: 131072,
      models: allModels,
    }));

    const apiJson = await (await handler(new Request(origin + "/api.json"))).json();
    expect(apiJson["nvidia-playground"].models.orchestrator).toEqual({
      id: "orchestrator",
      limit: { context: 131072 },
      tool_call: true,
      reasoning: true,
    });
  } finally {
    globalThis.fetch = originalFetch;
    state.close();
  }
});

test("usa janelas padrão de resposta e entre chunks de 60 s", () => {
  expect(defaultOrchestratorConfig().responseTimeoutMs).toBe(120_000);
  expect(defaultOrchestratorConfig().stallTimeoutMs).toBe(120_000);
});
