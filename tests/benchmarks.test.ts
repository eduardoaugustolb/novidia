import { expect, test } from "bun:test";
import type { BrowserContext } from "playwright";
import { openDashboardState } from "../backend/dashboard-state";
import { createHandler, type Dashboard, type Step } from "../backend/http";
import { buildBenchmarkSnapshot } from "../backend/proxy/benchmarks";
import { OrchestratorTimeoutError, defaults, UpstreamError } from "../backend/proxy/failures";
import { createRunner } from "../backend/proxy/generation";

const model = "minimaxai/minimax-m3.1-flash";
const secondModel = "z-ai/glm5";

function makeFakeGate() {
  return {
    cooldown() {},
    penalize() {},
    record() {},
    async waitForCooldown() {
      return false;
    },
  };
}

function makeFakeDashboard(state: ReturnType<typeof openDashboardState>): Dashboard {
  const context = { on() {}, async close() {} } as unknown as BrowserContext;
  return {
    directory: "",
    configuration: [["Navegador", "Chromium sem janela"]],
    browserSettings: { deviceMask: true },
    state,
    list: async () => ["conta-1"],
    source: id => ({ account: id, launch: async () => context }),
    async perform() {
      return {};
    },
  };
}

test("createRunner combina timestamps por fase e fila no sucesso e na falha", async () => {
  const state = openDashboardState(":memory:");
  let attempt = 0;
  let completedTiming: any;
  let failedTiming: any;

  const run = createRunner({
    accountId: () => "conta-1",
    gate: makeFakeGate(),
    log() {},
    pendingCalls: new Map(),
    policy: defaults,
    state,
    showGlmReasoning: () => true,
    transport: () => "playground",
    upstream: async () => {
      attempt += 1;
      if (attempt === 1) {
        return {
          steps: (async function* (): AsyncGenerator<Step, void, void> {
            await Bun.sleep(5);
            yield {
              kind: "timing",
              timing: {
                page_mode: "recycled",
                page_prep_ms: 14,
                submit_ms: 38,
                dispatch_ms: 165,
                upstream_wait_ms: 210,
                http_status: 200,
              },
            };
            yield { kind: "meta", status: 200, headers: { "content-type": "text/event-stream" } };
            yield {
              kind: "event",
              event: {
                choices: [{ index: 0, delta: { content: "olá" } }],
              },
            };
            await Bun.sleep(6);
            yield {
              kind: "event",
              event: {
                choices: [{ index: 0, delta: {}, finish_reason: "stop" }],
                usage: { prompt_tokens: 12, completion_tokens: 3 },
              },
            };
          })(),
        };
      }
      return {
        steps: (async function* (): AsyncGenerator<Step, void, void> {
          yield {
            kind: "timing",
            timing: {
              page_mode: "cold",
              page_prep_ms: 420,
              submit_ms: 55,
              dispatch_ms: 300,
              http_status: 504,
            },
          };
          throw new UpstreamError(504, "timeout simulado", "upstream");
        })(),
      };
    },
  });

  await run(
    { index: 0, release() {}, switchAccount: () => null },
    model,
    { messages: [{ role: "user", content: "oi" }], stream: true },
    new AbortController().signal,
    () => true,
    undefined,
    {
      queueMs: 25,
      onComplete(metrics) {
        completedTiming = metrics.timing;
      },
    },
  );

  expect(completedTiming).toMatchObject({
    queue_ms: 25,
    page_mode: "recycled",
    page_prep_ms: 14,
    submit_ms: 38,
    dispatch_ms: 165,
    upstream_wait_ms: 210,
    http_status: 200,
  });
  expect(completedTiming.first_byte_ms).toBeGreaterThanOrEqual(4);
  expect(completedTiming.stream_ms).toBeGreaterThanOrEqual(0);
  expect(completedTiming.total_ms).toBeGreaterThanOrEqual(25);

  await expect(run(
    { index: 0, release() {}, switchAccount: () => null },
    model,
    { messages: [{ role: "user", content: "oi" }] },
    new AbortController().signal,
    null,
    undefined,
    {
      policy: { ...defaults, stall: { tries: 1, base: 1 } },
      queueMs: 9,
      onFailure(info) {
        failedTiming = info.timing;
      },
    },
  )).rejects.toThrow("timeout simulado");

  expect(failedTiming).toMatchObject({
    queue_ms: 9,
    page_mode: "cold",
    page_prep_ms: 420,
    submit_ms: 55,
    dispatch_ms: 300,
    http_status: 504,
  });
  expect(failedTiming.total_ms).toBeGreaterThanOrEqual(9);
});

test("dashboard-state persiste request_timings e buildBenchmarkSnapshot calcula percentis e filtros", () => {
  const state = openDashboardState(":memory:");
  state.recordTiming({
    at: "2026-12-03T18:00:00.000Z",
    source: "direct",
    model,
    account: "conta-1",
    transport: "playground",
    page_mode: "recycled",
    ok: true,
    http_status: 200,
    queue_ms: 0,
    page_prep_ms: 10,
    submit_ms: 40,
    dispatch_ms: 150,
    upstream_wait_ms: 300,
    stream_ms: 200,
    first_byte_ms: 520,
    total_ms: 720,
    output_tokens: 20,
    tokens_per_sec: 100,
  });
  state.recordTiming({
    at: "2026-12-03T18:01:00.000Z",
    source: "benchmark",
    model: secondModel,
    account: "NVIDIA_API_KEY_1",
    transport: "nvidia-api",
    page_mode: "api",
    ok: true,
    http_status: 200,
    queue_ms: 2,
    upstream_wait_ms: 250,
    stream_ms: 100,
    first_byte_ms: 260,
    total_ms: 360,
    output_tokens: 15,
    tokens_per_sec: 150,
  });
  state.recordTiming({
    at: "2026-12-03T18:02:00.000Z",
    source: "orchestrator",
    model,
    account: "conta-1",
    transport: "playground",
    page_mode: "cold",
    ok: false,
    failure_kind: "stall",
    http_status: 504,
    queue_ms: 5,
    page_prep_ms: 1800,
    submit_ms: 120,
    dispatch_ms: 900,
    total_ms: 3000,
  });

  const rows = state.timings(50);
  expect(rows).toHaveLength(3);
  expect(rows[0].at).toBe("2026-12-03T18:02:00.000Z");

  const full = buildBenchmarkSnapshot(rows);
  expect(full.summary).toMatchObject({
    samples: 3,
    ok_count: 2,
    error_count: 1,
    success_rate: 66.7,
    p50_total_ms: 360,
    p95_total_ms: 720,
  });
  expect(full.filters.models).toEqual([model, secondModel]);
  expect(full.filters.page_modes).toEqual(["api", "cold", "recycled"]);
  expect(full.by_page_mode.map(item => item.key)).toEqual(["api", "cold", "recycled"]);

  const dispatchStage = full.stages.find(item => item.key === "dispatch_ms");
  expect(dispatchStage).toMatchObject({
    count: 2,
    min_ms: 150,
    max_ms: 900,
    avg_ms: 525,
  });

  const onlyModel = buildBenchmarkSnapshot(rows, { model: secondModel, page_mode: "api" });
  expect(onlyModel.summary.samples).toBe(1);
  expect(onlyModel.recent[0].account).toBe("NVIDIA_API_KEY_1");

  state.resetTimings();
  expect(state.timings(50)).toHaveLength(0);
});

test("endpoints /dashboard/benchmarks registram requisições, filtram, rodam benchmark e limpam histórico", async () => {
  const state = openDashboardState(":memory:");
  const dashboard = makeFakeDashboard(state);
  const context = { on() {}, async close() {} } as unknown as BrowserContext;
  const handler = createHandler([{ account: "conta-1", launch: async () => context }], async function* () {
    yield {
      kind: "timing",
      timing: {
        page_mode: "cold",
        page_prep_ms: 15,
        submit_ms: 35,
        dispatch_ms: 120,
        upstream_wait_ms: 310,
        http_status: 200,
      },
    };
    yield { kind: "meta", status: 200, headers: { "content-type": "text/event-stream" } };
    yield {
      kind: "event",
      event: {
        choices: [{ index: 0, delta: { content: "pong" }, finish_reason: "stop" }],
        usage: { prompt_tokens: 8, completion_tokens: 2 },
      },
    };
  }, {}, dashboard);

  const origin = "http://localhost";
  const chatRes = await handler(new Request(origin + "/v1/chat/completions", {
    method: "POST",
    body: JSON.stringify({ model, messages: [{ role: "user", content: "ping" }] }),
  }));
  expect(chatRes.status).toBe(200);
  await chatRes.json();

  const initialBenchRes = await handler(new Request(origin + "/dashboard/benchmarks"));
  expect(initialBenchRes.status).toBe(200);
  expect(initialBenchRes.headers.get("cache-control")).toBe("no-store");
  const initialData = await initialBenchRes.json();
  expect(initialData.summary.samples).toBe(1);
  expect(initialData.recent[0]).toMatchObject({
    source: "direct",
    model,
    account: "conta-1",
    transport: "playground",
    page_mode: "cold",
    ok: true,
    page_prep_ms: 15,
    submit_ms: 35,
    dispatch_ms: 120,
    upstream_wait_ms: 310,
    http_status: 200,
  });

  const forbiddenRes = await handler(new Request(origin + "/dashboard/benchmarks", {
    method: "POST",
    headers: { "content-type": "application/json", origin: "https://outro.example" },
    body: JSON.stringify({ action: "reset" }),
  }));
  expect(forbiddenRes.status).toBe(403);

  const runRes = await handler(new Request(origin + "/dashboard/benchmarks", {
    method: "POST",
    headers: { "content-type": "application/json", origin },
    body: JSON.stringify({ action: "run", model, count: 2 }),
  }));
  expect(runRes.status).toBe(200);
  const runBody = await runRes.json();
  expect(runBody.results).toHaveLength(2);
  expect(runBody.benchmarks.summary.samples).toBe(3);

  const filteredRes = await handler(new Request(origin + "/dashboard/benchmarks?source=benchmark&model=" + encodeURIComponent(model)));
  const filteredBody = await filteredRes.json();
  expect(filteredBody.summary.samples).toBe(2);

  const fallbackReset = await handler(new Request(origin + "/dashboard/accounts", {
    method: "POST",
    headers: { "content-type": "application/json", origin },
    body: JSON.stringify({ action: "benchmarks", payload: { action: "reset" } }),
  }));
  expect(fallbackReset.status).toBe(200);
  const afterReset = await fallbackReset.json();
  expect(afterReset.benchmarks.summary.samples).toBe(0);
});

test("OrchestratorTimeoutError via AbortSignal penaliza a conta e preserva failureTiming como stall", async () => {
  const penalties: Array<{ index: number; failure: string }> = [];
  let failureInfo: any;
  const controller = new AbortController();
  const run = createRunner({
    accountId: () => "conta-travada",
    gate: {
      cooldown() {},
      penalize(index, failure) {
        penalties.push({ index, failure });
      },
      record() {},
      async waitForCooldown() {
        return false;
      },
    },
    log() {},
    pendingCalls: new Map(),
    policy: defaults,
    showGlmReasoning: () => true,
    transport: () => "playground",
    upstream: async (_idx, _model, _payload, signal) => ({
      steps: (async function* (): AsyncGenerator<Step, void, void> {
        yield {
          kind: "timing",
          timing: { page_mode: "warm", page_prep_ms: 8, submit_ms: 40, dispatch_ms: 210 },
        };
        await new Promise<void>((_, reject) => {
          signal.addEventListener("abort", () => {
            reject(signal.reason);
          }, { once: true });
          controller.abort(new OrchestratorTimeoutError(60_000, "first_byte"));
        });
      })(),
    }),
  });

  await expect(run(
    { index: 0, release() {}, switchAccount: () => null },
    model,
    { messages: [{ role: "user", content: "oi" }] },
    controller.signal,
    null,
    undefined,
    {
      queueMs: 3,
      onFailure(info) {
        failureInfo = info;
      },
    },
  )).rejects.toThrow("janela de resposta do orquestrador");

  expect(penalties).toEqual([{ index: 0, failure: "stall" }]);
  expect(failureInfo).toMatchObject({
    failure: "stall",
    status: 504,
    timing: {
      queue_ms: 3,
      page_mode: "warm",
      page_prep_ms: 8,
      submit_ms: 40,
      dispatch_ms: 210,
    },
  });
});
