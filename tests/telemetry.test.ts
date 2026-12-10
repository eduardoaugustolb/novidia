import { expect, test } from "bun:test";
import type { BrowserContext } from "playwright";
import { defaultModel } from "../backend/cli";
import { openDashboardState } from "../backend/dashboard-state";
import { createHandler, type Dashboard } from "../backend/http";
import { analyzeRequest, classifyName, estimateTokens } from "../backend/telemetry";

test("classifica tools, MCPs e skills pelos nomes e pelo prompt", () => {
  expect(classifyName("mcp__playwright__click")).toEqual({ kind: "mcp", name: "playwright" });
  expect(classifyName("skill__impeccable")).toEqual({ kind: "skill", name: "impeccable" });
  expect(classifyName("Read")).toEqual({ kind: "tool", name: "Read" });

  const analysis = analyzeRequest({
    messages: [
      { role: "system", content: '<skill-loaded name="impeccable">conteúdo da skill</skill-loaded>' },
      { role: "user", content: "resuma o repositório" },
      { role: "tool", tool_call_id: "call_1", content: "conteúdo do arquivo" },
    ],
    tools: [
      { type: "function", function: { name: "mcp__playwright__click", description: "clica" } },
      { type: "function", function: { name: "Read", description: "lê" } },
    ],
  });
  expect(analysis.declared.map(item => item.kind)).toEqual(["mcp", "tool"]);
  expect(analysis.skills.map(item => item.name)).toEqual(["impeccable"]);
  expect(analysis.prompts.some(item => item.role === "user")).toBe(true);
  expect(analysis.results[0]).toMatchObject({ kind: "tool", name: "call_1" });
  expect(analysis.estimatedInput).toBeGreaterThan(0);
});

test("a telemetria guarda eventos, itens e execuções por modelo", () => {
  const state = openDashboardState(":memory:");
  try {
    state.recordTelemetry({
      model: defaultModel, account: "teste", transport: "playground", duration_ms: 1200,
      measured: true, input_tokens: 100, output_tokens: 40, total_tokens: 140,
      prompt_tokens: 60, tool_tokens: 20, skill_tokens: 10, mcp_tokens: 10,
      declared_tools: 2, declared_mcps: 1, declared_skills: 1,
      tool_calls: 3, mcp_calls: 1, skill_calls: 0,
    }, [
      { kind: "tool", name: "Read", tokens: 20, calls: 3 },
      { kind: "mcp", name: "playwright", tokens: 10, calls: 1 },
      { kind: "skill", name: "impeccable", tokens: 10, calls: 0 },
    ]);
    state.recordRun({
      model: defaultModel, account: "teste", kind: "tool", name: "Read",
      duration_ms: 850, tokens: 120, source: "observado", calls: 0,
    });
    const snapshot = state.telemetry();
    expect(snapshot.totals).toMatchObject({ events: 1, input_tokens: 100, output_tokens: 40, total_tokens: 140 });
    expect(snapshot.models[0]).toMatchObject({ model: defaultModel, tool_tokens: 20, mcp_tokens: 10 });
    expect(snapshot.items).toContainEqual(expect.objectContaining({ kind: "tool", name: "Read", calls: 3, duration_ms: 850 }));
    expect(snapshot.runs[0]).toMatchObject({ kind: "tool", name: "Read", duration_ms: 850, source: "observado" });
  } finally {
    state.close();
  }
});

test("o proxy registra a telemetria da geração e aceita relatos do cliente", async () => {
  const state = openDashboardState(":memory:");
  const context = { on() {}, async close() {} } as unknown as BrowserContext;
  const dashboard: Dashboard = {
    directory: "",
    state,
    list: async () => [],
    source: id => ({ account: id, launch: async () => context }),
    async perform() { return {}; },
  };
  const handler = createHandler([context], async function* () {
    yield { kind: "meta", status: 200, headers: {} };
    yield { kind: "event", event: {
      choices: [{ finish_reason: "stop", delta: { content: "ok" } }],
      usage: { prompt_tokens: 30, completion_tokens: 5 },
    } };
  }, {}, dashboard);
  const origin = "http://localhost";
  try {
    const response = await handler(new Request(origin + "/v1/chat/completions", {
      method: "POST",
      body: JSON.stringify({
        model: defaultModel,
        messages: [{ role: "user", content: "Oi" }],
        tools: [{ type: "function", function: { name: "mcp__playwright__click", description: "clica" } }],
      }),
    }));
    expect(response.status).toBe(200);

    const telemetry = await (await handler(new Request(origin + "/dashboard/telemetry"))).json();
    expect(telemetry.totals).toMatchObject({ events: 1, input_tokens: 30, output_tokens: 5 });
    expect(telemetry.items).toContainEqual(expect.objectContaining({ kind: "mcp", name: "playwright" }));

    const report = await handler(new Request(origin + "/dashboard/telemetry", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({
        events: [{ kind: "tool", name: "Read", model: defaultModel, duration_ms: 420, tokens: 90 }],
      }),
    }));
    expect(report.status).toBe(200);
    expect(await report.json()).toEqual({ ok: true, accepted: 1 });

    const after = await (await handler(new Request(origin + "/dashboard/telemetry"))).json();
    expect(after.runs).toContainEqual(expect.objectContaining({ kind: "tool", name: "Read", duration_ms: 420, source: "cliente" }));
  } finally {
    state.close();
  }
});

test("o tempo real da ferramenta é medido entre o pedido e o resultado", async () => {
  const state = openDashboardState(":memory:");
  const context = { on() {}, async close() {} } as unknown as BrowserContext;
  const dashboard: Dashboard = {
    directory: "",
    state,
    list: async () => [],
    source: id => ({ account: id, launch: async () => context }),
    async perform() { return {}; },
  };
  let call = 0;
  const handler = createHandler([context], async function* () {
    call++;
    yield { kind: "meta", status: 200, headers: {} };
    if (call === 1) {
      yield { kind: "event", event: {
        choices: [{ finish_reason: "tool_calls", delta: { tool_calls: [{ index: 0, id: "call_1", function: { name: "Read", arguments: "{}" } }] } }],
        usage: { prompt_tokens: 10, completion_tokens: 2 },
      } };
      return;
    }
    yield { kind: "event", event: {
      choices: [{ finish_reason: "stop", delta: { content: "ok" } }],
      usage: { prompt_tokens: 12, completion_tokens: 2 },
    } };
  }, {}, dashboard);
  const origin = "http://localhost";
  try {
    await handler(new Request(origin + "/v1/chat/completions", {
      method: "POST",
      body: JSON.stringify({ model: defaultModel, messages: [{ role: "user", content: "leia" }] }),
    }));
    await Bun.sleep(30);
    await handler(new Request(origin + "/v1/chat/completions", {
      method: "POST",
      body: JSON.stringify({
        model: defaultModel,
        messages: [
          { role: "user", content: "leia" },
          { role: "assistant", content: null, tool_calls: [{ id: "call_1", type: "function", function: { name: "Read", arguments: "{}" } }] },
          { role: "tool", tool_call_id: "call_1", content: "conteúdo do arquivo" },
        ],
      }),
    }));
    const telemetry = await (await handler(new Request(origin + "/dashboard/telemetry"))).json();
    const observed = telemetry.runs.find((run: any) => run.source === "observado");
    expect(observed).toMatchObject({ kind: "tool", name: "Read" });
    expect(observed.duration_ms).toBeGreaterThanOrEqual(20);
  } finally {
    state.close();
  }
});

test("a estimativa de tokens cresce com o tamanho do texto", () => {
  expect(estimateTokens("")).toBe(0);
  expect(estimateTokens("a".repeat(400))).toBeGreaterThan(80);
});
