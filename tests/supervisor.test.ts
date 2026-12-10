import { expect, test } from "bun:test";
import { mkdtemp, rm, writeFile } from "node:fs/promises";
import { join, resolve } from "node:path";
import { createSupervisor, spawnBunCoreProcess, validateCoreModules, type CoreProcess } from "../backend/supervisor";

function startMockCore(
  tag: string,
  expectedToken: string,
  options: { holdStream?: Promise<void>; onStop?: () => void } = {},
) {
  let stopCalls = 0;
  let resolveExit!: (code: number | null) => void;
  const exited = new Promise<number | null>(resolve => { resolveExit = resolve; });

  const server = Bun.serve({
    hostname: "127.0.0.1",
    port: 0,
    async fetch(request) {
      if (request.headers.get("x-playground-supervisor-token") !== expectedToken) {
        return new Response("forbidden", { status: 403 });
      }
      const { pathname } = new URL(request.url);
      if (pathname === "/_internal/ready") return Response.json({ ok: true, tag });
      if (pathname === "/dashboard/state") {
        return Response.json({ accounts: [], profiles: [], usage: [], mascots: [], queued: 0, cooldown_ms: 0, flights: 0, tag });
      }
      if (pathname === "/dashboard/orchestrator") {
        if (request.method === "POST") {
          const body = await request.json() as Record<string, unknown>;
          return Response.json({ ok: true, echo: body, tag });
        }
        return Response.json({ config: { strategy: "balanced" }, tag });
      }
      if (pathname === "/dashboard/vision") {
        if (request.method === "POST") {
          const body = await request.json() as Record<string, unknown>;
          return Response.json({ ok: true, echo: body, tag });
        }
        return Response.json({ config: { strategy: "fastest" }, tag });
      }
      if (pathname === "/dashboard/vision/stream") {
        return new Response("event: snapshot\ndata: {\"config\":{\"strategy\":\"fastest\"}}\n\n", {
          headers: { "content-type": "text/event-stream" },
        });
      }
      if (pathname === "/dashboard/chats/chat_1") {
        return Response.json({ id: "chat_1", status: "completed", tag });
      }
      if (pathname === "/dashboard/chats/chat_1/stream") {
        return new Response("event: snapshot\ndata: {\"id\":\"chat_1\"}\n\n", {
          headers: { "content-type": "text/event-stream" },
        });
      }
      if (pathname === "/v1/chat/completions") {
        const body = await request.json() as { stream?: boolean };
        if (body.stream) {
          const enc = new TextEncoder();
          return new Response(new ReadableStream({
            async start(controller) {
              controller.enqueue(enc.encode(`data: ${JSON.stringify({ tag, part: "start" })}\n\n`));
              if (options.holdStream) await options.holdStream;
              controller.enqueue(enc.encode(`data: ${JSON.stringify({ tag, part: "end" })}\n\n`));
              controller.enqueue(enc.encode("data: [DONE]\n\n"));
              controller.close();
            },
          }), { headers: { "content-type": "text/event-stream" } });
        }
        return Response.json({ tag, ok: true });
      }
      return new Response("not found", { status: 404 });
    },
  });

  const core: CoreProcess = {
    url: server.url.origin,
    exited,
    async stop() {
      stopCalls++;
      options.onStop?.();
      await server.stop(true);
      resolveExit(0);
    },
  };
  return { core, get stopCalls() { return stopCalls; } };
}

test("supervisor devolve SSE quando o núcleo está indisponível para um pedido streaming", async () => {
  const supervisor = createSupervisor({
    dashboardDir: "/tmp",
    buildDashboard: async () => {},
    spawnCore: async () => { throw new Error("núcleo indisponível"); },
  });
  await supervisor.close();
  const response = await supervisor.handler(new Request("http://localhost/v1/chat/completions", {
    method: "POST",
    body: JSON.stringify({ stream: true }),
  }));
  expect(response.status).toBe(200);
  expect(response.headers.get("content-type")).toBe("text/event-stream");
  expect(await response.text()).toEndWith("data: [DONE]\n\n");
});

test("drena streams em andamento, segura novas requisições sem rejeitar e entrega tudo no novo core", async () => {
  const dashDir = await mkdtemp("/tmp/playground-sup-dash-");
  await writeFile(join(dashDir, "index.html"), "<!doctype html><html><body>v1</body></html>");
  const holdV1 = Promise.withResolvers<void>();
  let v1StopBeforeRelease = false;
  let released = false;
  let coreV1: ReturnType<typeof startMockCore> | undefined;
  let gen = 0;

  const supervisor = createSupervisor({
    dashboardDir: dashDir,
    buildDashboard: async () => {
      await writeFile(join(dashDir, "index.html"), "<!doctype html><html><body>v2</body></html>");
    },
    spawnCore: async ({ token }) => {
      gen++;
      if (gen === 1) {
        coreV1 = startMockCore("v1", token, {
          holdStream: holdV1.promise,
          onStop: () => { if (!released) v1StopBeforeRelease = true; },
        });
        return coreV1.core;
      }
      return startMockCore("v2", token).core;
    },
  });

  const front = Bun.serve({
    hostname: "127.0.0.1",
    port: 0,
    fetch(request, server) {
      server.timeout(request, 0);
      return supervisor.handler(request);
    },
  });

  try {
    await supervisor.start(front.url.origin);

    // 1. Inicia stream SSE longo no core v1 e lê o primeiro chunk.
    const r1 = await fetch(front.url.href + "v1/chat/completions", {
      method: "POST",
      body: JSON.stringify({ stream: true }),
    });
    expect(r1.status).toBe(200);
    const reader = r1.body!.getReader();
    const decoder = new TextDecoder();
    const firstChunk = await reader.read();
    expect(decoder.decode(firstChunk.value)).toContain('"tag":"v1"');

    // 2. Dispara reinício completo sem bloquear.
    const restartRes = await fetch(front.url.href + "dashboard/restart", {
      method: "POST",
      headers: { origin: front.url.origin, "content-type": "application/json" },
      body: JSON.stringify({ scope: "all" }),
    });
    expect(restartRes.status).toBe(202);
    await Bun.sleep(20);
    const drainingState = await (await fetch(front.url.href + "dashboard/state")).json();
    expect(drainingState.system.restart.status).toBe("draining");
    expect(drainingState.system.restart.in_flight_old).toBe(1);

    // 3. Novas requisições durante o dreno ficam seguradas na memória (sem 503).
    const r2Promise = fetch(front.url.href + "v1/chat/completions", {
      method: "POST",
      body: JSON.stringify({ stream: false }),
    });
    const r3Promise = fetch(front.url.href + "v1/chat/completions", {
      method: "POST",
      body: JSON.stringify({ stream: true }),
    });
    await Bun.sleep(20);
    const heldState = await (await fetch(front.url.href + "dashboard/state")).json();
    expect(heldState.system.restart.held_requests).toBe(2);

    // 4. Conclui o stream antigo -> core v1 desliga só depois -> v2 assume -> r2 e r3 completam no v2.
    released = true;
    holdV1.resolve();
    let tail = "";
    for (;;) {
      const next = await reader.read();
      if (next.done) break;
      tail += decoder.decode(next.value, { stream: true });
    }
    expect(tail).toContain('"part":"end"');
    expect(tail).toContain("[DONE]");

    const [r2, r3] = await Promise.all([r2Promise, r3Promise]);
    expect(r2.status).toBe(200);
    expect(await r2.json()).toEqual({ tag: "v2", ok: true });
    expect(r3.status).toBe(200);
    expect(await r3.text()).toContain('"tag":"v2"');

    expect(v1StopBeforeRelease).toBe(false);
    expect(coreV1!.stopCalls).toBe(1);

    const html = await (await fetch(front.url.href)).text();
    expect(html).toContain("v2");
    const finalState = await (await fetch(front.url.href + "dashboard/state")).json();
    expect(finalState.system.restart).toMatchObject({ status: "idle", generation: 2, held_requests: 0, in_flight_old: 0 });
  } finally {
    holdV1.resolve();
    await supervisor.close();
    await front.stop(true);
    await rm(dashDir, { recursive: true, force: true });
  }
});

test("validação prévia falhando mantém o core antigo rodando sem interrupções", async () => {
  const dashDir = await mkdtemp("/tmp/playground-sup-fail-");
  await writeFile(join(dashDir, "index.html"), "<!doctype html><html></html>");
  let coreV1: ReturnType<typeof startMockCore> | undefined;

  const supervisor = createSupervisor({
    dashboardDir: dashDir,
    buildDashboard: async () => {},
    validateCore: async () => { throw new Error("Erro de sintaxe simulado"); },
    spawnCore: async ({ token }) => {
      coreV1 = startMockCore("v1", token);
      return coreV1.core;
    },
  });
  const front = Bun.serve({ hostname: "127.0.0.1", port: 0, fetch: supervisor.handler });

  try {
    await supervisor.start(front.url.origin);
    const res = await fetch(front.url.href + "dashboard/restart", {
      method: "POST",
      headers: { origin: front.url.origin, "content-type": "application/json" },
      body: JSON.stringify({ scope: "all", wait: true }),
    });
    expect(res.status).toBe(409);
    const body = await res.json();
    expect(body.ok).toBe(false);
    expect(body.error).toContain("Erro de sintaxe simulado");
    expect(coreV1!.stopCalls).toBe(0);

    const check = await (await fetch(front.url.href + "v1/chat/completions", {
      method: "POST",
      body: JSON.stringify({ stream: false }),
    })).json();
    expect(check).toEqual({ tag: "v1", ok: true });
  } finally {
    await supervisor.close();
    await front.stop(true);
    await rm(dashDir, { recursive: true, force: true });
  }
});

test("reinicia apenas o dashboard a qualquer momento sem interromper streams ativos", async () => {
  const dashDir = await mkdtemp("/tmp/playground-sup-dashonly-");
  await writeFile(join(dashDir, "index.html"), "<!doctype html><html><body>dash-1</body></html>");
  const holdStream = Promise.withResolvers<void>();
  let builds = 0;
  let coreV1: ReturnType<typeof startMockCore> | undefined;

  const supervisor = createSupervisor({
    dashboardDir: dashDir,
    buildDashboard: async () => {
      builds++;
      await writeFile(join(dashDir, "index.html"), "<!doctype html><html><body>dash-2</body></html>");
    },
    spawnCore: async ({ token }) => {
      coreV1 = startMockCore("v1", token, { holdStream: holdStream.promise });
      return coreV1.core;
    },
  });
  const front = Bun.serve({ hostname: "127.0.0.1", port: 0, fetch: supervisor.handler });

  try {
    await supervisor.start(front.url.origin);
    const beforeState = await (await fetch(front.url.href + "dashboard/state")).json();

    const streamRes = await fetch(front.url.href + "v1/chat/completions", {
      method: "POST",
      body: JSON.stringify({ stream: true }),
    });
    const reader = streamRes.body!.getReader();
    await reader.read();

    const dashRes = await fetch(front.url.href + "dashboard/restart", {
      method: "POST",
      headers: { origin: front.url.origin, "content-type": "application/json" },
      body: JSON.stringify({ scope: "dashboard" }),
    });
    expect(dashRes.status).toBe(200);
    const dashBody = await dashRes.json();
    expect(dashBody.ok).toBe(true);
    expect(dashBody.dashboard_version).not.toBe(beforeState.system.restart.dashboard_version);
    expect(builds).toBe(1);
    expect(coreV1!.stopCalls).toBe(0);
    expect(await (await fetch(front.url.href)).text()).toContain("dash-2");

    holdStream.resolve();
    let tail = "";
    for (;;) {
      const next = await reader.read();
      if (next.done) break;
      tail += new TextDecoder().decode(next.value, { stream: true });
    }
    expect(tail).toContain('"part":"end"');
  } finally {
    holdStream.resolve();
    await supervisor.close();
    await front.stop(true);
    await rm(dashDir, { recursive: true, force: true });
  }
});

test("cliente abortando enquanto aguarda na fila libera a vaga sem afetar os demais", async () => {
  const dashDir = await mkdtemp("/tmp/playground-sup-abort-");
  await writeFile(join(dashDir, "index.html"), "<!doctype html><html></html>");
  const holdV1 = Promise.withResolvers<void>();
  let gen = 0;

  const supervisor = createSupervisor({
    dashboardDir: dashDir,
    buildDashboard: async () => {},
    spawnCore: async ({ token }) => {
      gen++;
      return startMockCore("v" + gen, token, gen === 1 ? { holdStream: holdV1.promise } : {}).core;
    },
  });
  const front = Bun.serve({ hostname: "127.0.0.1", port: 0, fetch: supervisor.handler });

  try {
    await supervisor.start(front.url.origin);
    const activeReq = await fetch(front.url.href + "v1/chat/completions", {
      method: "POST",
      body: JSON.stringify({ stream: true }),
    });
    const reader = activeReq.body!.getReader();
    await reader.read();

    void fetch(front.url.href + "dashboard/restart", {
      method: "POST",
      headers: { origin: front.url.origin, "content-type": "application/json" },
      body: JSON.stringify({ scope: "all" }),
    });
    await Bun.sleep(20);

    const abortController = new AbortController();
    const abortedReq = fetch(front.url.href + "v1/chat/completions", {
      method: "POST",
      body: JSON.stringify({ stream: false }),
      signal: abortController.signal,
    }).catch(err => err);
    await Bun.sleep(20);
    expect(supervisor.status().held_requests).toBe(1);

    abortController.abort();
    await abortedReq;
    await Bun.sleep(10);
    expect(supervisor.status().held_requests).toBe(0);

    holdV1.resolve();
    await reader.cancel();
    while (supervisor.status().status !== "idle") await Bun.sleep(15);

    const next = await (await fetch(front.url.href + "v1/chat/completions", {
      method: "POST",
      body: JSON.stringify({ stream: false }),
    })).json();
    expect(next).toEqual({ tag: "v2", ok: true });
  } finally {
    holdV1.resolve();
    await supervisor.close();
    await front.stop(true);
    await rm(dashDir, { recursive: true, force: true });
  }
});

test("spawnBunCoreProcess encerra o processo antigo por completo antes de subir o novo", async () => {
  const workDir = await mkdtemp("/tmp/playground-sup-proc-");
  const coreScript = join(workDir, "core.ts");
  await writeFile(join(workDir, "index.html"), "<!doctype html><html></html>");
  await writeFile(coreScript, `
const token = process.env.PLAYGROUND_SUPERVISOR_TOKEN || "";
const server = Bun.serve({
  hostname: "127.0.0.1",
  port: 0,
  fetch(request) {
    if (request.headers.get("x-playground-supervisor-token") !== token) return new Response("forbidden", { status: 403 });
    const { pathname } = new URL(request.url);
    if (pathname === "/_internal/ready") return Response.json({ ok: true, pid: process.pid });
    if (pathname === "/dashboard/state") return Response.json({ accounts: [], profiles: [], usage: [], mascots: [], queued: 0, cooldown_ms: 0, flights: 0 });
    return Response.json({ pid: process.pid });
  },
});
process.stdout.write("PLAYGROUND_CORE_READY:" + JSON.stringify({ port: server.port }) + "\\n");
process.on("SIGTERM", () => { void server.stop(true); process.exit(0); });
`);

  const supervisor = createSupervisor({
    dashboardDir: workDir,
    buildDashboard: async () => {},
    spawnCore: ({ token, publicOrigin }) => spawnBunCoreProcess({
      scriptPath: coreScript,
      args: [],
      cwd: workDir,
      env: { PLAYGROUND_SUPERVISOR_TOKEN: token, PLAYGROUND_SUPERVISOR_PUBLIC_ORIGIN: publicOrigin },
    }),
  });
  const front = Bun.serve({ hostname: "127.0.0.1", port: 0, fetch: supervisor.handler });

  try {
    await supervisor.start(front.url.origin);
    const first = await (await fetch(front.url.href + "v1/chat/completions")).json();
    expect(typeof first.pid).toBe("number");

    const restart = await (await fetch(front.url.href + "dashboard/restart", {
      method: "POST",
      headers: { origin: front.url.origin, "content-type": "application/json" },
      body: JSON.stringify({ scope: "all", wait: true }),
    })).json();
    expect(restart.ok).toBe(true);

    // Garante que o processo antigo morreu completamente sem deixar resíduo.
    expect(() => process.kill(first.pid, 0)).toThrow();

    const second = await (await fetch(front.url.href + "v1/chat/completions")).json();
    expect(typeof second.pid).toBe("number");
    expect(second.pid).not.toBe(first.pid);
  } finally {
    await supervisor.close();
    await front.stop(true);
    await rm(workDir, { recursive: true, force: true });
  }
}, 20_000);

test("encaminha GET e POST de /dashboard/orchestrator pelo supervisor", async () => {
  const dashDir = await mkdtemp("/tmp/playground-sup-orch-");
  await writeFile(join(dashDir, "index.html"), "<!doctype html><html></html>");
  const supervisor = createSupervisor({
    dashboardDir: dashDir,
    buildDashboard: async () => {},
    spawnCore: async ({ token }) => startMockCore("orch", token).core,
  });
  const front = Bun.serve({ hostname: "127.0.0.1", port: 0, fetch: supervisor.handler });
  try {
    await supervisor.start(front.url.origin);
    const getRes = await fetch(front.url.href + "dashboard/orchestrator");
    expect(getRes.status).toBe(200);
    expect(await getRes.json()).toEqual({ config: { strategy: "balanced" }, tag: "orch" });

    const postRes = await fetch(front.url.href + "dashboard/orchestrator", {
      method: "POST",
      headers: { origin: front.url.origin, "content-type": "application/json" },
      body: JSON.stringify({ action: "configure", config: { strategy: "fastest" } }),
    });
    expect(postRes.status).toBe(200);
    expect(await postRes.json()).toEqual({
      ok: true,
      echo: { action: "configure", config: { strategy: "fastest" } },
      tag: "orch",
    });

    const crossRes = await fetch(front.url.href + "dashboard/orchestrator", {
      method: "POST",
      headers: { origin: "https://outro.example", "content-type": "application/json" },
      body: JSON.stringify({ action: "reset_metrics" }),
    });
    expect(crossRes.status).toBe(403);

    const chatJson = await fetch(front.url.href + "dashboard/chats/chat_1");
    expect(chatJson.status).toBe(200);
    expect(await chatJson.json()).toEqual({ id: "chat_1", status: "completed", tag: "orch" });

    const chatStream = await fetch(front.url.href + "dashboard/chats/chat_1/stream");
    expect(chatStream.status).toBe(200);
    expect(await chatStream.text()).toContain("event: snapshot");

    const visionGet = await fetch(front.url.href + "dashboard/vision");
    expect(visionGet.status).toBe(200);
    expect(await visionGet.json()).toEqual({ config: { strategy: "fastest" }, tag: "orch" });

    const visionPost = await fetch(front.url.href + "dashboard/vision", {
      method: "POST",
      headers: { origin: front.url.origin, "content-type": "application/json" },
      body: JSON.stringify({ action: "configure", config: { strategy: "round_robin" } }),
    });
    expect(visionPost.status).toBe(200);
    expect(await visionPost.json()).toEqual({
      ok: true,
      echo: { action: "configure", config: { strategy: "round_robin" } },
      tag: "orch",
    });

    const visionStream = await fetch(front.url.href + "dashboard/vision/stream");
    expect(visionStream.status).toBe(200);
    expect(await visionStream.text()).toContain("event: snapshot");
  } finally {
    await supervisor.close();
    await front.stop(true);
    await rm(dashDir, { recursive: true, force: true });
  }
});

test("validateCoreModules importa os módulos principais em src/ sem erro", async () => {
  await expect(validateCoreModules(resolve(import.meta.dir, ".."))).resolves.toBeUndefined();
});
