import { expect, test } from "bun:test";
import type { BrowserContext } from "playwright";
import { defaultModel } from "../backend/cli";
import { openDashboardState } from "../backend/dashboard-state";
import { createHandler, type Dashboard } from "../backend/http";

test("administra o rodízio local e registra apenas o uso informado", async () => {
  const profiles = new Set<string>();
  const state = openDashboardState(":memory:");
  const context = { on() {}, async close() {} } as unknown as BrowserContext;
  const dashboard: Dashboard = {
    directory: "",
    configuration: [["Navegador", "Chromium sem janela"]],
    browserSettings: { deviceMask: true },
    state,
    list: async () => [...profiles],
    identity: async id => ({ email: `${id}@example.com`, source: "cookie", updatedAt: new Date().toISOString() }),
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
  }, {
    keySources: async () => ({
      names: new Set(["NVIDIA_API_KEY_2"]),
      sources: [{
        kind: "nvidia-api", account: "NVIDIA_API_KEY_2", models: [defaultModel],
        fingerprint: "identificador-interno", async *predict() {},
      }],
    }),
  }, dashboard);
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
    expect(snapshot.configuration).toContainEqual(["Navegador", "Chromium sem janela"]);
    expect(snapshot.browserEngine).toBe("chromium");
    expect(snapshot.configuration).toContainEqual(["Contas do Playground", "novo"]);
    expect(snapshot.identities).toMatchObject({ novo: { email: "novo@example.com", source: "cookie" } });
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
    expect((await act({ action: "sync" })).status).toBe(200);
    const synced = await status();
    expect(synced.configuration).toContainEqual(["Chaves da API NVIDIA", "NVIDIA_API_KEY_2"]);
    expect(JSON.stringify(synced)).not.toContain("identificador-interno");

    const resGet = await handler(new Request(origin + "/dashboard/resources"));
    expect(resGet.status).toBe(200);
    expect(resGet.headers.get("cache-control")).toBe("no-store");
    const resData = await resGet.json();
    expect(resData.host.cores).toBeGreaterThanOrEqual(1);
    expect(resData.summary.process_count).toBeGreaterThanOrEqual(1);
    expect(Array.isArray(resData.components)).toBe(true);
    expect(Array.isArray(resData.processes)).toBe(true);
    expect(Array.isArray(resData.history)).toBe(true);

    const resCross = await handler(new Request(origin + "/dashboard/resources", {
      method: "POST",
      headers: { "content-type": "application/json", origin: "https://outro.example" },
      body: JSON.stringify({ action: "reset_peaks" }),
    }));
    expect(resCross.status).toBe(403);

    const resReset = await handler(new Request(origin + "/dashboard/resources", {
      method: "POST",
      headers: { "content-type": "application/json", origin },
      body: JSON.stringify({ action: "reset_peaks" }),
    }));
    expect(resReset.status).toBe(200);
    expect((await resReset.json()).ok).toBe(true);
  } finally {
    state.close();
  }
});
