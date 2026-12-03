import { expect, test } from "bun:test";
import type { BrowserContext } from "playwright";
import { defaultModel } from "./cli";
import { openDashboardState } from "./dashboard-state";
import { createHandler, type Dashboard } from "./http";

test("administra o rodízio local e registra apenas o uso informado", async () => {
  const profiles = new Set<string>();
  const state = openDashboardState(":memory:");
  const context = { on() {}, async close() {} } as unknown as BrowserContext;
  const dashboard: Dashboard = {
    directory: "",
    state,
    list: async () => [...profiles],
    source: id => ({ account: id, launch: async () => context }),
    async perform(action, id, name) {
      if (action === "validate") return { authenticated: profiles.has(id) };
      if (action === "add") profiles.add(id);
      if (action === "rename" || action === "remove") profiles.delete(id);
      if (action === "rename") profiles.add(name);
      return {};
    },
  };
  const generate = Promise.withResolvers<void>();
  const handler = createHandler([], async function* () {
    await generate.promise;
    yield { kind: "meta", status: 200, headers: {} };
    yield { kind: "event", event: {
      choices: [{ finish_reason: "stop", delta: { content: "ok" } }],
      usage: { prompt_tokens: 20, completion_tokens: 4 },
    } };
  }, {}, dashboard);
  const origin = "http://localhost";
  const act = (payload: object, source = origin) => handler(new Request(origin + "/dashboard/accounts", {
    method: "POST",
    headers: { "content-type": "application/json", origin: source },
    body: JSON.stringify(payload),
  }));
  const status = async () => (await handler(new Request(origin + "/dashboard/state"))).json();
  try {
    expect((await act({ action: "add", id: "teste" }, "https://outro.example")).status).toBe(403);
    expect((await act({ action: "add", id: "teste" })).status).toBe(200);
    expect(await (await act({ action: "validate", id: "teste" })).json()).toEqual({ authenticated: true });
    const generation = handler(new Request(origin + "/v1/chat/completions", {
      method: "POST",
      body: JSON.stringify({ model: defaultModel, messages: [{ role: "user", content: "Oi" }] }),
    }));
    try {
      await Bun.sleep(0);
      expect((await act({ action: "remove", id: "teste" })).status).toBe(409);
    } finally {
      generate.resolve();
    }
    expect((await generation).status).toBe(200);
    expect((await act({ action: "mascot", id: "teste", name: "Nori", shape: "cat", color: "mint" })).status).toBe(200);
    expect((await act({ action: "rename", id: "teste", name: "novo" })).status).toBe(200);
    const snapshot = await status();
    expect(snapshot.usage).toMatchObject([{ account: "novo", model: defaultModel, calls: 1, tokens: 24, measured: 1 }]);
    expect(snapshot.accounts).toMatchObject([{ id: "novo", in_flight: 0, available: true }]);
    expect(snapshot.mascots).toMatchObject([{ id: "novo", name: "Nori", shape: "cat" }]);
    expect((await act({ action: "remove", id: "novo" })).status).toBe(200);
    expect(await status()).toMatchObject({ profiles: [], accounts: [], mascots: [] });
    const logsRequest = await handler(new Request(origin + "/dashboard/logs"));
    expect(logsRequest.headers.get("cache-control")).toBe("no-store");
    const { logs } = await logsRequest.json();
    expect(logs).toContainEqual(expect.objectContaining({
      account: "teste", model: defaultModel, message: expect.stringContaining("Geração concluída"),
    }));
    expect(logs.at(-1)).toMatchObject({ account: "novo", message: "Perfil removido" });
  } finally {
    state.close();
  }
});
