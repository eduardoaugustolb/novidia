import { expect, test } from "bun:test";
import type { BrowserContext } from "playwright";
import { openDashboardState } from "../backend/dashboard-state";
import { createHandler, type Dashboard, type NvidiaApiSource, type Step } from "../backend/http";
import { createLiveChatStore } from "../backend/proxy/live-chats";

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

function parseSseEvents(raw: string): Array<{ event: string; data: any }> {
  const out: Array<{ event: string; data: any }> = [];
  for (const block of raw.split(/\r?\n\r?\n/)) {
    if (!block.trim() || block.trim().startsWith(":")) continue;
    let eventName = "message";
    const dataLines: string[] = [];
    for (const line of block.split(/\r?\n/)) {
      if (line.startsWith("event:")) eventName = line.slice(6).trim();
      else if (line.startsWith("data:")) dataLines.push(line.slice(5).trim());
    }
    if (dataLines.length) {
      out.push({ event: eventName, data: JSON.parse(dataLines.join("\n")) });
    }
  }
  return out;
}

const origin = "http://localhost";

test("expõe modelo ativo em /dashboard/state sem quebrar /v1/accounts e transmite chat SSE em tempo real", async () => {
  const { dashboard, state } = makeDashboard();
  const beginOutput = Promise.withResolvers<void>();
  const chunk1 = Promise.withResolvers<void>();
  const finishGen = Promise.withResolvers<void>();
  const handler = createHandler({ account: "default", launch: async () => ({} as BrowserContext) }, async function* () {
    yield { kind: "meta", status: 200, headers: { "content-type": "text/event-stream" } } as Step;
    yield { kind: "event", event: { choices: [{ index: 0, delta: { role: "assistant" } }] } } as Step;
    await beginOutput.promise;
    yield { kind: "event", event: { choices: [{ index: 0, delta: { reasoning_content: "pensando " } }] } } as Step;
    await chunk1.promise;
    yield { kind: "event", event: { choices: [{ index: 0, delta: { content: "olá ", tool_calls: [{ index: 0, id: "tc1", function: { name: "read", arguments: '{"a":' } }] } }] } } as Step;
    await finishGen.promise;
    yield { kind: "event", event: { choices: [{ index: 0, finish_reason: "tool_calls", delta: { tool_calls: [{ index: 0, function: { arguments: '1}' } }] } }], usage: { prompt_tokens: 12, completion_tokens: 8 } } } as Step;
  }, undefined, dashboard);

  try {
    const generation = handler(new Request(origin + "/v1/chat/completions", {
      method: "POST",
      body: JSON.stringify({
        model: "minimaxai/minimax-m3.1-flash",
        messages: [
          { role: "system", content: "Seja breve." },
          { role: "user", content: "Oi!" },
        ],
      }),
    }));

    await Bun.sleep(10);

    // /v1/accounts mantém formato enxuto original.
    const v1Accounts = await (await handler(new Request(origin + "/v1/accounts"))).json();
    expect(v1Accounts.accounts[0]).not.toHaveProperty("current_model");
    expect(v1Accounts.accounts[0]).not.toHaveProperty("active_chat_id");

    // /dashboard/state traz o modelo em uso e o chatId ativo.
    const dashState = await (await handler(new Request(origin + "/dashboard/state"))).json();
    expect(dashState.accounts[0]).toMatchObject({
      id: "default",
      in_flight: 1,
      current_model: "minimaxai/minimax-m3.1-flash",
      active_models: ["minimaxai/minimax-m3.1-flash"],
      active_chat_has_output: false,
    });
    const chatId = dashState.accounts[0].active_chat_id as string;
    expect(typeof chatId).toBe("string");

    beginOutput.resolve();
    await Bun.sleep(10);
    const generating = await (await handler(new Request(origin + "/dashboard/state"))).json();
    expect(generating.accounts[0].active_chat_has_output).toBe(true);

    // Abre stream SSE ao vivo antes de concluir a resposta.
    const streamRes = await handler(new Request(origin + "/dashboard/chats/" + chatId + "/stream"));
    expect(streamRes.status).toBe(200);
    expect(streamRes.headers.get("content-type")).toBe("text/event-stream");

    chunk1.resolve();
    await Bun.sleep(10);
    finishGen.resolve();
    expect((await generation).status).toBe(200);

    const events = parseSseEvents(await streamRes.text());
    expect(events[0].event).toBe("snapshot");
    expect(events[0].data.messages).toHaveLength(2);
    expect(events[0].data.assistant.reasoning).toBe("pensando ");

    const deltas = events.filter(e => e.event === "delta").map(e => e.data);
    expect(deltas.some(d => d.content_delta === "olá ")).toBe(true);
    expect(deltas.some(d => Array.isArray(d.tool_call_deltas) && d.tool_call_deltas[0]?.name_delta === "read")).toBe(true);

    const done = events.at(-1)!;
    expect(done.event).toBe("done");
    expect(done.data.snapshot.status).toBe("completed");
    expect(done.data.snapshot.assistant.content).toBe("olá ");
    expect(done.data.snapshot.assistant.tool_calls).toEqual([{ index: 0, id: "tc1", name: "read", arguments: '{"a":1}' }]);
  } finally {
    beginOutput.resolve();
    chunk1.resolve();
    finishGen.resolve();
    state.close();
  }
});

test("fixa o cliente na conversa aberta mesmo quando o perfil inicia outro chat", async () => {
  const { dashboard, state } = makeDashboard();
  let runCount = 0;
  const holdChatA = Promise.withResolvers<void>();
  const holdChatB = Promise.withResolvers<void>();
  const handler = createHandler({ account: "default", launch: async () => ({} as BrowserContext) }, async function* (_ctx, model) {
    const id = ++runCount;
    yield { kind: "meta", status: 200, headers: { "content-type": "text/event-stream" } } as Step;
    if (id === 1) {
      yield { kind: "event", event: { choices: [{ index: 0, delta: { content: "parte-A1 " } }] } } as Step;
      await holdChatA.promise;
      yield { kind: "event", event: { choices: [{ index: 0, finish_reason: "stop", delta: { content: "parte-A2" } }] } } as Step;
    } else {
      yield { kind: "event", event: { choices: [{ index: 0, delta: { content: "segredo-do-chat-B" } }] } } as Step;
      await holdChatB.promise;
      yield { kind: "event", event: { choices: [{ index: 0, finish_reason: "stop", delta: { content: " fim-B" } }] } } as Step;
    }
    void model;
  }, { perModel: 2, accountConcurrency: 2 }, dashboard);

  try {
    const genA = handler(new Request(origin + "/v1/chat/completions", {
      method: "POST",
      body: JSON.stringify({ model: "minimaxai/minimax-m3.1-flash", messages: [{ role: "user", content: "Chat A" }] }),
    }));
    await Bun.sleep(10);
    const stateA = await (await handler(new Request(origin + "/dashboard/state"))).json();
    const chatAId = stateA.accounts[0].active_chat_id as string;

    const streamA = await handler(new Request(origin + "/dashboard/chats/" + chatAId + "/stream"));

    // Inicia o chat B no mesmo perfil enquanto o cliente ainda está conectado ao chat A.
    const genB = handler(new Request(origin + "/v1/chat/completions", {
      method: "POST",
      body: JSON.stringify({ model: "z-ai/glm-5.3-flash", messages: [{ role: "user", content: "Chat B" }] }),
    }));
    await Bun.sleep(10);
    const stateB = await (await handler(new Request(origin + "/dashboard/state"))).json();
    expect(stateB.accounts[0].active_chat_id).not.toBe(chatAId);
    expect(stateB.accounts[0].active_models).toEqual(["minimaxai/minimax-m3.1-flash", "z-ai/glm-5.3-flash"]);

    holdChatA.resolve();
    expect((await genA).status).toBe(200);

    const wireA = await streamA.text();
    expect(wireA).toContain("parte-A2");
    expect(wireA).not.toContain("segredo-do-chat-B");
    const eventsA = parseSseEvents(wireA);
    expect(eventsA.at(-1)?.event).toBe("done");
    expect(eventsA.at(-1)?.data.snapshot.id).toBe(chatAId);

    holdChatB.resolve();
    expect((await genB).status).toBe(200);
  } finally {
    holdChatA.resolve();
    holdChatB.resolve();
    state.close();
  }
});

test("emite evento reset ao trocar de perfil durante geração e devolve 404 para chat inexistente", async () => {
  const { dashboard, state } = makeDashboard();
  const hold = Promise.withResolvers<void>();
  const api: NvidiaApiSource = {
    kind: "nvidia-api",
    account: "NVIDIA_API_KEY",
    models: ["moonshotai/kimi-k3.1-pro"],
    async *predict() {
      yield { kind: "meta", status: 200, headers: { "content-type": "text/event-stream" } } as Step;
      await hold.promise;
      yield { kind: "event", event: { choices: [{ index: 0, finish_reason: "stop", delta: { content: "via-api" } }] } } as Step;
    },
  };
  const handler = createHandler(
    [{ account: "pg1", launch: async () => ({} as BrowserContext) }, api],
    async function* () {
      throw new Error("waitFor: Timeout 30000ms exceeded.");
    },
    { concurrency: 2 },
    dashboard,
  );

  try {
    const pending = handler(new Request(origin + "/v1/chat/completions", {
      method: "POST",
      body: JSON.stringify({ model: "moonshotai/kimi-k3.1-pro", messages: [{ role: "user", content: "Oi" }] }),
    }));
    await Bun.sleep(15);

    const stateSnap = await (await handler(new Request(origin + "/dashboard/state"))).json();
    const apiEntry = stateSnap.accounts.find((a: any) => a.id === "NVIDIA_API_KEY");
    expect(apiEntry.current_model).toBe("moonshotai/kimi-k3.1-pro");
    const chatId = apiEntry.active_chat_id as string;

    const streamRes = await handler(new Request(origin + "/dashboard/chats/" + chatId + "/stream"));
    hold.resolve();
    expect((await pending).status).toBe(200);

    const events = parseSseEvents(await streamRes.text());
    expect(events.at(-1)?.data.snapshot.account).toBe("NVIDIA_API_KEY");
    expect(events.at(-1)?.data.snapshot.assistant.content).toBe("via-api");

    const missingJson = await handler(new Request(origin + "/dashboard/chats/chat_inexistente"));
    expect(missingJson.status).toBe(404);
    const missingStream = await handler(new Request(origin + "/dashboard/chats/chat_inexistente/stream"));
    expect(missingStream.status).toBe(404);

    // Poda respeita o teto de concluídos.
    const store = createLiveChatStore({ maxCompleted: 2 });
    const ids: string[] = [];
    for (let i = 0; i < 4; i++) {
      const id = store.start({ account: "a", transport: "playground", model: "moonshotai/kimi-k3.1-pro", messages: [] });
      ids.push(id);
      store.finish(id, "completed");
    }
    expect(store.get(ids[0])).toBeUndefined();
    expect(store.get(ids[1])).toBeUndefined();
    expect(store.get(ids[2])).toBeDefined();
    expect(store.get(ids[3])).toBeDefined();
  } finally {
    hold.resolve();
    state.close();
  }
});
