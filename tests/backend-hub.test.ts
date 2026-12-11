import { expect, test } from "bun:test";
import { mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import type { BrowserContext } from "playwright";
import { createBackendHub, type BackendWsData } from "../backend/backend-hub";
import { openDashboardState } from "../backend/dashboard-state";
import { createHandler, createProxy, type Dashboard, type Step } from "../backend/http";
import { createSupervisor, type CoreProcess } from "../backend/supervisor";
import { SseFrameParser } from "../tui/src/backend-client";

function makeDashboard(dbPath = ":memory:"): { dashboard: Dashboard; state: ReturnType<typeof openDashboardState> } {
  const state = openDashboardState(dbPath);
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

function startFakeRustHost() {
  const hostToken = "test-rust-host-secret";
  const terminalInputs: Array<{ id: string; data: string }> = [];
  const terminalResizes: Array<{ id: string; cols: number; rows: number }> = [];
  let terminalSeq = 1;
  const terminalChunks = [
    { seq: 1, stream: "stdout", data: "hello from rust pty\r\n" },
  ];
  const eventSubscribers = new Set<(line: string) => void>();

  const server = Bun.serve({
    hostname: "127.0.0.1",
    port: 0,
    fetch(req) {
      const url = new URL(req.url);
      // Simula guard_local_request do novidia-host: rejeita qualquer Origin!
      if (req.headers.has("origin")) {
        return Response.json({ error: { code: "forbidden_origin" } }, { status: 403 });
      }
      if (url.pathname === "/health") {
        return Response.json({ status: "ok", version: "0.1.0" });
      }
      if (req.headers.get("x-novidia-host-token") !== hostToken) {
        return Response.json({ error: { code: "unauthorized" } }, { status: 401 });
      }
      if (url.pathname === "/host/identity") {
        return Response.json({ instanceId: "fake-rust-1", protocolVersion: 1 });
      }
      if (url.pathname === "/sessions" && req.method === "GET") {
        return Response.json({ sessions: [{ id: "sess-1", title: "Demo", status: "idle" }] });
      }
      if (url.pathname === "/sessions/sess-1/events") {
        const enc = new TextEncoder();
        const stream = new ReadableStream<Uint8Array>({
          start(controller) {
            controller.enqueue(enc.encode('id: 1\nevent: assistant.delta\ndata: {"id":1,"type":"assistant.delta","data":{"text":"olá"}}\n\n'));
            controller.enqueue(enc.encode('id: 2\nevent: session.idle\ndata: {"id":2,"type":"session.idle","data":{}}\n\n'));
            controller.close();
          },
        });
        return new Response(stream, {
          headers: { "content-type": "text/event-stream", "cache-control": "no-store" },
        });
      }
      if (url.pathname === "/events") {
        const enc = new TextEncoder();
        let listener: ((line: string) => void) | undefined;
        let closed = false;
        const stream = new ReadableStream<Uint8Array>({
          start(controller) {
            listener = chunk => {
              if (closed) return;
              try { controller.enqueue(enc.encode(chunk)); } catch { closed = true; }
            };
            eventSubscribers.add(listener);
            controller.enqueue(enc.encode(": connected\n\n"));
            req.signal.addEventListener("abort", () => {
              closed = true;
              if (listener) eventSubscribers.delete(listener);
              try { controller.close(); } catch {}
            }, { once: true });
          },
          cancel() {
            closed = true;
            if (listener) eventSubscribers.delete(listener);
          },
        });
        return new Response(stream, {
          headers: { "content-type": "text/event-stream", "cache-control": "no-store" },
        });
      }
      if (url.pathname === "/terminals/term-1/output") {
        const since = Number(url.searchParams.get("since") ?? "0");
        const filtered = terminalChunks.filter(chunk => chunk.seq > since);
        return Response.json({
          seq: terminalSeq,
          chunks: filtered,
          screen: terminalChunks.map(c => c.data).join(""),
          status: "running",
        });
      }
      if (url.pathname === "/terminals/term-1/input" && req.method === "POST") {
        return req.json().then((body: any) => {
          terminalInputs.push({ id: "term-1", data: String(body?.data ?? "") });
          terminalSeq++;
          terminalChunks.push({ seq: terminalSeq, stream: "stdout", data: "echo:" + String(body?.data ?? "") });
          return Response.json({ ok: true, seq: terminalSeq });
        });
      }
      if (url.pathname === "/terminals/term-1/resize" && req.method === "POST") {
        return req.json().then((body: any) => {
          terminalResizes.push({ id: "term-1", cols: Number(body?.cols), rows: Number(body?.rows) });
          return Response.json({ ok: true });
        });
      }
      return Response.json({ error: { code: "not_found" } }, { status: 404 });
    },
  });

  const pushHostEvent = (id: number, type: string, data: unknown, sessionId?: string) => {
    const frame = `id: ${id}\nevent: ${type}\ndata: ${JSON.stringify({ id, type, data, sessionId })}\n\n`;
    for (const listener of [...eventSubscribers]) listener(frame);
  };

  return {
    url: server.url.origin,
    token: hostToken,
    terminalInputs,
    terminalResizes,
    pushHostEvent,
    stop: () => server.stop(true),
  };
}

test("gerencia projetos em SQLite, escreve/remove backend.json e faz proxy transparente para o host Rust", async () => {
  const tmpHome = await mkdtemp(join(tmpdir(), "novidia-hub-test-"));
  const fakeHost = startFakeRustHost();
  const { dashboard, state } = makeDashboard(join(tmpHome, "dashboard.sqlite"));
  const backendFile = join(tmpHome, "backend.json");

  const hub = createBackendHub({
    state,
    novidiaHome: tmpHome,
    backendFilePath: backendFile,
    hostUrl: fakeHost.url,
    hostToken: fakeHost.token,
    autoSpawnHost: false,
    snapshotIntervalMs: 5_000,
    getSnapshots: async () => ({
      state: { queued: 0 },
      resources: { summary: { process_count: 1 } },
      telemetry: { totals: { events: 0 } },
      orchestrator: { summary: { leader: null } },
      logs: { logs: [] },
    }),
  });

  const handler = createHandler({} as BrowserContext, async function* () {
    yield { kind: "meta", status: 200, headers: {} } as Step;
  }, { backendHub: hub }, dashboard);

  try {
    await hub.start({ url: "http://127.0.0.1:8788", pid: process.pid });
    const written = JSON.parse(await readFile(backendFile, "utf8"));
    expect(written).toMatchObject({
      url: "http://127.0.0.1:8788",
      pid: process.pid,
      host_url: fakeHost.url,
      host_connected: true,
    });

    const infoRes = await handler(new Request("http://127.0.0.1:8788/api/backend/info"));
    expect(infoRes.status).toBe(200);
    expect(await infoRes.json()).toMatchObject({
      url: "http://127.0.0.1:8788",
      host_url: fakeHost.url,
      host_connected: true,
    });

    // CSRF: bloqueia Origin diferente em mutação, mas permite sem Origin (Desktop/CLI) e com mesmo Origin
    const evilProject = await handler(new Request("http://127.0.0.1:8788/api/projects", {
      method: "POST",
      headers: { origin: "https://evil.example", "content-type": "application/json" },
      body: JSON.stringify({ path: tmpHome, name: "Mal" }),
    }));
    expect(evilProject.status).toBe(403);

    const createProject = await handler(new Request("http://127.0.0.1:8788/api/projects", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ path: tmpHome, name: "Projeto Demo" }),
    }));
    expect(createProject.status).toBe(201);
    const createdJson = await createProject.json();
    expect(createdJson.project.name).toBe("Projeto Demo");
    const projectId = createdJson.project.id;

    const listProjects = await (await handler(new Request("http://127.0.0.1:8788/api/projects"))).json();
    expect(listProjects.projects).toHaveLength(1);

    const touchRes = await handler(new Request(`http://127.0.0.1:8788/api/projects/${projectId}/touch`, {
      method: "POST",
      headers: { origin: "http://127.0.0.1:8788" },
    }));
    expect(touchRes.status).toBe(200);

    // Reverse proxy para Rust host: remove Origin do browser, injeta token e faz passthrough de SSE
    const sessionsRes = await handler(new Request("http://127.0.0.1:8788/api/sessions", {
      headers: { origin: "http://127.0.0.1:8788" },
    }));
    expect(sessionsRes.status).toBe(200);
    expect(await sessionsRes.json()).toEqual({
      sessions: [{ id: "sess-1", title: "Demo", status: "idle" }],
    });

    const sseRes = await handler(new Request("http://127.0.0.1:8788/api/sessions/sess-1/events"));
    expect(sseRes.status).toBe(200);
    const sseText = await sseRes.text();
    expect(sseText).toContain("event: assistant.delta");
    expect(sseText).toContain("event: session.idle");

    // `/api/health` deve encaminhar ao `/health` do host: o supervisor do app
    // nativo sonda esse caminho quando anexado ao backend unificado.
    const healthRes = await handler(new Request("http://127.0.0.1:8788/api/health"));
    expect(healthRes.status).toBe(200);
    expect(await healthRes.json()).toEqual({ status: "ok", version: "0.1.0" });

    // Alias /api/backend/* -> /dashboard/* (sem Origin no loopback permitido para CLI/Desktop)
    const stateAlias = await handler(new Request("http://127.0.0.1:8788/api/backend/state"));
    expect(stateAlias.status).toBe(200);
    expect(await stateAlias.json()).toMatchObject({ profiles: ["default"] });

    const orchAlias = await handler(new Request("http://127.0.0.1:8788/api/backend/orchestrator", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ action: "configure", config: { strategy: "fastest" } }),
    }));
    expect(orchAlias.status).toBe(200);
    expect((await orchAlias.json()).orchestrator.config.strategy).toBe("fastest");

    const delRes = await handler(new Request(`http://127.0.0.1:8788/api/projects/${projectId}`, {
      method: "DELETE",
    }));
    expect(delRes.status).toBe(200);
    expect((await delRes.json()).projects).toEqual([]);
  } finally {
    await hub.close();
    state.close();
    fakeHost.stop();
    const existsAfterClose = await Bun.file(backendFile).exists();
    expect(existsAfterClose).toBe(false);
    await rm(tmpHome, { recursive: true, force: true });
  }
});

test("falha graciosamente quando o binário Rust não existe no disco", async () => {
  const tmpHome = await mkdtemp(join(tmpdir(), "novidia-no-bin-"));
  const hub = createBackendHub({
    novidiaHome: tmpHome,
    autoSpawnHost: true,
    hostBinaryPath: join(tmpHome, "missing-novidia-app"),
  });
  try {
    const info = await hub.start({ url: "http://127.0.0.1:8788", pid: process.pid });
    expect(info.host_connected).toBe(false);
    expect(info.host_url).toBeNull();
    const res = await hub.handleRequest(new Request("http://127.0.0.1:8788/api/sessions"));
    expect(res?.status).toBe(503);
  } finally {
    await hub.close();
    await rm(tmpHome, { recursive: true, force: true });
  }
});

test("conecta a um host descoberto depois do start e propaga os eventos da sessão", async () => {
  const tmpHome = await mkdtemp(join(tmpdir(), "novidia-late-host-"));
  const fakeHost = startFakeRustHost();
  const backendFile = join(tmpHome, "backend.json");
  const hub = createBackendHub({
    novidiaHome: tmpHome,
    backendFilePath: backendFile,
    autoSpawnHost: false,
    snapshotIntervalMs: 5_000,
  });

  try {
    const info = await hub.start({ url: "http://127.0.0.1:8788", pid: process.pid });
    expect(info.host_connected).toBe(false);

    // O host aparece depois do backend, como quando o Desktop abre em seguida.
    await writeFile(
      join(tmpHome, "host.json"),
      JSON.stringify({ url: fakeHost.url, token: fakeHost.token }),
      { mode: 0o600 },
    );

    // A primeira requisição proxiada descobre o host e deve iniciar o stream de eventos.
    const sessions = await hub.handleRequest(new Request("http://127.0.0.1:8788/api/sessions"));
    expect(sessions?.status).toBe(200);
    expect(hub.info().host_connected).toBe(true);

    const written = JSON.parse(await readFile(backendFile, "utf8"));
    expect(written).toMatchObject({ host_url: fakeHost.url, host_connected: true });

    const abortSse = new AbortController();
    const sseRes = await hub.handleRequest(new Request("http://127.0.0.1:8788/api/events", { signal: abortSse.signal }));
    expect(sseRes?.status).toBe(200);
    const reader = sseRes!.body!.getReader();
    const decoder = new TextDecoder();

    await Bun.sleep(100);
    fakeHost.pushHostEvent(42, "assistant.delta", { text: "resposta do host" }, "sess-2");

    let buffer = "";
    const deadline = Date.now() + 1_500;
    while (Date.now() < deadline) {
      const chunk = await Promise.race([
        reader.read(),
        Bun.sleep(100).then(() => ({ done: true, value: undefined })),
      ]);
      if (chunk.value) buffer += decoder.decode(chunk.value, { stream: true });
      if (buffer.includes("assistant.delta")) break;
    }
    abortSse.abort();
    expect(new SseFrameParser().feed(buffer)).toContainEqual(expect.objectContaining({
      type: "assistant.delta",
      sessionId: "sess-2",
      data: { text: "resposta do host" },
    }));

    // Host morre e outro assume: a próxima requisição proxiada redescobre e repete uma vez.
    fakeHost.stop();
    const nextHost = startFakeRustHost();
    try {
      await writeFile(
        join(tmpHome, "host.json"),
        JSON.stringify({ url: nextHost.url, token: nextHost.token }),
        { mode: 0o600 },
      );
      const retried = await hub.handleRequest(new Request("http://127.0.0.1:8788/api/sessions"));
      expect(retried?.status).toBe(200);
      expect(hub.info()).toMatchObject({ host_url: nextHost.url, host_connected: true });
    } finally {
      nextHost.stop();
    }
  } finally {
    await hub.close();
    fakeHost.stop();
    await rm(tmpHome, { recursive: true, force: true });
  }
});

test("barramento /api/events reproduz Last-Event-ID, propaga eventos do host Rust e /api/ws faz stream de terminal", async () => {
  const tmpHome = await mkdtemp(join(tmpdir(), "novidia-rt-test-"));
  const fakeHost = startFakeRustHost();
  const { dashboard, state } = makeDashboard(join(tmpHome, "dashboard.sqlite"));
  const proxy = createProxy({} as BrowserContext, async function* () {
    yield { kind: "meta", status: 200, headers: {} } as Step;
  }, {
    backendHub: {
      novidiaHome: tmpHome,
      hostUrl: fakeHost.url,
      hostToken: fakeHost.token,
      autoSpawnHost: false,
      snapshotIntervalMs: 5_000,
    },
  }, dashboard);

  const server = Bun.serve<BackendWsData>({
    hostname: "127.0.0.1",
    port: 0,
    fetch(req, srv) {
      srv.timeout(req, 0);
      return proxy.handleFetch(req, srv);
    },
    websocket: proxy.websocket,
  });

  try {
    await proxy.backendHub.start({ url: server.url.origin, pid: process.pid });
    const base = server.url.origin;

    // 1. Conecta via WebSocket /api/ws e testa terminal.subscribe + terminal.input + terminal.resize + fan-out
    const receivedWs: any[] = [];
    const ws = new WebSocket(base.replace(/^http/, "ws") + "/api/ws");
    await new Promise<void>((resolve, reject) => {
      ws.addEventListener("open", () => resolve(), { once: true });
      ws.addEventListener("error", () => reject(new Error("ws error")), { once: true });
    });
    ws.addEventListener("message", ev => {
      try { receivedWs.push(JSON.parse(String(ev.data))); } catch {}
    });

    ws.send(JSON.stringify({ type: "ping" }));
    ws.send(JSON.stringify({ type: "terminal.subscribe", terminalId: "term-1", since: 0 }));
    await Bun.sleep(120);
    expect(receivedWs.some(m => m.type === "pong")).toBe(true);
    expect(receivedWs.some(m => m.type === "terminal.output" && m.terminalId === "term-1" && String(m.screen).includes("hello from rust pty"))).toBe(true);
    expect(receivedWs.some(m => m.type === "backend.state")).toBe(true);
    expect(receivedWs.some(m => m.type === "backend.orchestrator")).toBe(true);

    ws.send(JSON.stringify({ type: "terminal.input", terminalId: "term-1", data: "ls\n" }));
    ws.send(JSON.stringify({ type: "terminal.resize", terminalId: "term-1", cols: 120, rows: 40 }));
    await Bun.sleep(150);
    expect(fakeHost.terminalInputs).toEqual([{ id: "term-1", data: "ls\n" }]);
    expect(fakeHost.terminalResizes).toEqual([{ id: "term-1", cols: 120, rows: 40 }]);
    expect(receivedWs.some(m => m.type === "terminal.ack" && m.action === "input")).toBe(true);
    expect(receivedWs.some(m => m.type === "terminal.output" && JSON.stringify(m.chunks).includes("echo:ls"))).toBe(true);

    // 2. Evento vindo do SSE /events do host Rust é propagado para /api/ws e /api/events
    const abortSse = new AbortController();
    const ssePromise = fetch(base + "/api/events", { signal: abortSse.signal });
    const sseRes = await ssePromise;
    expect(sseRes.status).toBe(200);
    const reader = sseRes.body!.getReader();
    const decoder = new TextDecoder();

    fakeHost.pushHostEvent(10, "tool.completed", { tool: "edit_file", ok: true }, "sess-1");
    await Bun.sleep(100);
    expect(receivedWs.some(m => m.type === "tool.completed" && m.sessionId === "sess-1" && m.data?.tool === "edit_file")).toBe(true);

    let sseBuffer = "";
    const deadline = Date.now() + 1_500;
    while (Date.now() < deadline) {
      const chunk = await Promise.race([
        reader.read(),
        Bun.sleep(100).then(() => ({ done: true, value: undefined })),
      ]);
      if (chunk.value) sseBuffer += decoder.decode(chunk.value, { stream: true });
      if (sseBuffer.includes("tool.completed")) break;
    }
    expect(sseBuffer).toContain("event: tool.completed");
    expect(sseBuffer).toContain('"sessionId":"sess-1"');
    abortSse.abort();

    // 3. Replay via Last-Event-ID no /api/events
    const firstEv = proxy.backendHub.publish("custom.one", { seq: 1 });
    proxy.backendHub.publish("custom.two", { seq: 2 });
    const replayAbort = new AbortController();
    const replayRes = await fetch(base + "/api/events", {
      headers: { "last-event-id": String(firstEv.id - 1) },
      signal: replayAbort.signal,
    });
    const replayReader = replayRes.body!.getReader();
    let replayText = "";
    for (let i = 0; i < 6; i++) {
      const part = await Promise.race([
        replayReader.read(),
        Bun.sleep(60).then(() => ({ done: true, value: undefined })),
      ]);
      if (part.value) replayText += decoder.decode(part.value, { stream: true });
      if (replayText.includes("custom.two")) break;
    }
    replayAbort.abort();
    expect(replayText).toContain("event: custom.one");
    expect(replayText).toContain("event: custom.two");

    ws.close();
  } finally {
    await proxy.close();
    state.close();
    await server.stop(true);
    fakeHost.stop();
    await rm(tmpHome, { recursive: true, force: true });
  }
});

test("supervisor encaminha WebSocket /api/ws e rotas /api/* para o core", async () => {
  const dashDir = await mkdtemp(join(tmpdir(), "novidia-sup-ws-"));
  const coreServer = Bun.serve<{ upstream?: boolean }>({
    hostname: "127.0.0.1",
    port: 0,
    fetch(req, srv) {
      const url = new URL(req.url);
      if (url.pathname === "/_internal/ready") return Response.json({ ok: true });
      if (url.pathname === "/api/ws" && srv.upgrade(req, { data: { upstream: true } })) return;
      if (url.pathname === "/api/backend/info") return Response.json({ ok: true, via: "core" });
      return Response.json({ error: "not_found" }, { status: 404 });
    },
    websocket: {
      open(ws) { ws.send(JSON.stringify({ type: "hello", via: "core-ws" })); },
      message(ws, msg) { ws.send(JSON.stringify({ type: "echo", msg: String(msg) })); },
    },
  });

  const core: CoreProcess = {
    url: coreServer.url.origin,
    exited: new Promise(() => {}),
    stop: async () => { await coreServer.stop(true); },
  };

  const supervisor = createSupervisor({
    dashboardDir: dashDir,
    buildDashboard: async () => {},
    spawnCore: async () => core,
  });

  const front = Bun.serve({
    hostname: "127.0.0.1",
    port: 0,
    fetch(req, srv) {
      srv.timeout(req, 0);
      return supervisor.handleFetch(req, srv as any);
    },
    websocket: supervisor.websocket as any,
  });

  try {
    await supervisor.start(front.url.origin);
    const infoRes = await fetch(front.url.origin + "/api/backend/info");
    expect(infoRes.status).toBe(200);
    expect(await infoRes.json()).toEqual({ ok: true, via: "core" });

    const messages: any[] = [];
    const ws = new WebSocket(front.url.origin.replace(/^http/, "ws") + "/api/ws");
    await new Promise<void>((resolve, reject) => {
      ws.addEventListener("open", () => resolve(), { once: true });
      ws.addEventListener("error", () => reject(new Error("ws error")), { once: true });
    });
    ws.addEventListener("message", ev => {
      messages.push(JSON.parse(String(ev.data)));
    });
    ws.send("ping-from-client");
    await Bun.sleep(100);
    expect(messages).toContainEqual({ type: "hello", via: "core-ws" });
    expect(messages).toContainEqual({ type: "echo", msg: "ping-from-client" });
    ws.close();
  } finally {
    await supervisor.close();
    await front.stop(true);
    await rm(dashDir, { recursive: true, force: true });
  }
});
