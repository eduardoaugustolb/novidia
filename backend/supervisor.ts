import { join } from "node:path";
import type { Server, ServerWebSocket } from "bun";
import { streamFailure } from "./proxy/protocol";

export type CoreProcess = {
  url: string;
  pid?: number;
  exited: Promise<number | null>;
  stop: () => Promise<void>;
};

export type RestartPhase = "idle" | "validating" | "draining" | "restarting";
export type RestartScope = "all" | "dashboard" | null;

export type RestartStatus = {
  status: RestartPhase;
  scope: RestartScope;
  generation: number;
  in_flight_old: number;
  held_requests: number;
  started_at: number | null;
  last_completed_at: number | null;
  last_error: string | null;
  dashboard_version: string;
};

export type SupervisorOptions = {
  dashboardDir: string;
  spawnCore: (context: { token: string; publicOrigin: string; generation: number }) => Promise<CoreProcess>;
  buildDashboard: () => Promise<void>;
  validateCore?: () => Promise<void>;
  drainTimeoutMs?: number;
  readinessTimeoutMs?: number;
  publicOrigin?: string;
};

type CoreSlot = {
  core: CoreProcess;
  inFlight: number;
  generation: number;
};

type HeldWaiter = {
  resolve: () => void;
  reject: (error: Error) => void;
};

const HOP_BY_HOP = new Set([
  "host",
  "connection",
  "keep-alive",
  "proxy-authenticate",
  "proxy-authorization",
  "te",
  "trailer",
  "transfer-encoding",
  "upgrade",
  "content-length",
]);

const CSP = "default-src 'self'; style-src 'self'; img-src 'self' data:; base-uri 'none'; frame-ancestors 'none'";

const message = (error: unknown) => (error instanceof Error ? error.message : String(error));

function jsonError(claude: boolean, status: number, text: string) {
  const payload = claude
    ? { type: "error", error: { type: status === 499 ? "invalid_request_error" : "api_error", message: text } }
    : { error: { message: text, type: "proxy_error", code: status } };
  return Response.json(payload, { status });
}

export function trackBody(body: ReadableStream<Uint8Array> | null, onDone: () => void): ReadableStream<Uint8Array> | null {
  if (!body) {
    onDone();
    return null;
  }
  const reader = body.getReader();
  let settled = false;
  const finish = () => {
    if (settled) return;
    settled = true;
    onDone();
  };
  return new ReadableStream<Uint8Array>({
    async pull(controller) {
      try {
        const { done, value } = await reader.read();
        if (done) {
          finish();
          controller.close();
          return;
        }
        controller.enqueue(value);
      } catch (error) {
        finish();
        controller.error(error);
      }
    },
    async cancel(reason) {
      try {
        await reader.cancel(reason);
      } catch {
        // O stream upstream pode já ter encerrado.
      } finally {
        finish();
      }
    },
  });
}

async function waitForReady(url: string, token: string, timeoutMs: number) {
  const deadline = Date.now() + timeoutMs;
  let lastError = "O core não respondeu a tempo.";
  while (Date.now() < deadline) {
    try {
      const response = await fetch(url + "/_internal/ready", {
        headers: { "x-playground-supervisor-token": token },
        signal: AbortSignal.timeout(1_500),
      });
      if (response.ok) return;
      lastError = "HTTP " + response.status;
    } catch (error) {
      lastError = message(error);
    }
    await Bun.sleep(50);
  }
  throw new Error("Core não ficou pronto em " + timeoutMs + " ms (" + lastError + ").");
}

export async function runDashboardBuild(cwd: string) {
  const proc = Bun.spawn([process.execPath, "run", "dashboard:build"], {
    cwd,
    stdout: "pipe",
    stderr: "pipe",
  });
  const [exitCode, stdout, stderr] = await Promise.all([
    proc.exited,
    new Response(proc.stdout).text(),
    new Response(proc.stderr).text(),
  ]);
  if (exitCode !== 0) {
    throw new Error((stderr || stdout || "Falha ao compilar o dashboard.").trim().slice(0, 400));
  }
}

export async function validateCoreModules(cwd: string) {
  const proc = Bun.spawn(
    [
      process.execPath,
      "-e",
      'await Promise.all([import("./backend/cli.ts"), import("./backend/http.ts"), import("./backend/resources.ts"), import("./backend/playground/session.ts")]);',
    ],
    {
      cwd,
      stdout: "pipe",
      stderr: "pipe",
    },
  );
  const [exitCode, stdout, stderr] = await Promise.all([
    proc.exited,
    new Response(proc.stdout).text(),
    new Response(proc.stderr).text(),
  ]);
  if (exitCode !== 0) {
    throw new Error((stderr || stdout || "Falha na validação dos módulos do proxy.").trim().slice(0, 400));
  }
}

export async function spawnBunCoreProcess(options: {
  scriptPath: string;
  args: string[];
  cwd: string;
  env?: Record<string, string>;
  startupTimeoutMs?: number;
}): Promise<CoreProcess> {
  const proc = Bun.spawn([process.execPath, options.scriptPath, ...options.args], {
    cwd: options.cwd,
    env: { ...process.env, ...options.env },
    stdout: "pipe",
    stderr: "inherit",
  });

  const startupTimeoutMs = options.startupTimeoutMs ?? 20_000;
  let port = 0;

  const exited = proc.exited.then(code => code ?? null);

  try {
    port = await new Promise<number>((resolve, reject) => {
      let settled = false;
      let buffer = "";
      const timer = setTimeout(() => {
        if (settled) return;
        settled = true;
        reject(new Error("Tempo esgotado aguardando a inicialização do core."));
      }, startupTimeoutMs);

      void exited.then(code => {
        if (settled) return;
        settled = true;
        clearTimeout(timer);
        reject(new Error("Core encerrou antes de ficar pronto (código " + (code ?? "desconhecido") + ")."));
      });

      const reader = proc.stdout.getReader();
      const decoder = new TextDecoder();
      const pump = async () => {
        try {
          for (;;) {
            const { done, value } = await reader.read();
            if (done) break;
            buffer += decoder.decode(value, { stream: true });
            let newline: number;
            while ((newline = buffer.indexOf("\n")) !== -1) {
              const line = buffer.slice(0, newline).trim();
              buffer = buffer.slice(newline + 1);
              if (line.startsWith("PLAYGROUND_CORE_READY:")) {
                const payload = JSON.parse(line.slice("PLAYGROUND_CORE_READY:".length));
                if (!settled && Number.isInteger(payload?.port) && payload.port > 0) {
                  settled = true;
                  clearTimeout(timer);
                  resolve(payload.port);
                }
              }
            }
          }
        } catch (error) {
          if (!settled) {
            settled = true;
            clearTimeout(timer);
            reject(error);
          }
        }
      };
      void pump();
    });
  } catch (error) {
    try { proc.kill("SIGKILL"); } catch {}
    await exited.catch(() => {});
    throw error;
  }

  let stopping: Promise<void> | undefined;
  return {
    url: "http://127.0.0.1:" + port,
    pid: proc.pid,
    exited,
    stop: () => {
      if (stopping) return stopping;
      stopping = (async () => {
        try {
          proc.kill("SIGTERM");
        } catch {
          return;
        }
        const outcome = await Promise.race([
          exited.then(() => "exited" as const),
          Bun.sleep(15_000).then(() => "timeout" as const),
        ]);
        if (outcome === "timeout") {
          try { proc.kill("SIGKILL"); } catch {}
          await exited.catch(() => {});
        }
      })();
      return stopping;
    },
  };
}

export function createSupervisor(options: SupervisorOptions) {
  const token = crypto.randomUUID();
  const drainTimeoutMs = options.drainTimeoutMs
    ?? (() => {
      const env = Number(process.env.PLAYGROUND_RESTART_DRAIN_TIMEOUT);
      return Number.isFinite(env) && env > 0 ? env : 10 * 60_000;
    })();
  const readinessTimeoutMs = options.readinessTimeoutMs ?? 15_000;

  let publicOrigin = options.publicOrigin ?? "http://127.0.0.1:8788";
  let active: CoreSlot | null = null;
  let draining: CoreSlot | null = null;
  let generation = 0;
  let dashboardSeq = 1;
  let dashboardVersion = `${dashboardSeq}-${Date.now()}`;
  let restartPhase: RestartPhase = "idle";
  let restartScope: RestartScope = null;
  let startedAt: number | null = null;
  let lastCompletedAt: number | null = null;
  let lastError: string | null = null;
  let lastCoreState: Record<string, unknown> = {
    accounts: [],
    profiles: [],
    identities: {},
    usage: [],
    mascots: [],
    queued: 0,
    cooldown_ms: 0,
    flights: 0,
  };
  let closing = false;
  let dashboardBuildPromise: Promise<{ ok: true; scope: "dashboard"; dashboard_version: string; system: { restart: RestartStatus } }> | undefined;
  let coreRestartPromise: Promise<{ ok: boolean; scope: "all"; error?: string; system: { restart: RestartStatus } }> | undefined;

  const heldWaiters = new Set<HeldWaiter>();
  const drainWaiters = new Set<() => void>();

  const status = (): RestartStatus => ({
    status: restartPhase,
    scope: restartScope,
    generation,
    in_flight_old: draining?.inFlight ?? 0,
    held_requests: heldWaiters.size,
    started_at: startedAt,
    last_completed_at: lastCompletedAt,
    last_error: lastError,
    dashboard_version: dashboardVersion,
  });

  const wakeHeld = () => {
    for (const waiter of [...heldWaiters]) {
      heldWaiters.delete(waiter);
      waiter.resolve();
    }
  };

  const failHeld = (error: Error) => {
    for (const waiter of [...heldWaiters]) {
      heldWaiters.delete(waiter);
      waiter.reject(error);
    }
  };

  const wakeDrain = () => {
    for (const wake of [...drainWaiters]) {
      drainWaiters.delete(wake);
      wake();
    }
  };

  const decrementInFlight = (slot: CoreSlot) => {
    slot.inFlight = Math.max(0, slot.inFlight - 1);
    if (slot === draining && slot.inFlight === 0) wakeDrain();
  };

  async function waitForDrain(slot: CoreSlot) {
    const deadline = Date.now() + drainTimeoutMs;
    while (slot.inFlight > 0 && !closing && Date.now() < deadline) {
      await new Promise<void>(resolve => {
        const remaining = Math.max(1, deadline - Date.now());
        const timer = setTimeout(() => {
          drainWaiters.delete(wake);
          resolve();
        }, remaining);
        (timer as any).unref?.();
        const wake = () => {
          clearTimeout(timer);
          drainWaiters.delete(wake);
          resolve();
        };
        drainWaiters.add(wake);
      });
    }
  }

  async function waitForActiveCore(signal: AbortSignal): Promise<CoreSlot> {
    if (closing) throw new Error("O proxy está encerrando.");
    if (active) return active;
    return await new Promise<CoreSlot>((resolve, reject) => {
      if (signal.aborted) {
        reject(new DOMException("Aborted", "AbortError"));
        return;
      }
      const onAbort = () => {
        heldWaiters.delete(waiter);
        reject(new DOMException("Aborted", "AbortError"));
      };
      const waiter: HeldWaiter = {
        resolve: () => {
          signal.removeEventListener("abort", onAbort);
          if (closing || !active) reject(new Error("Núcleo do proxy indisponível."));
          else resolve(active);
        },
        reject: error => {
          signal.removeEventListener("abort", onAbort);
          reject(error);
        },
      };
      heldWaiters.add(waiter);
      signal.addEventListener("abort", onAbort, { once: true });
    });
  }

  async function launchCore(nextGen: number): Promise<CoreSlot> {
    const core = await options.spawnCore({ token, publicOrigin, generation: nextGen });
    try {
      await waitForReady(core.url, token, readinessTimeoutMs);
    } catch (error) {
      await core.stop().catch(() => {});
      throw error;
    }
    const slot: CoreSlot = { core, inFlight: 0, generation: nextGen };
    void slot.core.exited.then(code => {
      if (closing) return;
      if (active === slot) {
        active = null;
        console.error("Supervisor: core encerrou inesperadamente (código " + (code ?? "desconhecido") + "); reiniciando...");
        void restartAll();
      }
    });
    return slot;
  }

  async function start(origin?: string) {
    if (origin) publicOrigin = origin;
    const slot = await launchCore(++generation);
    active = slot;
    lastCompletedAt = Date.now();
    return slot;
  }

  function restartDashboard() {
    if (dashboardBuildPromise) return dashboardBuildPromise;
    dashboardBuildPromise = (async () => {
      await options.buildDashboard();
      dashboardSeq++;
      dashboardVersion = `${dashboardSeq}-${Date.now()}`;
      return {
        ok: true as const,
        scope: "dashboard" as const,
        dashboard_version: dashboardVersion,
        system: { restart: status() },
      };
    })().finally(() => {
      dashboardBuildPromise = undefined;
    });
    return dashboardBuildPromise;
  }

  function restartAll(rebuild = true) {
    if (coreRestartPromise) return coreRestartPromise;
    coreRestartPromise = (async () => {
      restartPhase = "validating";
      restartScope = "all";
      startedAt = Date.now();
      lastError = null;

      try {
        if (rebuild) await Promise.all([
          options.validateCore ? options.validateCore() : Promise.resolve(),
          restartDashboard(),
        ]);
      } catch (error) {
        lastError = message(error);
        restartPhase = "idle";
        restartScope = null;
        return { ok: false, scope: "all" as const, error: lastError, system: { restart: status() } };
      }

      const old = active;
      active = null;
      if (old) {
        draining = old;
        restartPhase = "draining";
        await waitForDrain(old);
      }

      restartPhase = "restarting";
      draining = null;
      if (old) {
        await old.core.stop().catch(() => {});
      }

      if (closing) {
        restartPhase = "idle";
        restartScope = null;
        failHeld(new Error("O proxy está encerrando."));
        return { ok: false, scope: "all" as const, error: "O proxy está encerrando.", system: { restart: status() } };
      }

      try {
        const nextSlot = await launchCore(generation + 1);
        generation = nextSlot.generation;
        active = nextSlot;
        restartPhase = "idle";
        restartScope = null;
        lastCompletedAt = Date.now();
        wakeHeld();
        return { ok: true, scope: "all" as const, system: { restart: status() } };
      } catch (error) {
        lastError = message(error);
        restartPhase = "idle";
        restartScope = null;
        failHeld(new Error("Falha ao reiniciar o proxy: " + lastError));
        return { ok: false, scope: "all" as const, error: lastError, system: { restart: status() } };
      }
    })().finally(() => {
      coreRestartPromise = undefined;
    });
    return coreRestartPromise;
  }

  async function forward(slot: CoreSlot, request: Request, bodyBytes: ArrayBuffer | undefined) {
    const url = new URL(request.url);
    const headers = new Headers();
    request.headers.forEach((value, key) => {
      if (!HOP_BY_HOP.has(key.toLowerCase())) headers.set(key, value);
    });
    headers.set("x-playground-supervisor-token", token);
    headers.set("x-playground-public-origin", url.origin);

    slot.inFlight++;
    let response: Response;
    try {
      response = await fetch(slot.core.url + url.pathname + url.search, {
        method: request.method,
        headers,
        body: bodyBytes,
        signal: request.signal,
        redirect: "manual",
      });
    } catch (error) {
      decrementInFlight(slot);
      throw error;
    }

    const outHeaders = new Headers(response.headers);
    outHeaders.delete("transfer-encoding");
    outHeaders.delete("content-length");
    const tracked = trackBody(response.body, () => decrementInFlight(slot));
    return new Response(tracked, {
      status: response.status,
      statusText: response.statusText,
      headers: outHeaders,
    });
  }

  type SupervisorWsData = {
    upstreamUrl: string;
    upstreamHeaders: Record<string, string>;
    upstream?: WebSocket;
    pending: Array<string | Buffer>;
    closed: boolean;
  };

  const websocket = {
    open(ws: ServerWebSocket<SupervisorWsData>) {
      const upstream = new WebSocket(ws.data.upstreamUrl, {
        headers: ws.data.upstreamHeaders,
      } as unknown as string[]);
      ws.data.upstream = upstream;
      upstream.addEventListener("open", () => {
        if (ws.data.closed) {
          try { upstream.close(); } catch {}
          return;
        }
        for (const msg of ws.data.pending) {
          try { upstream.send(msg); } catch {}
        }
        ws.data.pending.length = 0;
      });
      upstream.addEventListener("message", event => {
        if (ws.data.closed) return;
        try {
          if (typeof event.data === "string" || event.data instanceof ArrayBuffer || ArrayBuffer.isView(event.data)) {
            ws.send(event.data as string | ArrayBuffer);
          }
        } catch {
          // Cliente desconectado.
        }
      });
      upstream.addEventListener("close", () => {
        if (!ws.data.closed) {
          ws.data.closed = true;
          try { ws.close(); } catch {}
        }
      });
      upstream.addEventListener("error", () => {
        if (!ws.data.closed) {
          ws.data.closed = true;
          try { ws.close(); } catch {}
        }
      });
    },
    message(ws: ServerWebSocket<SupervisorWsData>, message: string | Buffer) {
      const upstream = ws.data.upstream;
      if (upstream && upstream.readyState === WebSocket.OPEN) {
        try { upstream.send(message); } catch {}
      } else {
        ws.data.pending.push(message);
      }
    },
    close(ws: ServerWebSocket<SupervisorWsData>) {
      ws.data.closed = true;
      try { ws.data.upstream?.close(); } catch {}
    },
  };

  async function handleFetch(request: Request, server?: Server<SupervisorWsData>): Promise<Response | undefined> {
    const { pathname: rawPathname, hostname, origin } = new URL(request.url);
    const isBackendAlias = rawPathname.startsWith("/api/backend/") && rawPathname !== "/api/backend/info";
    const pathname = isBackendAlias ? "/dashboard/" + rawPathname.slice("/api/backend/".length) : rawPathname;
    const claude = pathname === "/v1/messages";
    const dashboardAsset = request.method === "GET" && (pathname === "/" || /^\/assets\/[\w.-]+$/.test(pathname));
    const dashboardRequest = dashboardAsset || pathname.startsWith("/dashboard/");
    const apiRequest = rawPathname === "/api" || rawPathname.startsWith("/api/");

    if (!["127.0.0.1", "localhost"].includes(hostname)
      || (request.headers.has("origin") && !((dashboardRequest || apiRequest) && request.headers.get("origin") === origin))
      || request.headers.get("sec-fetch-site") === "cross-site") {
      return jsonError(claude, 403, "Use um cliente local.");
    }

    if (rawPathname === "/api/ws") {
      if (!server) {
        return jsonError(false, 426, "Upgrade WebSocket disponível apenas no servidor ativo.");
      }
      const target = active ?? draining;
      if (!target) {
        return jsonError(false, 503, "Núcleo do proxy indisponível.");
      }
      const upstreamUrl = target.core.url.replace(/^http/, "ws") + "/api/ws";
      const upgraded = server.upgrade(request, {
        data: {
          upstreamUrl,
          upstreamHeaders: {
            "x-playground-supervisor-token": token,
            "x-playground-public-origin": origin,
          },
          pending: [],
          closed: false,
        },
      });
      if (!upgraded) {
        return jsonError(false, 400, "Falha ao atualizar conexão WebSocket.");
      }
      return undefined;
    }

    if (dashboardAsset) {
      const file = Bun.file(join(options.dashboardDir, pathname === "/" ? "index.html" : pathname.slice(1)));
      if (!await file.exists()) return new Response(null, { status: 404 });
      return new Response(file, {
        headers: {
          "content-security-policy": CSP,
          "x-content-type-options": "nosniff",
          ...(pathname === "/" ? { "cache-control": "no-store" } : {}),
        },
      });
    }

    if (request.method === "POST" && pathname === "/dashboard/restart") {
      const reqOrigin = request.headers.get("origin");
      if ((reqOrigin !== null && reqOrigin !== origin) || request.headers.get("content-type") !== "application/json") {
        return jsonError(false, 403, "Use o dashboard local.");
      }
      let payload: Record<string, unknown>;
      try {
        const parsed = await request.json();
        if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) throw new Error();
        payload = parsed as Record<string, unknown>;
      } catch {
        return jsonError(false, 400, "Pedido de reinício inválido.");
      }
      const scope = payload.scope === "dashboard" ? "dashboard" : "all";
      const wait = payload.wait === true;

      if (scope === "dashboard") {
        try {
          return Response.json(await restartDashboard(), { headers: { "cache-control": "no-store" } });
        } catch (error) {
          return jsonError(false, 500, message(error));
        }
      }

      if (wait) {
        const result = await restartAll();
        return Response.json(result, {
          status: result.ok ? 200 : 409,
          headers: { "cache-control": "no-store" },
        });
      }

      void restartAll();
      return Response.json(
        { ok: true, accepted: true, system: { restart: status() } },
        { status: 202, headers: { "cache-control": "no-store" } },
      );
    }

    if (request.method === "GET" && pathname === "/dashboard/state") {
      const target = active ?? draining;
      if (target) {
        try {
          const response = await forward(target, request, undefined);
          if (response.ok) {
            const payload = await response.json();
            lastCoreState = payload;
            return Response.json(
              { ...payload, system: { restart: status() } },
              { headers: { "cache-control": "no-store" } },
            );
          }
        } catch {
          // Usa o último estado em cache durante a troca do core.
        }
      }
      return Response.json(
        { ...lastCoreState, system: { restart: status() } },
        { headers: { "cache-control": "no-store" } },
      );
    }

    if (["/dashboard/accounts", "/dashboard/settings", "/dashboard/orchestrator", "/dashboard/benchmarks", "/dashboard/vision"].includes(pathname) && request.method === "POST" && !active) {
      return jsonError(false, 409, "Reinício do proxy em andamento. Tente novamente em instantes.");
    }

    if (request.method === "GET" && (apiRequest || pathname === "/dashboard/logs" || pathname === "/dashboard/telemetry" || pathname === "/dashboard/resources" || pathname === "/dashboard/orchestrator" || pathname === "/dashboard/benchmarks" || pathname === "/dashboard/vision" || pathname === "/dashboard/vision/stream" || pathname.startsWith("/dashboard/chats/"))) {
      const immediate = active ?? draining;
      if (immediate) {
        try {
          return await forward(immediate, request, undefined);
        } catch {
          // Se acabou de cair na troca, aguarda o próximo core ficar pronto.
        }
      }
    }

    const bodyBytes = request.method !== "GET" && request.method !== "HEAD"
      ? await request.arrayBuffer()
      : undefined;

    const forwardError = (status: number, detail: string) => {
      if (bodyBytes && request.method === "POST" && (claude || pathname === "/v1/chat/completions")) {
        let streaming = false;
        try { streaming = JSON.parse(new TextDecoder().decode(bodyBytes))?.stream === true; } catch { /* corpo inválido */ }
        if (streaming) return streamFailure(claude, status, detail);
      }
      return jsonError(claude, status, detail);
    };

    let target: CoreSlot;
    try {
      target = await waitForActiveCore(request.signal);
    } catch (error) {
      if ((error as Error).name === "AbortError" || request.signal.aborted) {
        return jsonError(claude, 499, "O cliente cancelou a requisição.");
      }
      return forwardError(503, message(error));
    }

    try {
      const response = await forward(target, request, bodyBytes);
      if (pathname === "/dashboard/settings" && request.method === "POST" && response.ok) {
        const result = await response.json();
        if (result.reconnect) void restartAll(false);
        return Response.json(result, { headers: { "cache-control": "no-store" } });
      }
      if (pathname === "/api/update/apply" && request.method === "POST" && response.ok) {
        const result = await response.json();
        if (result.ok && result.restartRequired) void restartAll(false);
        return Response.json(result, { headers: { "cache-control": "no-store" } });
      }
      return response;
    } catch (error) {
      if (request.signal.aborted) return jsonError(claude, 499, "O cliente cancelou a requisição.");
      return forwardError(502, "Falha ao encaminhar para o núcleo do proxy: " + message(error));
    }
  }

  async function handler(request: Request): Promise<Response> {
    return (await handleFetch(request)) ?? jsonError(false, 426, "Upgrade WebSocket requerido.");
  }

  async function close() {
    closing = true;
    wakeDrain();
    failHeld(new Error("O proxy está encerrando."));
    const targets = [active, draining].filter((slot): slot is CoreSlot => Boolean(slot));
    active = null;
    draining = null;
    await Promise.all(targets.map(slot => slot.core.stop().catch(() => {})));
  }

  return {
    start,
    handler,
    handleFetch,
    websocket,
    restartAll,
    restartDashboard,
    status,
    close,
  };
}
