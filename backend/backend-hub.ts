import { existsSync } from "node:fs";
import { mkdir, readFile, rename, rm, writeFile } from "node:fs/promises";
import { homedir } from "node:os";
import { basename, join, resolve } from "node:path";
import type { Server, ServerWebSocket } from "bun";
import type { openDashboardState } from "./dashboard-state";
import { streamHeaders } from "./proxy/protocol";
import { applyBackendUpdate, checkForUpdate, UPDATE_CACHE_TTL_MS } from "./updater";

const EVENT_BUFFER_MAX = 1024;
const DEFAULT_SNAPSHOT_INTERVAL_MS = 2_000;
const DEFAULT_HEARTBEAT_INTERVAL_MS = 15_000;
const TERMINAL_POLL_INTERVAL_MS = 60;

const HOST_PROXY_EXACT_PATHS = new Set([
  "/api/sessions",
  "/api/approvals",
  "/api/approval-mode",
  "/api/questions",
  "/api/terminals",
  "/api/schedules",
  "/api/deliverables",
  "/api/skills",
  "/api/tools",
  "/api/settings",
  "/api/health",
]);

const HOST_PROXY_PREFIXES = [
  "/api/sessions/",
  "/api/approvals/",
  "/api/questions/",
  "/api/terminals/",
  "/api/workspace/",
  "/api/planner/",
  "/api/schedules/",
  "/api/mcp/",
  "/api/tools/",
  "/api/rtk/",
  "/api/host/",
];

const HOP_BY_HOP_AND_BROWSER_ORIGIN = new Set([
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
  "origin",
  "referer",
  "sec-fetch-site",
  "sec-fetch-mode",
  "sec-fetch-dest",
]);

export type RealtimeBusEvent = {
  id: number;
  type: string;
  sessionId?: string;
  data: unknown;
  at: string;
};

export type BackendInfo = {
  url: string;
  pid: number;
  host_url: string | null;
  host_connected: boolean;
  version: string;
  started_at: string;
};

export type BackendSnapshots = {
  state?: unknown;
  resources?: unknown;
  telemetry?: unknown;
  orchestrator?: unknown;
  logs?: unknown;
};

export type BackendHubOptions = {
  state?: ReturnType<typeof openDashboardState>;
  novidiaHome?: string;
  backendFilePath?: string;
  hostFilePath?: string;
  hostUrl?: string;
  hostToken?: string;
  autoSpawnHost?: boolean;
  hostBinaryPath?: string;
  workspaceRoot?: string;
  proxyUrl?: string;
  version?: string;
  snapshotIntervalMs?: number;
  heartbeatIntervalMs?: number;
  getSnapshots?: () => Promise<BackendSnapshots> | BackendSnapshots;
  onRestart?: () => void;
  hasInFlightGenerations?: () => boolean;
  autoUpdateMode?: "off" | "check" | "apply";
  updateCheckIntervalMs?: number;
};

export type BackendWsData = {
  clientId: string;
  subscribedTerminals: Set<string>;
};

export function resolveNovidiaHome(override?: string): string {
  const custom = override?.trim() || process.env.NOVIDIA_HOME?.trim();
  if (custom) return resolve(custom);
  return join(homedir(), ".novidia");
}

function isHostProxyPath(pathname: string): boolean {
  if (HOST_PROXY_EXACT_PATHS.has(pathname)) return true;
  return HOST_PROXY_PREFIXES.some(prefix => pathname.startsWith(prefix));
}

function isLoopbackUrl(rawUrl: string): boolean {
  try {
    const parsed = new URL(rawUrl);
    return (parsed.protocol === "http:" || parsed.protocol === "https:")
      && ["127.0.0.1", "localhost", "::1", "[::1]"].includes(parsed.hostname);
  } catch {
    return false;
  }
}

async function readPackageVersion(): Promise<string> {
  const baseDir = resolve(import.meta.dir, "..");
  try {
    const pkg = await Bun.file(resolve(baseDir, "package.json")).json();
    if (typeof pkg?.version === "string" && pkg.version.trim()) return pkg.version.trim();
  } catch {
    // Versão padrão quando não declarada em package.json.
  }
  try {
    const ver = await Bun.file(resolve(baseDir, "version.json")).json();
    if (typeof ver?.version === "string" && ver.version.trim()) return ver.version.trim();
  } catch {
    // Fallback below.
  }
  const envVer = process.env.NOVIDIA_VERSION?.trim();
  if (envVer) return envVer;
  return "0.1.0";
}

function randomHexToken(bytes = 32): string {
  const buf = new Uint8Array(bytes);
  crypto.getRandomValues(buf);
  return Array.from(buf, b => b.toString(16).padStart(2, "0")).join("");
}

function findHostBinary(override?: string): { path: string; kind: "app" | "cli" } | null {
  if (override !== undefined) {
    const trimmed = override.trim();
    if (!trimmed || !existsSync(trimmed)) return null;
    return { path: trimmed, kind: basename(trimmed) === "novidia" ? "cli" : "app" };
  }
  const repoRoot = resolve(import.meta.dir, "..");
  const candidates: Array<{ path: string | null | undefined; kind: "app" | "cli" }> = [
    { path: process.env.NOVIDIA_HOST_BIN?.trim(), kind: "app" },
    { path: join(repoRoot, "desktop", "target", "release", "novidia-app"), kind: "app" },
    { path: join(repoRoot, "desktop", "target", "debug", "novidia-app"), kind: "app" },
    { path: join(repoRoot, "desktop", "target", "release", "novidia"), kind: "cli" },
    { path: join(repoRoot, "desktop", "target", "debug", "novidia"), kind: "cli" },
    { path: Bun.which("novidia-app"), kind: "app" },
    { path: Bun.which("novidia"), kind: "cli" },
  ];
  for (const candidate of candidates) {
    if (!candidate.path) continue;
    if (existsSync(candidate.path)) {
      const kind = basename(candidate.path) === "novidia" ? "cli" : candidate.kind;
      return { path: candidate.path, kind };
    }
  }
  return null;
}

export function createBackendHub(options: BackendHubOptions = {}) {
  const novidiaHome = resolveNovidiaHome(options.novidiaHome);
  const backendFilePath = options.backendFilePath ?? join(novidiaHome, "backend.json");
  const snapshotIntervalMs = options.snapshotIntervalMs ?? DEFAULT_SNAPSHOT_INTERVAL_MS;
  const heartbeatIntervalMs = options.heartbeatIntervalMs ?? DEFAULT_HEARTBEAT_INTERVAL_MS;
  const startedAt = new Date().toISOString();

  let publicUrl = options.proxyUrl ?? "http://127.0.0.1:8788";
  let ownedPid = process.pid;
  let version = options.version ?? "0.1.0";
  let updateTimer: ReturnType<typeof setInterval> | undefined;

  const isLoopbackOrigin = (rawOrigin: string): boolean => {
    try {
      const parsed = new URL(rawOrigin);
      return (
        parsed.hostname === "127.0.0.1" ||
        parsed.hostname === "localhost" ||
        parsed.hostname === "::1" ||
        parsed.hostname === "[::1]"
      );
    } catch {
      return false;
    }
  };

  const resolveAutoUpdateMode = (): "off" | "check" | "apply" => {
    if (options.autoUpdateMode) return options.autoUpdateMode;
    const raw = process.env.NOVIDIA_AUTO_UPDATE?.trim().toLowerCase();
    if (raw === "off" || raw === "check" || raw === "apply") return raw;
    return "check";
  };

  const runBackgroundUpdateCheck = async () => {
    const mode = resolveAutoUpdateMode();
    if (mode === "off") return;
    const status = await checkForUpdate({ novidiaHome, currentVersion: version });
    if (status.updateAvailable && status.tag) {
      publish("backend.update", status);
      if (mode === "apply" && !(options.hasInFlightGenerations?.() ?? false)) {
        const applied = await applyBackendUpdate({
          tag: status.tag,
          novidiaHome,
          currentVersion: version,
        });
        if (applied.ok) {
          options.onRestart?.();
        }
      }
    }
  };
  let hostUrl: string | null = options.hostUrl?.trim() || process.env.NOVIDIA_HOST_URL?.trim() || null;
  let hostToken: string | null = options.hostToken?.trim() || process.env.NOVIDIA_HOST_TOKEN?.trim() || null;
  let hostConnected = Boolean(hostUrl);
  let managedHost: {
    proc: ReturnType<typeof Bun.spawn>;
    stdin?: { write: (data: string | Uint8Array) => number | Promise<number>; end?: () => void };
    url: string;
    token: string;
  } | null = null;
  let ensureHostPromise: Promise<boolean> | null = null;
  let ownedBackendFile = false;
  let closing = false;
  let started = false;

  // Global realtime event bus state.
  let nextEventId = 0;
  const eventBuffer: RealtimeBusEvent[] = [];
  const sseSubscribers = new Set<(event: RealtimeBusEvent) => void>();
  const wsClients = new Set<ServerWebSocket<BackendWsData>>();
  let snapshotTimer: ReturnType<typeof setInterval> | undefined;
  let pendingSnapshotTimer: ReturnType<typeof setTimeout> | undefined;
  let lastSnapshotHashes: Partial<Record<keyof BackendSnapshots, string>> = {};
  let upstreamAbort: AbortController | null = null;
  let upstreamRunning = false;
  let lastUpstreamEventId: string | null = null;

  // Shared terminal output pollers for WS clients.
  type TerminalWatcher = {
    terminalId: string;
    subscribers: Set<ServerWebSocket<BackendWsData>>;
    lastSeq: number;
    lastStatus: string | null;
    timer?: ReturnType<typeof setTimeout>;
    stopped: boolean;
  };
  const terminalWatchers = new Map<string, TerminalWatcher>();

  const totalClients = () => sseSubscribers.size + wsClients.size;

  const publish = (type: string, data: unknown, sessionId?: string): RealtimeBusEvent => {
    const event: RealtimeBusEvent = {
      id: ++nextEventId,
      type,
      ...(sessionId ? { sessionId } : {}),
      data,
      at: new Date().toISOString(),
    };
    eventBuffer.push(event);
    if (eventBuffer.length > EVENT_BUFFER_MAX) {
      eventBuffer.shift();
    }
    for (const listener of [...sseSubscribers]) {
      try { listener(event); } catch { /* assinante encerrado */ }
    }
    if (wsClients.size > 0) {
      const encoded = JSON.stringify(event);
      for (const ws of [...wsClients]) {
        try { ws.send(encoded); } catch { /* socket encerrado */ }
      }
    }
    return event;
  };

  const replayAfter = (afterId: number): RealtimeBusEvent[] => {
    if (!Number.isFinite(afterId) || afterId < 0) return [];
    return eventBuffer.filter(ev => ev.id > afterId);
  };

  const emitSnapshots = async (forceAll = false) => {
    if (closing || !options.getSnapshots || totalClients() === 0) return;
    let snapshots: BackendSnapshots;
    try {
      snapshots = await options.getSnapshots();
    } catch {
      return;
    }
    const keys: Array<[keyof BackendSnapshots, string]> = [
      ["state", "backend.state"],
      ["resources", "backend.resources"],
      ["telemetry", "backend.telemetry"],
      ["orchestrator", "backend.orchestrator"],
      ["logs", "backend.logs"],
    ];
    for (const [key, eventType] of keys) {
      const value = snapshots[key];
      if (value === undefined) continue;
      let serialized: string;
      try {
        serialized = JSON.stringify(value);
      } catch {
        continue;
      }
      if (!forceAll && lastSnapshotHashes[key] === serialized) continue;
      lastSnapshotHashes[key] = serialized;
      publish(eventType, value);
    }
  };

  const ensureSnapshotLoop = () => {
    if (closing || totalClients() === 0) return;
    if (!snapshotTimer) {
      snapshotTimer = setInterval(() => {
        void emitSnapshots(false);
      }, snapshotIntervalMs);
      (snapshotTimer as { unref?: () => void }).unref?.();
    }
  };

  const stopSnapshotLoopIfIdle = () => {
    if (totalClients() > 0) return;
    if (snapshotTimer) {
      clearInterval(snapshotTimer);
      snapshotTimer = undefined;
    }
    if (pendingSnapshotTimer) {
      clearTimeout(pendingSnapshotTimer);
      pendingSnapshotTimer = undefined;
    }
    lastSnapshotHashes = {};
  };

  const scheduleSnapshotPush = () => {
    if (closing || totalClients() === 0 || pendingSnapshotTimer) return;
    pendingSnapshotTimer = setTimeout(() => {
      pendingSnapshotTimer = undefined;
      void emitSnapshots(false);
    }, 10);
    (pendingSnapshotTimer as { unref?: () => void }).unref?.();
  };

  const probeHost = async (url: string, token: string | null): Promise<boolean> => {
    if (!isLoopbackUrl(url)) return false;
    try {
      const headers: Record<string, string> = {};
      if (token) {
        headers["x-novidia-host-token"] = token;
        headers.authorization = `Bearer ${token}`;
      }
      const res = await fetch(`${url.replace(/\/$/, "")}${token ? "/host/identity" : "/health"}`, {
        headers,
        signal: AbortSignal.timeout(1_500),
      });
      return res.ok;
    } catch {
      return false;
    }
  };

  const candidateHostFiles = (): string[] => {
    const files: string[] = [];
    if (options.hostFilePath) files.push(options.hostFilePath);
    files.push(join(novidiaHome, "host.json"));
    if (!options.novidiaHome && !options.hostFilePath) {
      const dotNovidia = join(homedir(), ".novidia", "host.json");
      if (!files.includes(dotNovidia)) files.push(dotNovidia);
      const xdg = join(process.env.XDG_STATE_HOME?.trim() || join(homedir(), ".local", "state"), "novidia", "host.json");
      if (!files.includes(xdg)) files.push(xdg);
    }
    return files;
  };

  const discoverExistingHost = async (): Promise<{ url: string; token: string | null } | null> => {
    if (hostUrl) {
      if (await probeHost(hostUrl, hostToken)) return { url: hostUrl, token: hostToken };
    }
    for (const filePath of candidateHostFiles()) {
      try {
        const raw = await readFile(filePath, "utf8");
        const parsed = JSON.parse(raw) as { url?: unknown; token?: unknown };
        if (typeof parsed?.url !== "string" || !isLoopbackUrl(parsed.url)) continue;
        const token = typeof parsed.token === "string" && parsed.token.trim() ? parsed.token.trim() : null;
        if (await probeHost(parsed.url, token)) {
          return { url: parsed.url.replace(/\/$/, ""), token };
        }
      } catch {
        // Arquivo ausente ou inválido.
      }
    }
    return null;
  };

  const spawnRustHost = async (): Promise<{ url: string; token: string } | null> => {
    const binary = findHostBinary(options.hostBinaryPath);
    if (!binary) return null;

    await mkdir(novidiaHome, { recursive: true, mode: 0o700 }).catch(() => {});
    const workspace = options.workspaceRoot ?? process.cwd();
    const token = randomHexToken(32);

    if (binary.kind === "app") {
      const proc = Bun.spawn(
        [
          binary.path,
          "--internal-host",
          "--home", novidiaHome,
          "--workspace", workspace,
          "--base-url", publicUrl,
          "--port", "0",
          "--publish-endpoint",
          "--watch-parent-stdin",
          "--read-bootstrap-stdin",
        ],
        {
          stdin: "pipe",
          stdout: "pipe",
          stderr: "pipe",
        },
      );
      try {
        proc.stdin.write(JSON.stringify({ token }) + "\n");
      } catch {
        // O processo pode ter encerrado prematuramente.
      }

      const readyLine = await new Promise<{ url: string; token: string } | null>((resolveReady) => {
        let settled = false;
        let buffer = "";
        const timer = setTimeout(() => {
          if (settled) return;
          settled = true;
          resolveReady(null);
        }, 10_000);
        (timer as { unref?: () => void }).unref?.();

        void proc.exited.then(() => {
          if (!settled) {
            settled = true;
            clearTimeout(timer);
            resolveReady(null);
          }
        });

        const reader = proc.stdout.getReader();
        const decoder = new TextDecoder();
        void (async () => {
          try {
            for (;;) {
              const { done, value } = await reader.read();
              if (done) break;
              buffer += decoder.decode(value, { stream: true });
              let nl: number;
              while ((nl = buffer.indexOf("\n")) !== -1) {
                const line = buffer.slice(0, nl).trim();
                buffer = buffer.slice(nl + 1);
                if (line.startsWith("NOVIDIA_HOST_READY:")) {
                  const parsed = JSON.parse(line.slice("NOVIDIA_HOST_READY:".length)) as { url?: string; token?: string };
                  if (!settled && parsed?.url && isLoopbackUrl(parsed.url)) {
                    settled = true;
                    clearTimeout(timer);
                    resolveReady({ url: parsed.url.replace(/\/$/, ""), token: parsed.token || token });
                    return;
                  }
                }
              }
            }
          } catch {
            if (!settled) {
              settled = true;
              clearTimeout(timer);
              resolveReady(null);
            }
          }
        })();
      });

      if (!readyLine || !(await probeHost(readyLine.url, readyLine.token))) {
        try { proc.kill("SIGTERM"); } catch {}
        return null;
      }

      managedHost = { proc, stdin: proc.stdin, url: readyLine.url, token: readyLine.token };
      void proc.exited.then(() => {
        if (managedHost?.proc === proc) {
          managedHost = null;
          hostConnected = false;
          hostUrl = null;
          hostToken = null;
          publish("host.disconnected", { at: new Date().toISOString() });
          void writeBackendFile();
        }
      });
      return readyLine;
    }

    // Fallback para binário CLI `novidia serve --port 0 --json`.
    const proc = Bun.spawn([binary.path, "serve", "--port", "0", "--json"], {
      env: { ...process.env, NOVIDIA_HOME: novidiaHome },
      stdout: "pipe",
      stderr: "pipe",
    });
    const endpoint = await new Promise<{ url: string; token: string } | null>((resolveReady) => {
      let settled = false;
      let buffer = "";
      const timer = setTimeout(() => {
        if (!settled) {
          settled = true;
          resolveReady(null);
        }
      }, 10_000);
      (timer as { unref?: () => void }).unref?.();

      void proc.exited.then(() => {
        if (!settled) {
          settled = true;
          clearTimeout(timer);
          resolveReady(null);
        }
      });

      const reader = proc.stdout.getReader();
      const decoder = new TextDecoder();
      void (async () => {
        try {
          for (;;) {
            const { done, value } = await reader.read();
            if (done) break;
            buffer += decoder.decode(value, { stream: true });
            try {
              const parsed = JSON.parse(buffer) as { url?: string; token?: string };
              if (!settled && parsed?.url && isLoopbackUrl(parsed.url)) {
                settled = true;
                clearTimeout(timer);
                resolveReady({ url: parsed.url.replace(/\/$/, ""), token: parsed.token || "" });
                return;
              }
            } catch {
              // Aguarda mais bytes do JSON.
            }
          }
        } catch {
          // Stream encerrado.
        }
      })();
    });

    if (!endpoint || !endpoint.token || !(await probeHost(endpoint.url, endpoint.token))) {
      try { proc.kill("SIGTERM"); } catch {}
      return null;
    }
    managedHost = { proc, url: endpoint.url, token: endpoint.token };
    void proc.exited.then(() => {
      if (managedHost?.proc === proc) {
        managedHost = null;
        hostConnected = false;
        hostUrl = null;
        hostToken = null;
        publish("host.disconnected", { at: new Date().toISOString() });
        void writeBackendFile();
      }
    });
    return endpoint;
  };

  const ensureHost = async (): Promise<boolean> => {
    if (closing) return false;
    if (hostConnected && hostUrl) return true;
    if (ensureHostPromise) return ensureHostPromise;
    ensureHostPromise = (async () => {
      const existing = await discoverExistingHost();
      if (existing) {
        hostUrl = existing.url;
        hostToken = existing.token;
        hostConnected = true;
        if (started) {
          startUpstreamEventsLoop();
          void writeBackendFile();
        }
        return true;
      }
      if (options.autoSpawnHost === false) {
        hostConnected = false;
        return false;
      }
      const spawned = await spawnRustHost();
      if (spawned) {
        hostUrl = spawned.url;
        hostToken = spawned.token;
        hostConnected = true;
        if (started) {
          startUpstreamEventsLoop();
          void writeBackendFile();
        }
        return true;
      }
      hostConnected = false;
      return false;
    })().finally(() => {
      ensureHostPromise = null;
    });
    return ensureHostPromise;
  };

  const info = (): BackendInfo => ({
    url: publicUrl,
    pid: ownedPid,
    host_url: hostUrl,
    host_connected: hostConnected,
    version,
    started_at: startedAt,
  });

  const writeBackendFile = async () => {
    if (closing) return;
    try {
      const dir = resolve(backendFilePath, "..");
      await mkdir(dir, { recursive: true, mode: 0o700 });
      const tmp = `${backendFilePath}.tmp.${process.pid}.${crypto.randomUUID().slice(0, 8)}`;
      await writeFile(tmp, JSON.stringify(info(), null, 2) + "\n", { mode: 0o600 });
      await rename(tmp, backendFilePath);
      ownedBackendFile = true;
    } catch {
      // Falha não-fatal se o sistema de arquivos for somente leitura.
    }
  };

  const removeBackendFileIfOwned = async () => {
    if (!ownedBackendFile) return;
    try {
      const raw = await readFile(backendFilePath, "utf8");
      const parsed = JSON.parse(raw) as { pid?: unknown };
      if (parsed?.pid === ownedPid) {
        await rm(backendFilePath, { force: true });
      }
    } catch {
      // Já removido ou inacessível.
    }
    ownedBackendFile = false;
  };

  const startUpstreamEventsLoop = () => {
    if (closing || !started || upstreamRunning || !hostUrl) return;
    upstreamRunning = true;
    void (async () => {
      let backoffMs = 500;
      while (!closing && started && hostUrl) {
        const controller = new AbortController();
        upstreamAbort = controller;
        try {
          const headers: Record<string, string> = { accept: "text/event-stream" };
          if (hostToken) {
            headers["x-novidia-host-token"] = hostToken;
            headers.authorization = `Bearer ${hostToken}`;
          }
          if (lastUpstreamEventId) {
            headers["last-event-id"] = lastUpstreamEventId;
          }
          const response = await fetch(`${hostUrl.replace(/\/$/, "")}/events`, {
            headers,
            signal: controller.signal,
          });
          if (response.status === 404 || response.status === 501) {
            // Host sem endpoint global /events; aguarda mais antes de sondar novamente.
            backoffMs = 15_000;
            await Bun.sleep(backoffMs);
            continue;
          }
          if (!response.ok || !response.body) {
            throw new Error(`HTTP ${response.status}`);
          }
          backoffMs = 500;
          if (!hostConnected) {
            hostConnected = true;
            publish("host.connected", { host_url: hostUrl });
          }

          const reader = response.body.getReader();
          const decoder = new TextDecoder();
          let buffer = "";
          let eventType = "";
          let eventId = "";
          let dataLines: string[] = [];

          const dispatchFrame = () => {
            if (!dataLines.length && !eventType) return;
            const rawData = dataLines.join("\n");
            let parsedData: unknown = rawData;
            if (rawData) {
              try { parsedData = JSON.parse(rawData); } catch { parsedData = rawData; }
            }
            const parsedType = eventType
              || (parsedData && typeof parsedData === "object" && typeof (parsedData as Record<string, unknown>).type === "string"
                ? String((parsedData as Record<string, unknown>).type)
                : "host.event");
            const envelope = parsedData && typeof parsedData === "object"
              ? parsedData as Record<string, unknown>
              : undefined;
            const payload = envelope && "data" in envelope && parsedType !== "host.event"
              ? envelope.data
              : parsedData;
            const sessionId = envelope?.sessionId ?? envelope?.session_id;
            if (eventId) lastUpstreamEventId = eventId;
            publish(parsedType, payload, typeof sessionId === "string" ? sessionId : undefined);
            eventType = "";
            eventId = "";
            dataLines = [];
          };

          for (;;) {
            const { done, value } = await reader.read();
            if (done) break;
            buffer += decoder.decode(value, { stream: true });
            let nl: number;
            while ((nl = buffer.indexOf("\n")) !== -1) {
              const rawLine = buffer.slice(0, nl);
              buffer = buffer.slice(nl + 1);
              const line = rawLine.endsWith("\r") ? rawLine.slice(0, -1) : rawLine;
              if (line === "") {
                dispatchFrame();
                continue;
              }
              if (line.startsWith(":")) continue;
              if (line.startsWith("event:")) eventType = line.slice(6).trim();
              else if (line.startsWith("id:")) eventId = line.slice(3).trim();
              else if (line.startsWith("data:")) dataLines.push(line.slice(5).trimStart());
            }
          }
        } catch {
          if (closing || controller.signal.aborted) break;
          // Host caiu/reiniciou: limpa o endpoint e tenta redescobrir ou relançar.
          forgetHost();
          await ensureHost();
        } finally {
          if (upstreamAbort === controller) upstreamAbort = null;
        }
        if (closing || !started) break;
        await Bun.sleep(backoffMs);
        backoffMs = Math.min(10_000, backoffMs * 2);
      }
      upstreamRunning = false;
    })();
  };

  const hostHeaders = (sourceHeaders?: Headers): Headers => {
    const out = new Headers();
    sourceHeaders?.forEach((value, key) => {
      if (!HOP_BY_HOP_AND_BROWSER_ORIGIN.has(key.toLowerCase())) {
        out.set(key, value);
      }
    });
    if (hostToken) {
      out.set("x-novidia-host-token", hostToken);
      out.set("authorization", `Bearer ${hostToken}`);
    }
    return out;
  };

  const forgetHost = () => {
    hostConnected = false;
    hostUrl = null;
    hostToken = null;
  };

  const forwardToHost = async (request: Request, url: URL): Promise<Response> => {
    const hasBody = request.method !== "GET" && request.method !== "HEAD";
    const body = hasBody ? await request.arrayBuffer() : undefined;
    const send = (baseUrl: string) => {
      const targetPath = url.pathname.slice("/api".length);
      const targetUrl = `${baseUrl.replace(/\/$/, "")}${targetPath}${url.search}`;
      return fetch(targetUrl, {
        method: request.method,
        headers: hostHeaders(request.headers),
        body,
        signal: request.signal,
        redirect: "manual",
      });
    };
    const respond = (upstream: Response) => {
      const outHeaders = new Headers(upstream.headers);
      outHeaders.delete("transfer-encoding");
      outHeaders.delete("content-length");
      return new Response(upstream.body, {
        status: upstream.status,
        statusText: upstream.statusText,
        headers: outHeaders,
      });
    };
    const unavailable = (error: unknown) => Response.json(
      { error: { message: error instanceof Error ? error.message : String(error), code: "host_proxy_error" } },
      { status: 502, headers: { "cache-control": "no-store" } },
    );

    if (!hostUrl) {
      await ensureHost();
    }
    if (!hostUrl) {
      return Response.json(
        { error: { message: "Host Rust local indisponível.", code: "host_unavailable" } },
        { status: 503, headers: { "cache-control": "no-store" } },
      );
    }
    try {
      return respond(await send(hostUrl));
    } catch (error) {
      // O host pode ter reiniciado: esquece o endpoint morto, redescobre/relança
      // e tenta a mesma requisição uma vez no host novo.
      forgetHost();
      if (!(await ensureHost()) || !hostUrl) return unavailable(error);
      try {
        return respond(await send(hostUrl));
      } catch (retryError) {
        forgetHost();
        return unavailable(retryError);
      }
    }
  };

  const stopTerminalWatcherIfIdle = (terminalId: string) => {
    const watcher = terminalWatchers.get(terminalId);
    if (!watcher || watcher.subscribers.size > 0) return;
    watcher.stopped = true;
    if (watcher.timer) clearTimeout(watcher.timer);
    terminalWatchers.delete(terminalId);
  };

  const pollTerminal = async (watcher: TerminalWatcher) => {
    if (watcher.stopped || closing || !hostUrl) return;
    try {
      const res = await fetch(
        `${hostUrl.replace(/\/$/, "")}/terminals/${encodeURIComponent(watcher.terminalId)}/output?since=${watcher.lastSeq}`,
        {
          headers: hostHeaders(),
          signal: AbortSignal.timeout(2_000),
        },
      );
      if (res.ok) {
        const data = await res.json() as {
          seq?: number;
          chunks?: unknown[];
          screen?: unknown;
          status?: string;
        };
        const nextSeq = typeof data.seq === "number" ? data.seq : watcher.lastSeq;
        const hasChunks = Array.isArray(data.chunks) && data.chunks.length > 0;
        const statusChanged = typeof data.status === "string" && data.status !== watcher.lastStatus;
        if (nextSeq > watcher.lastSeq || hasChunks || statusChanged || watcher.lastStatus === null) {
          watcher.lastSeq = nextSeq;
          if (typeof data.status === "string") watcher.lastStatus = data.status;
          const payload = JSON.stringify({
            type: "terminal.output",
            terminalId: watcher.terminalId,
            ...data,
          });
          for (const ws of [...watcher.subscribers]) {
            try { ws.send(payload); } catch { /* socket encerrado */ }
          }
        }
        if (data.status === "exited" || data.status === "closed") {
          watcher.stopped = true;
          terminalWatchers.delete(watcher.terminalId);
          return;
        }
      } else if (res.status === 404) {
        const payload = JSON.stringify({
          type: "terminal.error",
          terminalId: watcher.terminalId,
          error: "Terminal não encontrado.",
        });
        for (const ws of [...watcher.subscribers]) {
          try { ws.send(payload); } catch {}
        }
        watcher.stopped = true;
        terminalWatchers.delete(watcher.terminalId);
        return;
      }
    } catch {
      // Mantém tentativa enquanto houver inscritos.
    }
    if (!watcher.stopped && !closing && watcher.subscribers.size > 0) {
      watcher.timer = setTimeout(() => {
        void pollTerminal(watcher);
      }, TERMINAL_POLL_INTERVAL_MS);
      (watcher.timer as { unref?: () => void }).unref?.();
    }
  };

  const subscribeTerminal = (ws: ServerWebSocket<BackendWsData>, terminalId: string, since?: number) => {
    if (!terminalId) return;
    ws.data.subscribedTerminals.add(terminalId);
    let watcher = terminalWatchers.get(terminalId);
    if (!watcher) {
      watcher = {
        terminalId,
        subscribers: new Set([ws]),
        lastSeq: typeof since === "number" && Number.isFinite(since) && since >= 0 ? Math.floor(since) : 0,
        lastStatus: null,
        stopped: false,
      };
      terminalWatchers.set(terminalId, watcher);
      void pollTerminal(watcher);
    } else {
      watcher.subscribers.add(ws);
      if (typeof since === "number" && Number.isFinite(since) && since < watcher.lastSeq) {
        watcher.lastSeq = Math.max(0, Math.floor(since));
      }
      watcher.lastStatus = null;
      if (!watcher.timer) void pollTerminal(watcher);
    }
  };

  const unsubscribeTerminal = (ws: ServerWebSocket<BackendWsData>, terminalId: string) => {
    ws.data.subscribedTerminals.delete(terminalId);
    const watcher = terminalWatchers.get(terminalId);
    if (!watcher) return;
    watcher.subscribers.delete(ws);
    stopTerminalWatcherIfIdle(terminalId);
  };

  const sendTerminalCommand = async (
    ws: ServerWebSocket<BackendWsData>,
    terminalId: string,
    action: "input" | "resize",
    body: Record<string, unknown>,
  ) => {
    if (!hostUrl) {
      ws.send(JSON.stringify({ type: "terminal.error", terminalId, error: "Host Rust indisponível." }));
      return;
    }
    try {
      const res = await fetch(
        `${hostUrl.replace(/\/$/, "")}/terminals/${encodeURIComponent(terminalId)}/${action}`,
        {
          method: "POST",
          headers: (() => {
            const h = hostHeaders();
            h.set("content-type", "application/json");
            return h;
          })(),
          body: JSON.stringify(body),
          signal: AbortSignal.timeout(5_000),
        },
      );
      if (!res.ok) {
        ws.send(JSON.stringify({ type: "terminal.error", terminalId, action, error: `HTTP ${res.status}` }));
        return;
      }
      const ack = await res.json().catch(() => ({ ok: true }));
      ws.send(JSON.stringify({ type: "terminal.ack", action, terminalId, ...ack }));
    } catch (error) {
      ws.send(JSON.stringify({
        type: "terminal.error",
        terminalId,
        action,
        error: error instanceof Error ? error.message : String(error),
      }));
    }
  };

  const websocket = {
    open(ws: ServerWebSocket<BackendWsData>) {
      const wasZero = totalClients() === 0;
      wsClients.add(ws);
      ensureSnapshotLoop();
      if (wasZero) void emitSnapshots(true);
      else void emitSnapshots(true);
    },
    message(ws: ServerWebSocket<BackendWsData>, raw: string | Buffer) {
      let msg: Record<string, unknown>;
      try {
        const text = typeof raw === "string" ? raw : new TextDecoder().decode(raw);
        msg = JSON.parse(text) as Record<string, unknown>;
      } catch {
        ws.send(JSON.stringify({ type: "error", error: "JSON inválido." }));
        return;
      }
      const type = String(msg?.type ?? "");
      if (type === "ping") {
        ws.send(JSON.stringify({ type: "pong" }));
        return;
      }
      if (type === "terminal.subscribe" && typeof msg.terminalId === "string") {
        subscribeTerminal(ws, msg.terminalId, typeof msg.since === "number" ? msg.since : undefined);
        return;
      }
      if (type === "terminal.unsubscribe" && typeof msg.terminalId === "string") {
        unsubscribeTerminal(ws, msg.terminalId);
        return;
      }
      if (type === "terminal.input" && typeof msg.terminalId === "string") {
        void sendTerminalCommand(ws, msg.terminalId, "input", {
          data: typeof msg.data === "string" ? msg.data : "",
        });
        return;
      }
      if (type === "terminal.resize" && typeof msg.terminalId === "string") {
        void sendTerminalCommand(ws, msg.terminalId, "resize", {
          cols: Number(msg.cols) || 80,
          rows: Number(msg.rows) || 24,
        });
      }
    },
    close(ws: ServerWebSocket<BackendWsData>) {
      wsClients.delete(ws);
      for (const terminalId of [...ws.data.subscribedTerminals]) {
        unsubscribeTerminal(ws, terminalId);
      }
      stopSnapshotLoopIfIdle();
    },
  };

  const upgradeWs = (request: Request, server: Server<BackendWsData>): boolean => {
    return server.upgrade(request, {
      data: {
        clientId: crypto.randomUUID(),
        subscribedTerminals: new Set<string>(),
      },
    });
  };

  const handleEventsSse = (request: Request, url: URL): Response => {
    const encoder = new TextEncoder();
    const rawHeader = request.headers.get("last-event-id");
    const rawQuery = url.searchParams.get("lastEventId") ?? url.searchParams.get("last_event_id");
    const rawLastId = rawHeader ?? rawQuery;
    const afterId = rawLastId !== null && /^\d+$/.test(rawLastId.trim()) ? Number(rawLastId.trim()) : null;

    let cleanup: (() => void) | undefined;
    const body = new ReadableStream<Uint8Array>({
      start(controller) {
        let closed = false;
        let heartbeat: ReturnType<typeof setInterval> | undefined;
        let listener: ((event: RealtimeBusEvent) => void) | undefined;

        const finishStream = () => {
          if (closed) return;
          closed = true;
          if (heartbeat) clearInterval(heartbeat);
          if (listener) sseSubscribers.delete(listener);
          request.signal.removeEventListener("abort", finishStream);
          stopSnapshotLoopIfIdle();
          try { controller.close(); } catch { /* já fechado */ }
        };
        cleanup = finishStream;

        const write = (text: string) => {
          if (closed) return false;
          try {
            controller.enqueue(encoder.encode(text));
            return true;
          } catch {
            finishStream();
            return false;
          }
        };

        const formatEvent = (event: RealtimeBusEvent) =>
          `id: ${event.id}\nevent: ${event.type}\ndata: ${JSON.stringify(event)}\n\n`;

        write(": connected\n\n");
        if (afterId !== null) {
          for (const buffered of replayAfter(afterId)) {
            if (!write(formatEvent(buffered))) return;
          }
        }

        listener = event => {
          write(formatEvent(event));
        };
        sseSubscribers.add(listener);
        ensureSnapshotLoop();
        if (afterId === null) {
          void emitSnapshots(true);
        }

        heartbeat = setInterval(() => {
          write(": keepalive\n\n");
        }, heartbeatIntervalMs);
        (heartbeat as { unref?: () => void }).unref?.();
        request.signal.addEventListener("abort", finishStream, { once: true });
        if (request.signal.aborted) finishStream();
      },
      cancel() {
        cleanup?.();
      },
    });
    return new Response(body, { headers: streamHeaders });
  };

  const handleRequest = async (request: Request): Promise<Response | null> => {
    const url = new URL(request.url);
    const { pathname } = url;

    if (request.method === "GET" && pathname === "/api/backend/info") {
      return Response.json(info(), { headers: { "cache-control": "no-store" } });
    }

    if (request.method === "GET" && pathname === "/api/update/status") {
      const force = url.searchParams.get("force") === "1" || url.searchParams.get("force") === "true";
      const status = await checkForUpdate({ force, novidiaHome, currentVersion: version });
      if (status.updateAvailable) {
        publish("backend.update", status);
      }
      return Response.json(status, { headers: { "cache-control": "no-store" } });
    }

    if (request.method === "POST" && pathname === "/api/update/apply") {
      const reqOrigin = request.headers.get("origin");
      const contentType = request.headers.get("content-type")?.split(";")[0]?.trim() ?? "";
      if ((reqOrigin !== null && !isLoopbackOrigin(reqOrigin)) || contentType !== "application/json") {
        return Response.json(
          { ok: false, error: "Acesso restrito ao host local (Origin/Content-Type inválido)." },
          { status: 403, headers: { "cache-control": "no-store" } },
        );
      }
      let requestedTag: string | undefined;
      try {
        const text = await request.text();
        if (text.trim()) {
          const parsed = JSON.parse(text) as { tag?: unknown };
          if (typeof parsed?.tag === "string" && parsed.tag.trim()) {
            requestedTag = parsed.tag.trim();
          }
        }
      } catch {
        return Response.json(
          { ok: false, error: "Payload inválido." },
          { status: 400, headers: { "cache-control": "no-store" } },
        );
      }

      if (!requestedTag) {
        const status = await checkForUpdate({ force: true, novidiaHome, currentVersion: version });
        if (!status.updateAvailable || !status.tag) {
          return Response.json(
            {
              ok: false,
              from: version,
              to: status.latest ?? version,
              restartRequired: false,
              error: status.error ?? "Nenhuma atualização disponível.",
            },
            { status: status.error ? 502 : 200, headers: { "cache-control": "no-store" } },
          );
        }
        requestedTag = status.tag;
      }

      const result = await applyBackendUpdate({
        tag: requestedTag,
        novidiaHome,
        currentVersion: version,
      });
      if (result.ok && options.onRestart) {
        setTimeout(() => options.onRestart?.(), 50);
      }
      return Response.json(result, {
        status: result.ok ? 200 : 400,
        headers: { "cache-control": "no-store" },
      });
    }

    if (request.method === "GET" && pathname === "/api/events") {
      return handleEventsSse(request, url);
    }

    if (pathname === "/api/projects") {
      if (request.method === "GET") {
        const projects = options.state?.listProjects?.() ?? [];
        return Response.json({ projects }, { headers: { "cache-control": "no-store" } });
      }
      if (request.method === "POST") {
        if (!options.state?.upsertProject) {
          return Response.json({ error: { message: "Persistência indisponível." } }, { status: 503 });
        }
        let body: Record<string, unknown>;
        try {
          const parsed = await request.json();
          if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) throw new Error();
          body = parsed as Record<string, unknown>;
        } catch {
          return Response.json({ error: { message: "Payload de projeto inválido." } }, { status: 400 });
        }
        if (typeof body.path !== "string" || !body.path.trim()) {
          return Response.json({ error: { message: "Informe o caminho do projeto." } }, { status: 400 });
        }
        try {
          const project = options.state.upsertProject({
            name: typeof body.name === "string" ? body.name : undefined,
            path: body.path,
          });
          const projects = options.state.listProjects();
          publish("project.changed", { action: "upsert", project, projects });
          return Response.json({ project, projects }, { status: 201, headers: { "cache-control": "no-store" } });
        } catch (error) {
          return Response.json(
            { error: { message: error instanceof Error ? error.message : String(error) } },
            { status: 400 },
          );
        }
      }
    }

    const projectTouchMatch = request.method === "POST"
      ? pathname.match(/^\/api\/projects\/([^/]+)\/touch$/)
      : null;
    if (projectTouchMatch) {
      const id = decodeURIComponent(projectTouchMatch[1]);
      const project = options.state?.touchProject?.(id) ?? null;
      if (!project) {
        return Response.json({ error: { message: "Projeto não encontrado." } }, { status: 404 });
      }
      const projects = options.state?.listProjects?.() ?? [];
      publish("project.changed", { action: "touch", project, projects });
      return Response.json({ project, projects }, { headers: { "cache-control": "no-store" } });
    }

    const projectDeleteMatch = request.method === "DELETE"
      ? pathname.match(/^\/api\/projects\/([^/]+)$/)
      : null;
    if (projectDeleteMatch) {
      const id = decodeURIComponent(projectDeleteMatch[1]);
      const removed = options.state?.removeProject?.(id) ?? false;
      if (!removed) {
        return Response.json({ error: { message: "Projeto não encontrado." } }, { status: 404 });
      }
      const projects = options.state?.listProjects?.() ?? [];
      publish("project.changed", { action: "remove", id, projects });
      return Response.json({ ok: true, projects }, { headers: { "cache-control": "no-store" } });
    }

    if (isHostProxyPath(pathname)) {
      return await forwardToHost(request, url);
    }

    return null;
  };

  const start = async (startOpts?: { url?: string; pid?: number }) => {
    if (startOpts?.url) publicUrl = startOpts.url;
    if (startOpts?.pid) ownedPid = startOpts.pid;
    version = options.version ?? await readPackageVersion();
    started = true;
    await ensureHost();
    await writeBackendFile();
    if (hostUrl) {
      startUpstreamEventsLoop();
    }
    if (resolveAutoUpdateMode() !== "off") {
      void runBackgroundUpdateCheck();
      const intervalMs = options.updateCheckIntervalMs ?? UPDATE_CACHE_TTL_MS;
      updateTimer = setInterval(() => {
        void runBackgroundUpdateCheck();
      }, intervalMs);
      (updateTimer as { unref?: () => void }).unref?.();
    }
    return info();
  };

  const close = async (opts?: { keepBackendFile?: boolean }) => {
    closing = true;
    started = false;
    if (updateTimer) {
      clearInterval(updateTimer);
      updateTimer = undefined;
    }
    if (snapshotTimer) {
      clearInterval(snapshotTimer);
      snapshotTimer = undefined;
    }
    if (pendingSnapshotTimer) {
      clearTimeout(pendingSnapshotTimer);
      pendingSnapshotTimer = undefined;
    }
    if (upstreamAbort) {
      upstreamAbort.abort();
      upstreamAbort = null;
    }
    for (const watcher of terminalWatchers.values()) {
      watcher.stopped = true;
      if (watcher.timer) clearTimeout(watcher.timer);
    }
    terminalWatchers.clear();
    sseSubscribers.clear();
    for (const ws of [...wsClients]) {
      try { ws.close(); } catch {}
    }
    wsClients.clear();

    if (managedHost) {
      const child = managedHost;
      managedHost = null;
      try {
        await fetch(`${child.url}/host/shutdown`, {
          method: "POST",
          headers: {
            "x-novidia-host-token": child.token,
            authorization: `Bearer ${child.token}`,
          },
          signal: AbortSignal.timeout(1_500),
        });
      } catch {
        // Segue para encerramento por stdin/sinal.
      }
      try { child.stdin?.end?.(); } catch {}
      try { child.proc.kill("SIGTERM"); } catch {}
      const outcome = await Promise.race([
        child.proc.exited.then(() => "exited" as const),
        Bun.sleep(3_000).then(() => "timeout" as const),
      ]);
      if (outcome === "timeout") {
        try { child.proc.kill("SIGKILL"); } catch {}
        await child.proc.exited.catch(() => {});
      }
    }

    if (!opts?.keepBackendFile) {
      await removeBackendFileIfOwned();
    }
  };

  return {
    start,
    close,
    info,
    publish,
    scheduleSnapshotPush,
    handleRequest,
    upgradeWs,
    websocket,
    ensureHost,
    getHostEndpoint: () => (hostUrl ? { url: hostUrl, token: hostToken } : null),
  };
}

export type BackendHub = ReturnType<typeof createBackendHub>;
