import { existsSync } from "node:fs";
import { readFile } from "node:fs/promises";
import { homedir } from "node:os";
import { basename, join, resolve } from "node:path";

export const DEFAULT_BACKEND_URL = "http://127.0.0.1:8788";

export type ApprovalMode = "normal" | "accept_edits" | "yolo";

export const APPROVAL_MODE_ORDER: readonly ApprovalMode[] = [
  "normal",
  "accept_edits",
  "yolo",
];

export type ApprovalDecision = "approve" | "allow_session" | "deny";

export interface SkillCommandInfo {
  name: string;
  description: string;
  user_invocable: boolean;
}

export type SessionState =
  | "idle"
  | "running"
  | "waiting_approval"
  | "cancelled"
  | "completed"
  | "failed";

export interface BackendInfo {
  url: string;
  pid: number;
  host_url: string | null;
  host_connected: boolean;
  version: string;
  started_at: string;
}

export interface ProjectRecord {
  id: string;
  name: string;
  path: string;
  last_opened_at?: string;
}

export interface ToolSummary {
  humanTitle?: string;
  humanDescription?: string;
  human_title?: string;
  human_description?: string;
  target?: string | null;
  riskLevel?: string;
  risk_level?: string;
  diffStats?: [number, number] | null;
  diff_stats?: [number, number] | null;
}

export interface MessageBlock {
  type: "text" | "reasoning" | "tool_call" | "tool_result";
  text?: string;
  callId?: string;
  call_id?: string;
  name?: string;
  arguments?: unknown;
  summary?: ToolSummary | null;
  content?: string;
  isError?: boolean;
  is_error?: boolean;
}

export interface SessionMessage {
  id: string;
  role: string;
  text: string;
  createdAt?: string;
  created_at?: string;
  blocks?: MessageBlock[];
}

export interface PendingApproval {
  id: string;
  tool: string;
  arguments: unknown;
  createdAt?: string;
  created_at?: string;
  sessionId?: string | null;
  session_id?: string | null;
  callId?: string | null;
  call_id?: string | null;
  humanTitle?: string | null;
  human_title?: string | null;
  humanDescription?: string | null;
  human_description?: string | null;
  target?: string | null;
  riskLevel?: string | null;
  risk_level?: string | null;
  diffStats?: [number, number] | null;
  diff_stats?: [number, number] | null;
}

export interface SessionSummary {
  id: string;
  title: string;
  model: string | null;
  workspace: string | null;
  state: SessionState;
  pinned?: boolean;
  archived?: boolean;
  createdAt?: string;
  created_at?: string;
  updatedAt?: string;
  updated_at?: string;
  messageCount?: number;
  message_count?: number;
}

export interface SessionDetail extends SessionSummary {
  messages: SessionMessage[];
  pendingApproval?: PendingApproval | null;
  pending_approval?: PendingApproval | null;
}

export interface FileDiffEntry {
  path: string;
  operation: string;
  added: number;
  removed: number;
  patch: string;
  callId?: string | null;
  call_id?: string | null;
  createdAt?: string;
  created_at?: string;
}

export interface SessionDiffsResponse {
  sessionId?: string;
  session_id?: string;
  diffs: FileDiffEntry[];
  totalAdded?: number;
  total_added?: number;
  totalRemoved?: number;
  total_removed?: number;
}

export interface BtwResponse {
  answer: string;
  model?: string | null;
}

export interface ApprovalOutcome {
  tool: string;
  approvalId?: string | null;
  approval_id?: string | null;
  sessionId?: string | null;
  session_id?: string | null;
  approved: boolean;
  decision?: ApprovalDecision | null;
}

export interface ModelCatalogItem {
  id: string;
  name: string;
  provider: string;
  defaultModel?: boolean;
}

export interface RealtimeEvent {
  id: number | null;
  type: string;
  sessionId?: string;
  data: Record<string, unknown>;
  raw: unknown;
  at?: string;
}

export type SseConnectionStatus =
  | "connecting"
  | "connected"
  | "reconnecting"
  | "disconnected";

export const DEFAULT_MODELS: readonly ModelCatalogItem[] = [
  { id: "orchestrator", name: "Orchestrator", provider: "novidia", defaultModel: true },
  { id: "z-ai/glm-5.3-flash", name: "GLM 5.3 Flash", provider: "z-ai" },
  { id: "minimaxai/minimax-m3.1-flash", name: "MiniMax M3.1 Flash", provider: "minimaxai" },
  { id: "thinkingmachines/inkling-2-mini", name: "Inkling 2 Mini", provider: "thinkingmachines" },
  { id: "moonshotai/kimi-k3.1-pro", name: "Kimi K3.1 Pro", provider: "moonshotai" },
];

const MODEL_ALIASES: Record<string, string> = {
  orch: "orchestrator",
  orchestrator: "orchestrator",
  auto: "orchestrator",
  glm: "z-ai/glm-5.3-flash",
  "glm-5.3": "z-ai/glm-5.3-flash",
  minimax: "minimaxai/minimax-m3.1-flash",
  "minimax-m3.1": "minimaxai/minimax-m3.1-flash",
  inkling: "thinkingmachines/inkling-2-mini",
  "inkling-2": "thinkingmachines/inkling-2-mini",
  kimi: "moonshotai/kimi-k3.1-pro",
  "kimi-k3.1": "moonshotai/kimi-k3.1-pro",
};

export function resolveModelAlias(input: string): string {
  const trimmed = input.trim();
  const key = trimmed.toLowerCase();
  return MODEL_ALIASES[key] ?? trimmed;
}

export function nextApprovalMode(current: ApprovalMode): ApprovalMode {
  const idx = APPROVAL_MODE_ORDER.indexOf(current);
  if (idx === -1) return "normal";
  return APPROVAL_MODE_ORDER[(idx + 1) % APPROVAL_MODE_ORDER.length]!;
}

export function normalizeApprovalMode(value: unknown): ApprovalMode | null {
  if (typeof value !== "string") return null;
  const normalized = value.trim().toLowerCase().replace(/-/g, "_");
  if (normalized === "normal" || normalized === "manual") return "normal";
  if (normalized === "accept_edits" || normalized === "acceptedits") return "accept_edits";
  if (normalized === "yolo" || normalized === "auto") return "yolo";
  return null;
}

export function resolveNovidiaHome(override?: string): string {
  const custom = override?.trim() || process.env.NOVIDIA_HOME?.trim();
  if (custom) return resolve(custom);
  return join(homedir(), ".novidia");
}

export function resolveBackendFilePath(novidiaHome?: string): string {
  return join(resolveNovidiaHome(novidiaHome), "backend.json");
}

export function isLoopbackHttpUrl(rawUrl: string): boolean {
  try {
    const parsed = new URL(rawUrl);
    return (
      (parsed.protocol === "http:" || parsed.protocol === "https:") &&
      ["127.0.0.1", "localhost", "::1", "[::1]"].includes(parsed.hostname)
    );
  } catch {
    return false;
  }
}

function normalizeBaseUrl(url: string): string {
  return url.trim().replace(/\/+$/, "");
}

export async function readBackendFile(
  filePath = resolveBackendFilePath(),
): Promise<{ url: string; pid?: number } | null> {
  try {
    const raw = await readFile(filePath, "utf8");
    const parsed = JSON.parse(raw) as { url?: unknown; pid?: unknown };
    if (typeof parsed?.url !== "string" || !isLoopbackHttpUrl(parsed.url)) {
      return null;
    }
    return {
      url: normalizeBaseUrl(parsed.url),
      pid: typeof parsed.pid === "number" ? parsed.pid : undefined,
    };
  } catch {
    return null;
  }
}

export interface DiscoverBackendOptions {
  backendUrl?: string;
  defaultUrl?: string;
  novidiaHome?: string;
  backendFilePath?: string;
  autoSpawn?: boolean;
  spawnTimeoutMs?: number;
  pollIntervalMs?: number;
  repoRoot?: string;
  fetchImpl?: typeof fetch;
  spawnBackend?: (repoRoot: string) => void | Promise<void>;
}

export interface DiscoveredBackend {
  url: string;
  info: BackendInfo;
  spawned: boolean;
}

export async function probeBackend(
  baseUrl: string,
  fetchImpl: typeof fetch = fetch,
  timeoutMs = 1_500,
): Promise<BackendInfo | null> {
  const cleanUrl = normalizeBaseUrl(baseUrl);
  try {
    const res = await fetchImpl(`${cleanUrl}/api/backend/info`, {
      signal: AbortSignal.timeout(timeoutMs),
    });
    if (res.ok) {
      const data = (await res.json()) as Partial<BackendInfo>;
      return {
        url: typeof data.url === "string" && data.url ? normalizeBaseUrl(data.url) : cleanUrl,
        pid: typeof data.pid === "number" ? data.pid : 0,
        host_url: typeof data.host_url === "string" ? data.host_url : null,
        host_connected: Boolean(data.host_connected),
        version: typeof data.version === "string" ? data.version : "0.1.0",
        started_at: typeof data.started_at === "string" ? data.started_at : "",
      };
    }
  } catch {
    // Fallback to /v1/models check below.
  }

  try {
    const res = await fetchImpl(`${cleanUrl}/v1/models`, {
      signal: AbortSignal.timeout(timeoutMs),
    });
    if (res.ok) {
      return {
        url: cleanUrl,
        pid: 0,
        host_url: null,
        host_connected: false,
        version: "0.1.0",
        started_at: "",
      };
    }
  } catch {
    // Backend unavailable.
  }
  return null;
}

function defaultSpawnBackend(repoRoot: string): void {
  const proc = Bun.spawn(["bun", "src/cli.ts", "serve"], {
    cwd: repoRoot,
    stdin: "ignore",
    stdout: "ignore",
    stderr: "ignore",
    detached: true,
  });
  proc.unref();
}

export function resolveBackendRepoRoot(override?: string): string {
  if (override?.trim()) return resolve(override.trim());

  const envBackendDir = process.env.NOVIDIA_BACKEND_DIR?.trim();
  if (envBackendDir && existsSync(join(resolve(envBackendDir), "src", "cli.ts"))) {
    return resolve(envBackendDir);
  }

  const localRepoRoot = resolve(import.meta.dir, "../..");
  if (existsSync(join(localRepoRoot, "src", "cli.ts"))) {
    return localRepoRoot;
  }

  const xdgData = process.env.XDG_DATA_HOME?.trim() || join(homedir(), ".local", "share");
  const installedBackend = join(xdgData, "novidia", "backend");
  if (existsSync(join(installedBackend, "src", "cli.ts"))) {
    return installedBackend;
  }

  return localRepoRoot;
}

export async function discoverOrSpawnBackend(
  options: DiscoverBackendOptions = {},
): Promise<DiscoveredBackend> {
  const fetchImpl = options.fetchImpl ?? fetch;
  const backendFilePath =
    options.backendFilePath ?? resolveBackendFilePath(options.novidiaHome);
  const envUrl =
    options.backendUrl?.trim() ||
    process.env.NOVIDIA_BACKEND_URL?.trim() ||
    process.env.PLAYGROUND_ORIGIN?.trim() ||
    "";

  const defaultUrl = normalizeBaseUrl(options.defaultUrl ?? DEFAULT_BACKEND_URL);
  const candidateUrls: string[] = [];
  if (envUrl) candidateUrls.push(normalizeBaseUrl(envUrl));
  const fileEntry = await readBackendFile(backendFilePath);
  if (fileEntry && !candidateUrls.includes(fileEntry.url)) {
    candidateUrls.push(fileEntry.url);
  }
  if (defaultUrl && !candidateUrls.includes(defaultUrl)) {
    candidateUrls.push(defaultUrl);
  }

  for (const url of candidateUrls) {
    const info = await probeBackend(url, fetchImpl);
    if (info) {
      return { url, info, spawned: false };
    }
  }

  const allowSpawn =
    options.autoSpawn !== false &&
    (!envUrl || isLoopbackHttpUrl(envUrl));
  if (!allowSpawn) {
    throw new Error(
      `Novidia backend is not reachable at ${candidateUrls[0] ?? DEFAULT_BACKEND_URL}.`,
    );
  }

  const repoRoot = resolveBackendRepoRoot(options.repoRoot);
  const spawnFn = options.spawnBackend ?? defaultSpawnBackend;
  await spawnFn(repoRoot);

  const timeoutMs = options.spawnTimeoutMs ?? 20_000;
  const pollMs = options.pollIntervalMs ?? 250;
  const deadline = Date.now() + timeoutMs;

  while (Date.now() < deadline) {
    const latestFile = await readBackendFile(backendFilePath);
    const probeTargets = new Set<string>(candidateUrls);
    if (latestFile) probeTargets.add(latestFile.url);

    for (const url of probeTargets) {
      const info = await probeBackend(url, fetchImpl, 1_000);
      if (info) {
        return { url, info, spawned: true };
      }
    }
    await Bun.sleep(pollMs);
  }

  throw new Error(
    `Timed out waiting ${Math.round(timeoutMs / 1000)}s for Novidia backend to start.`,
  );
}

/**
 * Incremental SSE frame parser that handles both `RealtimeBusEvent` envelopes
 * from `/api/events` and direct `HostEvent`/`SessionEvent` frames.
 */
export class SseFrameParser {
  private buffer = "";
  private eventType = "";
  private eventId = "";
  private dataLines: string[] = [];

  feed(chunk: string): RealtimeEvent[] {
    this.buffer += chunk;
    const events: RealtimeEvent[] = [];
    let nl: number;
    while ((nl = this.buffer.indexOf("\n")) !== -1) {
      const rawLine = this.buffer.slice(0, nl);
      this.buffer = this.buffer.slice(nl + 1);
      const line = rawLine.endsWith("\r") ? rawLine.slice(0, -1) : rawLine;
      if (line === "") {
        const parsed = this.flush();
        if (parsed) events.push(parsed);
        continue;
      }
      if (line.startsWith(":")) continue;
      if (line.startsWith("event:")) {
        this.eventType = line.slice(6).trim();
      } else if (line.startsWith("id:")) {
        this.eventId = line.slice(3).trim();
      } else if (line.startsWith("data:")) {
        this.dataLines.push(line.slice(5).trimStart());
      }
    }
    return events;
  }

  flush(): RealtimeEvent | null {
    if (!this.dataLines.length && !this.eventType) return null;
    const rawData = this.dataLines.join("\n");
    const frameEventType = this.eventType;
    const frameEventId = this.eventId;
    this.eventType = "";
    this.eventId = "";
    this.dataLines = [];

    let parsed: unknown = rawData;
    if (rawData) {
      try {
        parsed = JSON.parse(rawData);
      } catch {
        parsed = rawData;
      }
    }

    const obj =
      parsed && typeof parsed === "object" && !Array.isArray(parsed)
        ? (parsed as Record<string, unknown>)
        : null;

    const resolvedType =
      frameEventType ||
      (typeof obj?.type === "string" ? obj.type : "") ||
      "message";

    let numericId: number | null = null;
    if (frameEventId && /^\d+$/.test(frameEventId)) {
      numericId = Number(frameEventId);
    } else if (typeof obj?.id === "number" && Number.isFinite(obj.id)) {
      numericId = obj.id;
    }

    let payloadObj: Record<string, unknown> = {};
    if (obj && "data" in obj && obj.data && typeof obj.data === "object" && !Array.isArray(obj.data)) {
      payloadObj = obj.data as Record<string, unknown>;
    } else if (obj) {
      payloadObj = obj;
    } else if (typeof parsed === "string" && parsed.length > 0) {
      payloadObj = { text: parsed };
    }

    const sessionId =
      typeof obj?.sessionId === "string"
        ? obj.sessionId
        : typeof obj?.session_id === "string"
          ? obj.session_id
          : typeof payloadObj.sessionId === "string"
            ? payloadObj.sessionId
            : typeof payloadObj.session_id === "string"
              ? payloadObj.session_id
              : undefined;

    const at =
      typeof obj?.at === "string"
        ? obj.at
        : typeof obj?.createdAt === "string"
          ? obj.createdAt
          : undefined;

    return {
      id: numericId,
      type: resolvedType,
      sessionId,
      data: payloadObj,
      raw: parsed,
      at,
    };
  }
}

export interface BackendClientOptions {
  baseUrl: string;
  fetchImpl?: typeof fetch;
  reconnectBaseMs?: number;
  reconnectMaxMs?: number;
}

export interface EventSubscriptionHandlers {
  onEvent: (event: RealtimeEvent) => void;
  onStatusChange?: (status: SseConnectionStatus) => void;
  onConnected?: () => void;
  onError?: (error: Error) => void;
  initialLastEventId?: number | null;
}

export interface EventSubscription {
  close(): void;
  readonly lastEventId: number | null;
  readonly status: SseConnectionStatus;
}

export class NovidiaBackendClient {
  readonly baseUrl: string;
  private readonly fetchImpl: typeof fetch;
  private readonly reconnectBaseMs: number;
  private readonly reconnectMaxMs: number;

  constructor(options: BackendClientOptions) {
    this.baseUrl = normalizeBaseUrl(options.baseUrl);
    this.fetchImpl = options.fetchImpl ?? fetch;
    this.reconnectBaseMs = options.reconnectBaseMs ?? 300;
    this.reconnectMaxMs = options.reconnectMaxMs ?? 5_000;
  }

  static async connect(options: DiscoverBackendOptions = {}): Promise<{
    client: NovidiaBackendClient;
    discovered: DiscoveredBackend;
  }> {
    const discovered = await discoverOrSpawnBackend(options);
    const client = new NovidiaBackendClient({
      baseUrl: discovered.url,
      fetchImpl: options.fetchImpl,
    });
    return { client, discovered };
  }

  private async requestJson<T>(
    path: string,
    init?: RequestInit,
  ): Promise<T> {
    const headers = new Headers(init?.headers);
    if (init?.body !== undefined && !headers.has("content-type")) {
      headers.set("content-type", "application/json");
    }
    const res = await this.fetchImpl(`${this.baseUrl}${path}`, {
      ...init,
      headers,
    });
    const text = await res.text();
    let json: any = null;
    if (text) {
      try {
        json = JSON.parse(text);
      } catch {
        json = null;
      }
    }
    if (!res.ok) {
      const msg =
        json?.error?.message ??
        json?.message ??
        (text || `HTTP ${res.status} on ${path}`);
      const err = new Error(String(msg)) as Error & { status?: number; code?: string };
      err.status = res.status;
      if (typeof json?.error?.code === "string") err.code = json.error.code;
      throw err;
    }
    return json as T;
  }

  async getBackendInfo(): Promise<BackendInfo> {
    return this.requestJson<BackendInfo>("/api/backend/info");
  }

  async getBackendState(): Promise<Record<string, unknown>> {
    try {
      return await this.requestJson<Record<string, unknown>>("/api/backend/state");
    } catch {
      return await this.requestJson<Record<string, unknown>>("/dashboard/state");
    }
  }

  async registerProject(projectPath: string, name?: string): Promise<{
    project: ProjectRecord;
    projects: ProjectRecord[];
  } | null> {
    try {
      return await this.requestJson<{ project: ProjectRecord; projects: ProjectRecord[] }>(
        "/api/projects",
        {
          method: "POST",
          body: JSON.stringify({
            path: projectPath,
            name: name ?? (basename(projectPath) || projectPath),
          }),
        },
      );
    } catch (error) {
      const status = (error as { status?: number })?.status;
      // Persistence may be disabled on minimal test servers (503).
      if (status === 503 || status === 404) return null;
      throw error;
    }
  }

  async listProjects(): Promise<ProjectRecord[]> {
    const res = await this.requestJson<{ projects?: ProjectRecord[] }>("/api/projects");
    return Array.isArray(res?.projects) ? res.projects : [];
  }

  async listSkills(workspace?: string): Promise<SkillCommandInfo[]> {
    const query = workspace ? `?root=${encodeURIComponent(workspace)}` : "";
    const response = await this.requestJson<{ skills?: SkillCommandInfo[] }>(`/api/skills${query}`);
    return Array.isArray(response.skills) ? response.skills.filter(
      (skill) => typeof skill?.name === "string" && /^[a-z0-9][a-z0-9-]*$/.test(skill.name) &&
        typeof skill.description === "string" && skill.user_invocable === true,
    ) : [];
  }

  async listSessions(workspace?: string): Promise<SessionSummary[]> {
    const res = await this.requestJson<{ sessions?: SessionSummary[] }>("/api/sessions");
    const sessions = Array.isArray(res?.sessions) ? res.sessions : [];
    if (!workspace) return sessions;
    const normalized = resolve(workspace);
    return sessions.filter((s) => {
      if (!s.workspace) return false;
      try {
        return resolve(s.workspace) === normalized;
      } catch {
        return s.workspace === workspace;
      }
    });
  }

  async createSession(input?: {
    title?: string;
    model?: string;
    workspace?: string;
  }): Promise<SessionDetail> {
    return this.requestJson<SessionDetail>("/api/sessions", {
      method: "POST",
      body: JSON.stringify({
        title: input?.title,
        model: input?.model,
        workspace: input?.workspace,
      }),
    });
  }

  async getSession(id: string): Promise<SessionDetail> {
    return this.requestJson<SessionDetail>(`/api/sessions/${encodeURIComponent(id)}`);
  }

  async updateSession(
    id: string,
    patch: { title?: string; workspace?: string; pinned?: boolean; archived?: boolean },
  ): Promise<SessionSummary> {
    return this.requestJson<SessionSummary>(`/api/sessions/${encodeURIComponent(id)}`, {
      method: "PATCH",
      body: JSON.stringify(patch),
    });
  }

  async nameSessionFromPrompt(session: SessionSummary, detail?: SessionDetail): Promise<SessionSummary> {
    const workspace = session.workspace ? basename(session.workspace) : "";
    const title = session.title?.trim();
    if (title && title !== "Nova sessão" && title !== workspace
      && !(title.startsWith(workspace + " (") && /^\d{1,2}:\d{2}:\d{2}(?:\s+[AP]M)?\)$/i.test(title.slice(workspace.length + 2)))) {
      return session;
    }

    const current = detail ?? await this.getSession(session.id);
    if (current.title !== session.title) return current;
    const text = current.messages.find((message) => message.role === "user" && message.text.trim())?.text;
    const normalized = text?.replace(/\s+/g, " ").replace(/[\x00-\x1f\x7f-\x9f\u202a-\u202e\u2066-\u2069]/g, "").trim();
    if (!normalized) return session;
    const generated = [...normalized].slice(0, 150).join("");
    return generated === title ? session : this.updateSession(session.id, { title: generated });
  }

  async findOrCreateWorkspaceSession(
    workspace: string,
    options?: { sessionId?: string; resume?: boolean; model?: string; title?: string },
  ): Promise<{ session: SessionDetail; resumed: boolean }> {
    if (options?.sessionId) {
      const detail = await this.getSession(options.sessionId);
      return { session: detail, resumed: true };
    }
    if (options?.resume) {
      const matching = await this.listSessions(workspace);
      const sorted = [...matching]
        .filter((s) => !s.archived)
        .sort((a, b) => {
          const ta = Date.parse(a.updatedAt ?? a.updated_at ?? a.createdAt ?? a.created_at ?? "") || 0;
          const tb = Date.parse(b.updatedAt ?? b.updated_at ?? b.createdAt ?? b.created_at ?? "") || 0;
          return tb - ta;
        });
      if (sorted[0]) {
        const detail = await this.getSession(sorted[0].id);
        return { session: detail, resumed: true };
      }
    }
    const created = await this.createSession({
      title: options?.title ?? basename(workspace) ?? "Novidia CLI",
      model: options?.model,
      workspace,
    });
    return { session: created, resumed: false };
  }

  async sendMessage(
    sessionId: string,
    payload: { text: string; model?: string; attachments?: unknown[]; planMode?: boolean },
  ): Promise<{ accepted: boolean; messageId?: string; message_id?: string }> {
    return this.requestJson(`/api/sessions/${encodeURIComponent(sessionId)}/messages`, {
      method: "POST",
      body: JSON.stringify({
        text: payload.text,
        model: payload.model,
        planMode: payload.planMode,
        attachments: payload.attachments ?? [],
      }),
    });
  }

  async cancelSession(sessionId: string): Promise<SessionSummary> {
    return this.requestJson<SessionSummary>(
      `/api/sessions/${encodeURIComponent(sessionId)}/cancel`,
      { method: "POST" },
    );
  }

  async getSessionDiffs(sessionId: string): Promise<SessionDiffsResponse> {
    return this.requestJson<SessionDiffsResponse>(
      `/api/sessions/${encodeURIComponent(sessionId)}/diffs`,
    );
  }

  async askBtw(
    sessionId: string,
    question: string,
    model?: string,
  ): Promise<BtwResponse> {
    return this.requestJson<BtwResponse>(
      `/api/sessions/${encodeURIComponent(sessionId)}/btw`,
      {
        method: "POST",
        body: JSON.stringify({ question, model }),
      },
    );
  }

  async getApprovalMode(): Promise<ApprovalMode> {
    const res = await this.requestJson<{ mode?: string }>("/api/approval-mode");
    return normalizeApprovalMode(res?.mode) ?? "normal";
  }

  async setApprovalMode(mode: ApprovalMode): Promise<ApprovalMode> {
    const res = await this.requestJson<{ mode?: string }>("/api/approval-mode", {
      method: "POST",
      body: JSON.stringify({ mode }),
    });
    return normalizeApprovalMode(res?.mode) ?? mode;
  }

  async cycleApprovalMode(current?: ApprovalMode): Promise<ApprovalMode> {
    const base = current ?? (await this.getApprovalMode());
    return this.setApprovalMode(nextApprovalMode(base));
  }

  async listApprovals(): Promise<PendingApproval[]> {
    const res = await this.requestJson<{ approvals?: PendingApproval[] }>("/api/approvals");
    return Array.isArray(res?.approvals) ? res.approvals : [];
  }

  async resolveApproval(
    id: string,
    decision: ApprovalDecision,
    sessionId?: string | null,
  ): Promise<ApprovalOutcome> {
    return this.requestJson<ApprovalOutcome>(`/api/approvals/${encodeURIComponent(id)}`, {
      method: "POST",
      body: JSON.stringify({
        approvalId: id,
        sessionId: sessionId ?? undefined,
        approved: decision !== "deny",
        decision,
      }),
    });
  }

  async listModels(): Promise<ModelCatalogItem[]> {
    const merged = new Map<string, ModelCatalogItem>();
    for (const model of DEFAULT_MODELS) {
      merged.set(model.id, model);
    }

    try {
      const hostModels = await this.requestJson<{ models?: ModelCatalogItem[] }>("/api/models");
      if (Array.isArray(hostModels?.models)) {
        for (const m of hostModels.models) {
          if (m?.id) merged.set(m.id, m);
        }
      }
    } catch {
      // Host may not be started yet or unreachable; try /v1/models next.
    }

    try {
      const v1 = await this.requestJson<{ data?: Array<{ id?: string; owned_by?: string }> }>("/v1/models");
      if (Array.isArray(v1?.data)) {
        for (const item of v1.data) {
          if (!item?.id) continue;
          if (!merged.has(item.id)) {
            merged.set(item.id, {
              id: item.id,
              name: item.id,
              provider: item.owned_by ?? (item.id.split("/")[0] || "nvidia"),
            });
          }
        }
      }
    } catch {
      // Keep curated defaults.
    }

    return Array.from(merged.values());
  }

  subscribeEvents(handlers: EventSubscriptionHandlers): EventSubscription {
    let closed = false;
    let lastEventId: number | null = handlers.initialLastEventId ?? null;
    let status: SseConnectionStatus = "connecting";
    let activeAbort: AbortController | null = null;

    const setStatus = (next: SseConnectionStatus) => {
      if (status === next) return;
      status = next;
      handlers.onStatusChange?.(next);
    };

    const loop = async () => {
      let backoffMs = this.reconnectBaseMs;
      while (!closed) {
        const controller = new AbortController();
        activeAbort = controller;
        setStatus(lastEventId !== null ? "reconnecting" : "connecting");

        try {
          const headers: Record<string, string> = {
            accept: "text/event-stream",
          };
          if (lastEventId !== null) {
            headers["last-event-id"] = String(lastEventId);
          }

          const res = await this.fetchImpl(`${this.baseUrl}/api/events`, {
            headers,
            signal: controller.signal,
          });
          if (!res.ok || !res.body) {
            throw new Error(`SSE /api/events returned HTTP ${res.status}`);
          }

          backoffMs = this.reconnectBaseMs;
          setStatus("connected");
          handlers.onConnected?.();

          const parser = new SseFrameParser();
          const reader = res.body.getReader();
          const decoder = new TextDecoder();

          for (;;) {
            const { done, value } = await reader.read();
            if (done) break;
            const text = decoder.decode(value, { stream: true });
            const events = parser.feed(text);
            for (const event of events) {
              if (event.id !== null) lastEventId = event.id;
              handlers.onEvent(event);
            }
          }
          const trailing = parser.flush();
          if (trailing) {
            if (trailing.id !== null) lastEventId = trailing.id;
            handlers.onEvent(trailing);
          }
        } catch (error) {
          if (closed || controller.signal.aborted) break;
          handlers.onError?.(
            error instanceof Error ? error : new Error(String(error)),
          );
        } finally {
          if (activeAbort === controller) activeAbort = null;
        }

        if (closed) break;
        setStatus("reconnecting");
        await Bun.sleep(backoffMs);
        backoffMs = Math.min(this.reconnectMaxMs, backoffMs * 2);
      }
      setStatus("disconnected");
    };

    void loop();

    return {
      close() {
        if (closed) return;
        closed = true;
        activeAbort?.abort();
        setStatus("disconnected");
      },
      get lastEventId() {
        return lastEventId;
      },
      get status() {
        return status;
      },
    };
  }
}
