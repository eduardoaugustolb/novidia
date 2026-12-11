import { afterEach, describe, expect, test } from "bun:test";
import { mkdtemp, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import {
  NovidiaBackendClient,
  SseFrameParser,
  discoverOrSpawnBackend,
  nextApprovalMode,
  resolveModelAlias,
  type ApprovalMode,
  type RealtimeEvent,
  type SessionDetail,
} from "../tui/src/backend-client";
import {
  executeSlashCommand,
  matchSlashCommands,
  parseSlashCommand,
  type SlashCommandContext,
} from "../tui/src/commands";
import {
  formatApprovalModeBadge,
  formatApprovalPrompt,
  formatMarkdownHighlights,
  renderMarkdown,
  formatModelLabel,
  formatToolCallCard,
  formatTurnDiffSummary,
  stripAnsi,
  summarizeToolCall,
  toToolInputDisplay,
} from "../tui/src/format";
import { parseCliArgs, runOneShotPrompt } from "../tui/src/index";
import { readWorkspacePreferences, writeWorkspacePreferences } from "../tui/src/workspace-preferences";
import { type Terminal } from "../tui/src/pi-tui";
import {
  MultilineInputState,
  NovidiaTui,
  PasteBurst,
  parseTerminalKey,
  renderStatusHeader,
  splitStdinTokens,
} from "../tui/src/tui";

interface MockBackendState {
  approvalMode: ApprovalMode;
  projects: Array<{ id: string; name: string; path: string }>;
  sessions: Map<string, SessionDetail>;
  approvals: Array<{
    id: string;
    tool: string;
    arguments: unknown;
    sessionId: string;
  }>;
  approvalOutcomes: Array<{ id: string; decision: string; approved: boolean }>;
  rejectApprovals: boolean;
  persistReplyOnly?: boolean;
  sentMessages: Array<{ sessionId: string; text: string; model?: string; planMode?: boolean; attachments?: unknown[] }>;
  cancelledSessions: string[];
  lastEventIdHeaders: Array<string | null>;
}

function createMockBackend() {
  const state: MockBackendState = {
    approvalMode: "normal",
    projects: [],
    sessions: new Map(),
    approvals: [],
    approvalOutcomes: [],
    rejectApprovals: false,
    sentMessages: [],
    cancelledSessions: [],
    lastEventIdHeaders: [],
  };

  let nextEventId = 0;
  const eventLog: Array<{ id: number; type: string; data: unknown; at: string }> = [];
  const sseListeners = new Set<(frame: string) => void>();

  const emitEvent = (type: string, data: unknown) => {
    const ev = {
      id: ++nextEventId,
      type,
      data,
      at: new Date().toISOString(),
    };
    eventLog.push(ev);
    const frame = `id: ${ev.id}\nevent: ${ev.type}\ndata: ${JSON.stringify(ev)}\n\n`;
    for (const listener of [...sseListeners]) {
      listener(frame);
    }
    return ev;
  };

  let sessionSeq = 0;
  const server = Bun.serve({
    hostname: "127.0.0.1",
    port: 0,
    async fetch(req) {
      const url = new URL(req.url);
      const { pathname } = url;

      if (req.method === "GET" && pathname === "/api/backend/info") {
        return Response.json({
          url: server.url.origin,
          pid: process.pid,
          host_url: "http://127.0.0.1:9999",
          host_connected: true,
          version: "0.1.0",
          started_at: "2026-12-08T00:00:00.000Z",
        });
      }

      if (req.method === "GET" && pathname === "/api/backend/state") {
        return Response.json({
          accounts: [{ account: "default", status: "ready" }],
          activeRequests: [],
          orchestrator: {
            config: { strategy: "balanced" },
            summary: { leader: "z-ai/glm-5.3-flash" },
          },
        });
      }

      if (req.method === "GET" && pathname === "/api/skills") {
        return Response.json({ skills: [
          { name: "review", description: "Review a change", enabled: false, user_invocable: true },
          { name: "internal", description: "Internal only", enabled: true, user_invocable: false },
        ] });
      }

      if (req.method === "GET" && pathname === "/api/models") {
        return Response.json({
          models: [
            { id: "orchestrator", name: "Orchestrator", provider: "novidia", defaultModel: true },
            { id: "z-ai/glm-5.3-flash", name: "GLM 5.3 Flash", provider: "z-ai", defaultModel: false },
          ],
        });
      }

      if (pathname === "/api/projects" && req.method === "POST") {
        const body = (await req.json()) as { path: string; name?: string };
        const project = {
          id: `proj-${state.projects.length + 1}`,
          name: body.name ?? "workspace",
          path: body.path,
        };
        state.projects.push(project);
        return Response.json({ project, projects: state.projects }, { status: 201 });
      }

      if (pathname === "/api/sessions" && req.method === "GET") {
        return Response.json({
          sessions: Array.from(state.sessions.values()).map((s) => ({
            id: s.id,
            title: s.title,
            model: s.model,
            workspace: s.workspace,
            state: s.state,
            createdAt: s.createdAt,
            updatedAt: s.updatedAt,
            messageCount: s.messages.length,
          })),
        });
      }

      if (pathname === "/api/sessions" && req.method === "POST") {
        const body = (await req.json()) as {
          title?: string;
          model?: string;
          workspace?: string;
        };
        const id = `sess-${++sessionSeq}`;
        const now = new Date().toISOString();
        const detail: SessionDetail = {
          id,
          title: body.title ?? `Session ${sessionSeq}`,
          model: body.model ?? "orchestrator",
          workspace: body.workspace ?? process.cwd(),
          state: "idle",
          createdAt: now,
          updatedAt: now,
          messageCount: 0,
          messages: [],
          pendingApproval: null,
        };
        state.sessions.set(id, detail);
        emitEvent("session.created", { session: detail });
        return Response.json(detail, { status: 201 });
      }

      const sessMatch = pathname.match(/^\/api\/sessions\/([^/]+)$/);
      if (sessMatch && req.method === "GET") {
        const found = state.sessions.get(decodeURIComponent(sessMatch[1]!));
        if (!found) return Response.json({ error: { message: "Not found" } }, { status: 404 });
        return Response.json(found);
      }

      if (sessMatch && req.method === "PATCH") {
        const found = state.sessions.get(decodeURIComponent(sessMatch[1]!));
        if (!found) return Response.json({ error: "Not found" }, { status: 404 });
        const patch = await req.json() as { title?: string };
        if (patch.title !== undefined) found.title = patch.title;
        return Response.json(found);
      }

      const msgMatch = pathname.match(/^\/api\/sessions\/([^/]+)\/messages$/);
      if (msgMatch && req.method === "POST") {
        const sessionId = decodeURIComponent(msgMatch[1]!);
        const body = (await req.json()) as Omit<MockBackendState["sentMessages"][number], "sessionId">;
        state.sentMessages.push({ ...body, sessionId });
        const sess = state.sessions.get(sessionId);
        if (sess) {
          sess.messages.push({
            id: `m-${sess.messages.length + 1}`,
            role: "user",
            text: body.text,
          });
          sess.state = "running";
        }
        queueMicrotask(() => {
          if (state.persistReplyOnly && sess) {
            sess.messages.push({ id: `m-${sess.messages.length + 1}`, role: "assistant", text: "Resposta salva no histórico." });
          } else {
            emitEvent("assistant.delta", { sessionId, text: `Echo: ${body.text}` });
          }
          emitEvent("agent.done", { sessionId, reason: "EndTurn" });
        });
        return Response.json({ accepted: true, messageId: `msg-${state.sentMessages.length}` });
      }

      const cancelMatch = pathname.match(/^\/api\/sessions\/([^/]+)\/cancel$/);
      if (cancelMatch && req.method === "POST") {
        const sessionId = decodeURIComponent(cancelMatch[1]!);
        state.cancelledSessions.push(sessionId);
        const sess = state.sessions.get(sessionId);
        if (sess) sess.state = "cancelled";
        return Response.json(sess ?? { id: sessionId, state: "cancelled" });
      }

      const btwMatch = pathname.match(/^\/api\/sessions\/([^/]+)\/btw$/);
      if (btwMatch && req.method === "POST") {
        const body = (await req.json()) as { question: string; model?: string };
        return Response.json({
          answer: `Side answer for: ${body.question}`,
          model: body.model ?? "z-ai/glm-5.3-flash",
        });
      }

      const diffMatch = pathname.match(/^\/api\/sessions\/([^/]+)\/diffs$/);
      if (diffMatch && req.method === "GET") {
        const sessionId = decodeURIComponent(diffMatch[1]!);
        return Response.json({
          sessionId,
          diffs: [
            {
              path: "src/app.ts",
              operation: "edit",
              added: 4,
              removed: 1,
              patch: "@@ -1,2 +1,5 @@\n-old\n+new",
              createdAt: "2026-12-08T00:00:00.000Z",
            },
          ],
          totalAdded: 4,
          totalRemoved: 1,
        });
      }

      if (pathname === "/api/approval-mode" && req.method === "GET") {
        return Response.json({ mode: state.approvalMode });
      }

      if (pathname === "/api/approval-mode" && req.method === "POST") {
        const body = (await req.json()) as { mode: ApprovalMode };
        state.approvalMode = body.mode;
        emitEvent("approval.mode_changed", { mode: state.approvalMode });
        return Response.json({ mode: state.approvalMode });
      }

      if (pathname === "/api/approvals" && req.method === "GET") {
        return Response.json({ approvals: state.approvals });
      }

      const approveMatch = pathname.match(/^\/api\/approvals\/([^/]+)$/);
      if (approveMatch && req.method === "POST") {
        if (state.rejectApprovals) return Response.json({ error: "Try again" }, { status: 400 });
        const id = decodeURIComponent(approveMatch[1]!);
        const body = (await req.json()) as {
          decision?: string;
          approved?: boolean;
          sessionId?: string;
        };
        const decision = body.decision ?? (body.approved === false ? "deny" : "approve");
        const approved = decision !== "deny";
        state.approvalOutcomes.push({ id, decision, approved });
        state.approvals = state.approvals.filter((a) => a.id !== id);
        const outcome = {
          tool: "edit_file",
          approvalId: id,
          sessionId: body.sessionId ?? null,
          approved,
          decision,
        };
        emitEvent("approval.resolved", { id, decision, outcome });
        return Response.json(outcome);
      }

      if (pathname === "/api/events" && req.method === "GET") {
        const rawLastId = req.headers.get("last-event-id");
        state.lastEventIdHeaders.push(rawLastId);
        const afterId = rawLastId && /^\d+$/.test(rawLastId) ? Number(rawLastId) : null;
        const enc = new TextEncoder();
        let listener: ((frame: string) => void) | undefined;
        let closed = false;

        const body = new ReadableStream<Uint8Array>({
          start(controller) {
            controller.enqueue(enc.encode(": connected\n\n"));
            if (afterId !== null) {
              for (const ev of eventLog) {
                if (ev.id > afterId) {
                  controller.enqueue(
                    enc.encode(
                      `id: ${ev.id}\nevent: ${ev.type}\ndata: ${JSON.stringify(ev)}\n\n`,
                    ),
                  );
                }
              }
            }
            listener = (frame) => {
              if (closed) return;
              try {
                controller.enqueue(enc.encode(frame));
              } catch {
                closed = true;
              }
            };
            sseListeners.add(listener);
            req.signal.addEventListener(
              "abort",
              () => {
                closed = true;
                if (listener) sseListeners.delete(listener);
                try {
                  controller.close();
                } catch {}
              },
              { once: true },
            );
          },
          cancel() {
            closed = true;
            if (listener) sseListeners.delete(listener);
          },
        });
        return new Response(body, {
          headers: {
            "content-type": "text/event-stream",
            "cache-control": "no-store",
          },
        });
      }

      return Response.json({ error: { message: "Not found" } }, { status: 404 });
    },
  });

  return {
    url: server.url.origin,
    state,
    emitEvent,
    dropActiveStreams() {
      // Force active connections to close by emitting a sentinel or stopping?
      // Tests can test reconnect by using a custom fetch wrapper or stopping server.
    },
    stop: () => server.stop(true),
  };
}

const tempDirs: string[] = [];

afterEach(async () => {
  while (tempDirs.length > 0) {
    const dir = tempDirs.pop()!;
    await rm(dir, { recursive: true, force: true }).catch(() => {});
  }
});

describe("backend-client discovery, sessions & SSE", () => {
  test("discovers backend from ~/.novidia/backend.json, registers cwd, and manages workspace sessions", async () => {
    const mock = createMockBackend();
    const tmpHome = await mkdtemp(join(tmpdir(), "novidia-cli-home-"));
    tempDirs.push(tmpHome);
    const backendFile = join(tmpHome, "backend.json");
    await writeFile(backendFile, JSON.stringify({ url: mock.url, pid: 1234 }), "utf8");

    try {
      const { client, discovered } = await NovidiaBackendClient.connect({
        novidiaHome: tmpHome,
        backendFilePath: backendFile,
        autoSpawn: false,
      });
      expect(discovered.url).toBe(mock.url);
      expect(discovered.spawned).toBe(false);
      expect(discovered.info.host_connected).toBe(true);

      const cwd = "/tmp/my-novidia-project";
      const reg = await client.registerProject(cwd);
      expect(reg?.project.path).toBe(cwd);
      expect(mock.state.projects).toHaveLength(1);

      const created = await client.findOrCreateWorkspaceSession(cwd, {
        model: "z-ai/glm-5.3-flash",
      });
      expect(created.resumed).toBe(false);
      expect(created.session.workspace).toBe(cwd);

      // Creating a session for a different workspace should not pollute cwd lookup.
      await client.createSession({ workspace: "/tmp/other-project", title: "Other" });
      const resumed = await client.findOrCreateWorkspaceSession(cwd, { resume: true });
      expect(resumed.resumed).toBe(true);
      expect(resumed.session.id).toBe(created.session.id);

      // Cycle approval mode normal -> accept_edits -> yolo -> normal.
      expect(await client.getApprovalMode()).toBe("normal");
      expect(await client.cycleApprovalMode("normal")).toBe("accept_edits");
      expect(await client.cycleApprovalMode("accept_edits")).toBe("yolo");
      expect(await client.cycleApprovalMode("yolo")).toBe("normal");
    } finally {
      mock.stop();
    }
  });

  test("auto-spawns backend once when unreachable and polls until healthy", async () => {
    const mock = createMockBackend();
    const tmpHome = await mkdtemp(join(tmpdir(), "novidia-cli-spawn-"));
    tempDirs.push(tmpHome);
    const backendFile = join(tmpHome, "backend.json");

    let spawnCalls = 0;
    try {
      const discovered = await discoverOrSpawnBackend({
        novidiaHome: tmpHome,
        backendFilePath: backendFile,
        defaultUrl: "http://127.0.0.1:1",
        autoSpawn: true,
        pollIntervalMs: 25,
        spawnTimeoutMs: 2_000,
        spawnBackend: async () => {
          spawnCalls++;
          setTimeout(() => {
            void writeFile(backendFile, JSON.stringify({ url: mock.url, pid: 9999 }), "utf8");
          }, 40);
        },
      });
      expect(spawnCalls).toBe(1);
      expect(discovered.spawned).toBe(true);
      expect(discovered.url).toBe(mock.url);
    } finally {
      mock.stop();
    }
  });

  test("SseFrameParser parses RealtimeBusEvent and HostEvent payloads accurately", () => {
    const parser = new SseFrameParser();
    const events = parser.feed(
      'id: 7\nevent: assistant.delta\ndata: {"id":7,"type":"assistant.delta","data":{"text":"Hello "},"at":"2026-01-01T00:00:00Z"}\n\n' +
        'id: 8\nevent: tool.called\ndata: {"id":8,"sessionId":"sess-9","type":"tool.called","data":{"name":"edit_file","arguments":{"path":"a.ts"}}}\n\n',
    );
    expect(events).toHaveLength(2);
    expect(events[0]!.id).toBe(7);
    expect(events[0]!.type).toBe("assistant.delta");
    expect(events[0]!.data.text).toBe("Hello ");
    expect(events[1]!.id).toBe(8);
    expect(events[1]!.sessionId).toBe("sess-9");
    expect(events[1]!.data.name).toBe("edit_file");
  });

  test("SSE client subscribes to /api/events and reconnects with Last-Event-ID", async () => {
    const mock = createMockBackend();
    let failOnce = true;
    const wrappedFetch: typeof fetch = async (input, init) => {
      const reqUrl = typeof input === "string" ? input : input.toString();
      if (reqUrl.endsWith("/api/events") && failOnce) {
        failOnce = false;
        // Return a stream that emits 1 event and then terminates abruptly.
        const enc = new TextEncoder();
        const stream = new ReadableStream<Uint8Array>({
          start(controller) {
            const ev1 = mock.emitEvent("assistant.delta", { text: "first" });
            controller.enqueue(
              enc.encode(`id: ${ev1.id}\nevent: assistant.delta\ndata: ${JSON.stringify(ev1)}\n\n`),
            );
            controller.close();
          },
        });
        return new Response(stream, {
          headers: { "content-type": "text/event-stream" },
        });
      }
      return fetch(input, init);
    };

    const client = new NovidiaBackendClient({
      baseUrl: mock.url,
      fetchImpl: wrappedFetch,
      reconnectBaseMs: 25,
      reconnectMaxMs: 50,
    });

    const received: RealtimeEvent[] = [];
    const sub = client.subscribeEvents({
      onEvent(ev) {
        received.push(ev);
      },
    });

    try {
      await Bun.sleep(100);
      mock.emitEvent("assistant.delta", { text: "second" });
      await Bun.sleep(80);

      expect(received.some((e) => e.data.text === "first")).toBe(true);
      expect(received.some((e) => e.data.text === "second")).toBe(true);
      expect(mock.state.lastEventIdHeaders.some((h) => h === "1")).toBe(true);
    } finally {
      sub.close();
      mock.stop();
    }
  });
});

describe("natural-language formatting & toolInputDisplay fallback", () => {
  test("prefers server ToolSummary when provided and falls back to Kimi Code toolInputDisplay", () => {
    const withServer = summarizeToolCall(
      "edit_file",
      { path: "src/http.ts", old_string: "a", new_string: "b\nc" },
      {
        human_title: "Patch HTTP router",
        human_description: "Update route matching in src/http.ts",
        target: "src/http.ts",
        risk_level: "edit",
        diff_stats: [2, 1],
      },
    );
    expect(withServer.humanTitle).toBe("Patch HTTP router");
    expect(withServer.humanDescription).toBe("Update route matching in src/http.ts");
    expect(withServer.riskLevel).toBe("edit");
    expect(withServer.diffStats).toEqual([2, 1]);

    const fallbackCmd = summarizeToolCall("run_command", {
      command: "bun test tests/cli-tui.test.ts",
    });
    expect(fallbackCmd.display.kind).toBe("command");
    expect(fallbackCmd.riskLevel).toBe("command");
    expect(fallbackCmd.humanTitle).toContain("bun test");

    const diffDisplay = toToolInputDisplay("edit_file", {
      file_path: "cli/src/index.ts",
      old_string: "const a = 1;",
      new_string: "const a = 2;\nconst b = 3;",
    });
    expect(diffDisplay.kind).toBe("diff");

    const card = stripAnsi(
      formatToolCallCard({ name: "edit_file", arguments: { path: "foo.ts", old_string: "a", new_string: "b\nc" } }, { color: false }),
    );
    expect(card).toContain("Edit foo.ts");
    expect(card).toContain("+2 -1");
  });

  test("formats turn diffs, approval prompts, badges, and markdown highlights", () => {
    const diffText = stripAnsi(
      formatTurnDiffSummary(
        [
          { path: "a.ts", operation: "edit", added: 3, removed: 1, patch: "@@ -1 +1 @@\n-x\n+y" },
          { path: "b.ts", operation: "create", added: 10, removed: 0, patch: "" },
        ],
        { color: false, includePatches: true },
      ),
    );
    expect(diffText).toContain("2 files changed +13 -1");
    expect(diffText).toContain("M a.ts +3 -1");
    expect(diffText).toContain("A b.ts +10 -0");

    const promptText = stripAnsi(
      formatApprovalPrompt(
        {
          id: "apr-1",
          tool: "run_command",
          arguments: { command: "rm -rf dist" },
          human_title: "Clean build output",
          risk_level: "destructive",
        },
        { color: false },
      ),
    );
    expect(promptText).toContain("DESTRUCTIVE");
    expect(promptText).toContain("Clean build output");
    expect(promptText).toContain("[y] Approve  [a] Always in session  [n] Deny");

    expect(formatModelLabel("z-ai/glm-5.3-flash")).toBe("GLM");
    expect(formatModelLabel("orchestrator")).toBe("Orchestrator");
    expect(stripAnsi(formatApprovalModeBadge("accept_edits", { color: false }))).toBe("[Accept Edits]");
    expect(formatMarkdownHighlights("**bold** `code`", { color: true })).toContain("\x1b[1mbold\x1b[22m");
  });
});

describe("renderMarkdown", () => {
  const plain = (lines: string[]) => lines.map((line) => stripAnsi(line)).join("\n");

  test("consumes markers and styles headings, lists, code and links", () => {
    const out = plain(renderMarkdown(
      "# Title\n\nHello **bold** and `code` and [docs](https://example.dev).\n\n- one\n- [x] done\n\n```ts\nconst a = 1;\n```\n\n> quoted note\n\n---\n",
      { color: false, width: 60 },
    ));
    expect(out).toContain("Title");
    expect(out).not.toContain("# Title");
    expect(out).not.toContain("**bold**");
    expect(out).toContain("bold");
    expect(out).not.toContain("`code`");
    expect(out).toContain("• one");
    expect(out).toContain("☑ done");
    expect(out).toContain("╭─ ts");
    expect(out).toContain("│ const a = 1;");
    expect(out).toContain("╰");
    expect(out).toContain("│ quoted note");
    expect(out).toContain("─".repeat(10));
    expect(out).toContain("docs (https://example.dev)");
  });

  test("wraps paragraphs to width and renders unclosed streaming input", () => {
    const wrapped = renderMarkdown("alpha beta gamma delta epsilon zeta", { color: false, width: 12 });
    expect(wrapped.length).toBeGreaterThan(1);
    for (const line of wrapped) expect(stripAnsi(line).length).toBeLessThanOrEqual(12);
    const streaming = plain(renderMarkdown("**partial bold", { color: false, width: 40 }));
    expect(streaming).toContain("**partial bold");
    const openFence = plain(renderMarkdown("```\ncode line", { color: false, width: 40 }));
    expect(openFence).toContain("│ code line");
  });

  test("renders pipe tables with aligned columns", () => {
    const out = plain(renderMarkdown("| Name | Value |\n|---|---|\n| alpha | 1 |\n| b | 22 |\n", { color: false, width: 40 }));
    const lines = out.split("\n");
    expect(lines[0]).toContain("Name");
    expect(lines[0]).toContain("Value");
    expect(lines[2]).toContain("alpha");
    expect(lines[3]).toContain("b");
  });
});

async function waitFor(assertion: () => void): Promise<void> {
  const deadline = Date.now() + 1000;
  for (;;) {
    try {
      assertion();
      return;
    } catch (error) {
      if (Date.now() >= deadline) throw error;
      await Bun.sleep(10);
    }
  }
}

test("derives a title from the first saved prompt and preserves custom titles", async () => {
  const mock = createMockBackend();
  const client = new NovidiaBackendClient({ baseUrl: mock.url });
  try {
    const session = await client.createSession({ title: "repo", workspace: "/tmp/repo" });
    const text = "  Primeiro\n pedido " + "🧪".repeat(160);
    await client.sendMessage(session.id, { text });
    const expected = "Primeiro pedido " + "🧪".repeat(134);
    expect((await client.nameSessionFromPrompt(session)).title).toBe(expected);
    await client.updateSession(session.id, { title: "Título manual" });
    expect((await client.nameSessionFromPrompt(await client.getSession(session.id))).title).toBe("Título manual");
  } finally {
    mock.stop();
  }
});

test("keeps model and plan preferences separate by workdir", async () => {
  const dir = await mkdtemp(join(tmpdir(), "novidia-prefs-"));
  const previous = process.env.NOVIDIA_HOME;
  process.env.NOVIDIA_HOME = dir;
  try {
    const first = join(dir, "first");
    const second = join(dir, "second");
    await Promise.all([
      writeWorkspacePreferences(first, { model: "glm", planMode: true, goal: "Ship it" }),
      writeWorkspacePreferences(second, { model: "kimi", planMode: false }),
    ]);
    expect(await readWorkspacePreferences(join(first, "."))).toEqual({ model: "glm", planMode: true, goal: "Ship it" });
    expect(await readWorkspacePreferences(second)).toEqual({ model: "kimi", planMode: false });
    expect(await readWorkspacePreferences(dir)).toEqual({});
  } finally {
    if (previous === undefined) delete process.env.NOVIDIA_HOME;
    else process.env.NOVIDIA_HOME = previous;
    await rm(dir, { recursive: true, force: true });
  }
});

describe("slash commands & autocomplete", () => {
  test("/sessions opens a keyboard picker, closes with Esc and switches with Enter", async () => {
    const mock = createMockBackend();
    const client = new NovidiaBackendClient({ baseUrl: mock.url });
    const cwd = await mkdtemp(join(tmpdir(), "novidia-session-picker-"));
    const session = await client.createSession({ title: "Current session", workspace: cwd });
    const other = await client.createSession({ title: "Other session", workspace: cwd });
    mock.state.sessions.get(session.id)!.messages.push({ id: "m-current", role: "user", text: "Current transcript", createdAt: "2025-01-01T00:00:00Z" });
    mock.state.sessions.get(other.id)!.messages.push({ id: "m-other", role: "user", text: "Other transcript", createdAt: "2025-01-02T00:00:00Z" });
    const tui = new NovidiaTui({ client, session, cwd, gitBranch: "main", model: "orchestrator", approvalMode: "normal" });
    let input: (data: string) => void = () => {};
    const ready = Promise.withResolvers<void>();
    let output = "";
    const noop = () => {};
    const terminal: Terminal = {
      start: (handler) => { input = handler; ready.resolve(); },
      write: (data) => { output += data; },
      columns: 100, rows: 30, kittyProtocolActive: false,
      stop: noop, drainInput: async () => {}, moveBy: noop, hideCursor: noop,
      showCursor: noop, clearLine: noop, clearFromCursor: noop, clearScreen: noop,
      setTitle: noop, setProgress: noop,
    };
    const run = tui.run(terminal);
    const enter = async (text: string) => {
      for (const char of text) input(char);
      await Bun.sleep(150);
      input("\r");
    };
    try {
      await Promise.race([ready.promise, run]);
      await enter("/sessions");
      await waitFor(() => expect(stripAnsi(output)).toContain("↑↓ navigate"));
      input("\x1b");
      output = "";
      await enter("/sessions");
      await waitFor(() => expect(stripAnsi(output)).toContain(`Other session  ·  ${other.id}`));
      input("\r");
      await waitFor(() => expect(stripAnsi(output)).toContain("Other transcript"));
      input("a");
      input("b");
      input("\x1b[D");
      input("\x1b[A");
      input("\r");
      await waitFor(() => expect(mock.state.sentMessages.at(-1)?.text).toBe("ab"));
      input("\x1b[A");
      input("\x1b[A");
      input("\r");
      await waitFor(() => expect(mock.state.sentMessages.at(-1)?.text).toBe("Other transcript"));
    } finally {
      tui.close();
      await run;
      mock.stop();
      await rm(cwd, { recursive: true, force: true });
    }
  });

  test("Ctrl+V attaches PNGs and /new clears the transcript and draft", async () => {
    const mock = createMockBackend();
    mock.state.persistReplyOnly = true;
    const client = new NovidiaBackendClient({ baseUrl: mock.url });
    const cwd = await mkdtemp(join(tmpdir(), "novidia-new-"));
    const session = await client.createSession({ title: "Initial", workspace: cwd });
    const png = Buffer.from("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+a0f8AAAAASUVORK5CYII=", "base64");
    let clipboardHasImage = true;
    const tui = new NovidiaTui({
      client, session, cwd, gitBranch: "main",
      model: "orchestrator", approvalMode: "normal",
      readClipboard: async (format) => format === "image/png" ? (clipboardHasImage ? png : null) : "hello",
    });
    let input: (data: string) => void = () => {};
    const ready = Promise.withResolvers<void>();
    let output = "";
    const noop = () => {};
    const terminal: Terminal = {
      start: (handler) => { input = handler; ready.resolve(); },
      write: (data) => { output += data; },
      columns: 100, rows: 30, kittyProtocolActive: false,
      stop: noop, drainInput: async () => {}, moveBy: noop, hideCursor: noop,
      showCursor: noop, clearLine: noop, clearFromCursor: noop, clearScreen: noop,
      setTitle: noop, setProgress: noop,
    };
    const run = tui.run(terminal);
    try {
      await Promise.race([run, ready.promise]);
      await waitFor(() => expect(stripAnsi(output)).toContain("What should we build today?"));
      input("\x16");
      await waitFor(() => expect(stripAnsi(output)).toContain("1 PNG · Esc remover"));
      clipboardHasImage = false;
      output = "";
      input("\x16");
      await waitFor(() => expect(stripAnsi(output)).toContain("hello"));
      input("\r");
      await waitFor(() => expect(mock.state.sentMessages.at(-1)).toMatchObject({
        text: "hello",
        attachments: [{ name: "clipboard-1.png", encoding: "base64", content: png.toString("base64") }],
      }));
      await waitFor(() => {
        expect(stripAnsi(output)).toContain("  ❯ hello");
        expect(stripAnsi(output)).toContain("Resposta salva no histórico.");
        if (process.stdout.isTTY && !process.env.NO_COLOR) {
          expect(output).toContain("\x1b[48;2;64;53;42m  \x1b[38;2;242;242;242m❯ hello");
        }
      });
      clipboardHasImage = true;
      output = "";
      input("\x16");
      await waitFor(() => expect(stripAnsi(output)).toContain("1 PNG · Esc remover"));
      output = "";
      for (const char of "/new") input(char);
      input("\r");
      await waitFor(() => expect(stripAnsi(output)).toContain("Started new session"));
      const frame = stripAnsi(output);
      expect(frame).toContain("What should we build today?");
      expect(frame).not.toContain("❯ hello");
      expect(frame).not.toContain("1 PNG · Esc remover");
    } finally {
      tui.close();
      await run;
      mock.stop();
      await rm(cwd, { recursive: true, force: true });
    }
  });

  test("uses an interactive approval panel and restores the draft after resolution", async () => {
    const mock = createMockBackend();
    const client = new NovidiaBackendClient({ baseUrl: mock.url });
    const cwd = "/tmp/novidia-preview";
    const session = await client.createSession({ title: "Preview", workspace: cwd });
    session.messages.push({ id: "saved", role: "assistant", text: "", blocks: [
      { type: "text", text: "Antes." },
      { type: "tool_call", name: "bash", arguments: { command: "pwd" } },
      { type: "tool_result", content: "Resultado salvo" },
      { type: "text", text: "Depois." },
    ] });
    const tui = new NovidiaTui({ client, session, cwd, gitBranch: "main", model: "orchestrator", approvalMode: "yolo" });
    const ready = Promise.withResolvers<void>();
    let input = (_: string) => {};
    let resize = () => {};
    let screen: string[] = [];
    let rawOutput = "";
    const noop = () => {};
    const terminal = {
      start: (handler, redraw) => { input = handler; resize = redraw; ready.resolve(); },
      write: (data) => {
        rawOutput += data;
        for (const match of data.matchAll(/\x1b\[(\d+);1H\x1b\[2K([^]*?)(?=\x1b\[\d+;\d+H|\x1b\[\?25[hl]|\x1b\[\?2026l|$)/g)) {
          screen[Number(match[1]) - 1] = stripAnsi(match[2]).replaceAll("\x1b]8;;\x07", "");
        }
      },
      columns: 80, rows: 24, kittyProtocolActive: false,
      stop: noop, drainInput: async () => {}, moveBy: noop, hideCursor: noop,
      showCursor: noop, clearLine: noop, clearFromCursor: noop, clearScreen: noop,
      setTitle: noop, setProgress: noop,
    } satisfies Terminal;
    const run = tui.run(terminal);
    const send = (type: string, data: Record<string, unknown>) =>
      tui.handleRealtimeEvent({ id: null, type, data, sessionId: session.id, raw: {} });
    const frame = () => screen.join("\n");
    try {
      await Promise.race([ready.promise, run]);
      await waitFor(() => {
        expect(frame()).toContain("▸ 1 tool call");
        expect(frame()).not.toContain("Resultado salvo");
      });
      input("\x0f");
      await waitFor(() => {
        expect(frame()).toContain("Resultado salvo");
        expect(frame().indexOf("Resultado salvo")).toBeGreaterThan(frame().indexOf("Antes."));
        expect(frame().indexOf("Depois.")).toBeGreaterThan(frame().indexOf("Resultado salvo"));
      });
      input("\x0f");
      input("draft");
      await waitFor(() => expect(frame()).toContain("draft"));
      const approval = { id: "approval-key", tool: "run_command", arguments: { command: `printf "%s" "${"x".repeat(140)}" && git status --short` } };
      send("approval.requested", approval);
      await waitFor(() => {
        expect(frame()).toContain("[a] Allow for session");
        expect(frame()).toContain("[y] Approve once");
        expect(frame()).toContain("status --short");
        expect(rawOutput).not.toContain("NaN");
        if (process.stdout.isTTY && !process.env.NO_COLOR) {
          expect(rawOutput).toContain("\x1b[38;2;216;170;109m");
        }
        expect(frame()).not.toContain("draft");
      });
      mock.state.rejectApprovals = true;
      input("y");
      await waitFor(() => {
        expect(frame()).toContain("Approval error");
        expect(frame()).toContain("Approval Required");
      });
      mock.state.rejectApprovals = false;
      input("\x1b[97u");
      await waitFor(() => {
        expect(mock.state.approvalOutcomes.at(-1)).toMatchObject({ id: "approval-key", decision: "allow_session" });
        expect(frame()).not.toContain("Approval Required");
        expect(frame()).toContain("draft");
      });

      send("approval.requested", { ...approval, id: "approval-click" });
      await waitFor(() => expect(frame()).toContain("[n] Deny"));
      const row = screen.findIndex((line) => line.includes("[n] Deny"));
      const column = screen[row]!.indexOf("[n] Deny") + 1;
      input(`\x1b[<0;${column};${row + 1}M`);
      input(`\x1b[<0;${column};${row + 1}m`);
      await waitFor(() => {
        expect(mock.state.approvalOutcomes.at(-1)).toMatchObject({ id: "approval-click", decision: "deny" });
        expect(frame()).not.toContain("Approval Required");
      });

      send("assistant.delta", { text: "Vou conferir." });
      send("tool.called", { name: "bash", arguments: { command: "git status" } });
      send("tool.result", { text: "Resultado da verificação" });
      send("tool.called", { name: "bash", arguments: { command: "pwd" } });
      const clickTools = () => {
        const row = screen.findIndex((line) => line.includes("2 tool calls"));
        const column = screen[row]!.indexOf("2 tool calls") + 1;
        input(`\x1b[<0;${column};${row + 1}M`);
        input(`\x1b[<0;${column};${row + 1}m`);
      };
      await waitFor(() => {
        expect(frame()).toContain("▸ 2 tool calls");
        expect(frame()).not.toContain("Resultado da verificação");
      });
      clickTools();
      await waitFor(() => expect(frame()).toContain("Resultado da verificação"));
      clickTools();
      await waitFor(() => expect(frame()).not.toContain("Resultado da verificação"));
      send("assistant.delta", { text: "Verificação " });
      send("assistant.delta", { text: "concluída." });
      send("agent.finished", { reason: "Completed" });
      await waitFor(() => {
        expect(frame()).toContain("Vou conferir.");
        expect(frame()).toContain("Verificação concluída.");
        const transcript = frame();
        const result = transcript.indexOf("▸ 2 tool calls");
        expect(result).toBeGreaterThan(transcript.indexOf("Vou conferir."));
        expect(transcript.indexOf("Verificação concluída.")).toBeGreaterThan(result);
      });

      send("assistant.delta", { text: Array.from({ length: 60 }, (_, i) => `Line ${i}`).join("\n") });
      await waitFor(() => expect(frame()).toContain("Line 59"));
      for (const action of ["\x1bb", "\x1b", "click"]) {
        input("\x1b[5~");
        await waitFor(() => expect(frame()).toContain("↓ Latest"));
        if (action === "click") {
          const row = screen.findIndex((line) => line.includes("↓ Latest"));
          const column = screen[row]!.indexOf("Latest") + 1;
          input(`\x1b[<0;${column};${row + 1}M`);
          input(`\x1b[<0;${column};${row + 1}m`);
        } else {
          input(action);
        }
        await waitFor(() => {
          expect(frame()).toContain("Line 59");
          expect(frame()).not.toContain("↓ Latest");
          expect(frame()).toContain("draft");
        });
      }

    } finally {
      tui.close();
      await run;
      mock.stop();
    }
  });

  test("the composer handles model selection and file and skill mentions", async () => {
    const mock = createMockBackend();
    const client = new NovidiaBackendClient({ baseUrl: mock.url });
    const cwd = await mkdtemp(join(tmpdir(), "novidia-mentions-"));
    await writeFile(join(cwd, "notes with spaces.md"), "File mention");
    const session = await client.createSession({ title: "Picker", workspace: cwd });
    const tui = new NovidiaTui({
      client, session, cwd, gitBranch: "main",
      model: "orchestrator", approvalMode: "normal",
    });
    let input: (data: string) => void = () => {};
    const ready = Promise.withResolvers<void>();
    let output = "";
    const noop = () => {};
    const terminal: Terminal = {
      start: (handler) => { input = handler; ready.resolve(); },
      write: (data) => { output += data; },
      columns: 100, rows: 30, kittyProtocolActive: false,
      stop: noop, drainInput: async () => {}, moveBy: noop, hideCursor: noop,
      showCursor: noop, clearLine: noop, clearFromCursor: noop, clearScreen: noop,
      setTitle: noop, setProgress: noop,
    };
    const run = tui.run(terminal);
    try {
      await Promise.race([run, ready.promise]);
      expect(output).toContain("\x1b[?1049h");
      // A marca agora é braille/texto: sem protocolo de imagem, sem desalinhamento.
      await waitFor(() => expect(stripAnsi(output)).toContain("What should we build today?"));
      expect(stripAnsi(output)).toContain("A pocketknife for local AI.");
      expect(output).not.toContain("\x1b_Ga=T");
      for (const char of "/model") input(char);
      input("\r");
      await waitFor(() => expect(output).toContain("Select Model"));
      input("\x1b[B");
      input("\r");
      await waitFor(() => expect(output).toContain("Model switched to GLM"));
      output = "";
      input("\x1bm");
      await waitFor(() => expect(output).toContain("Select Model"));
      input("\x1b");
      for (const char of "hello") input(char);
      input("\r");
      await waitFor(() => expect(mock.state.sentMessages.at(-1)).toMatchObject({
        text: "hello", model: "z-ai/glm-5.3-flash",
      }));
      output = "";
      for (const char of "/skill:r") input(char);
      await waitFor(() => expect(output).toContain("skill:review"));
      input("\t");
      input("\x1b[200~this change\x1b[201~");
      input("\r");
      await waitFor(() => expect(mock.state.sentMessages.at(-1)).toMatchObject({
        text: "/skill:review this change", model: "z-ai/glm-5.3-flash",
      }));
      output = "";
      for (const char of "$rev") input(char);
      await waitFor(() => expect(output).toContain("$review"));
      input("\t");
      for (const char of "@not") input(char);
      await waitFor(() => expect(output).toContain("notes with spaces.md"));
      input("\t");
      input("\r");
      await waitFor(() => expect(mock.state.sentMessages.at(-1)?.text)
        .toBe('$review @"notes with spaces.md"'));
    } finally {
      tui.close();
      await run;
      mock.stop();
      await rm(cwd, { recursive: true, force: true });
    }
  });

  test("parses, autocompletes, and executes all slash commands", async () => {
    const mock = createMockBackend();
    const client = new NovidiaBackendClient({ baseUrl: mock.url });
    const session = await client.createSession({ title: "Initial", workspace: "/tmp/proj" });

    expect(parseSlashCommand("/btw what is happening?")).toEqual({
      name: "btw",
      args: "what is happening?",
      raw: "/btw what is happening?",
    });
    expect(matchSlashCommands("/mo").map((c) => c.name)).toEqual(["model", "mode"]);

    const outputs: string[] = [];
    const errors: string[] = [];
    let currentSession = session;
    let currentModel = "orchestrator";
    let currentMode: ApprovalMode = "normal";
    let planMode = false;
    let goal: string | undefined;
    let quitCalled = false;

    const ctx: SlashCommandContext = {
      client,
      cwd: "/tmp/proj",
      get sessionId() {
        return currentSession.id;
      },
      get model() {
        return currentModel;
      },
      get approvalMode() {
        return currentMode;
      },
      get planMode() {
        return planMode;
      },
      get goal() {
        return goal;
      },
      color: false,
      setSession: (s) => {
        currentSession = s;
      },
      setModel: (m) => {
        currentModel = m;
      },
      setApprovalMode: (m) => {
        currentMode = m;
      },
      setPlanMode: (p) => {
        planMode = p;
      },
      setGoal: (g) => {
        goal = g;
      },
      print: (txt) => outputs.push(txt),
      printError: (txt) => errors.push(txt),
      quit: () => {
        quitCalled = true;
      },
    };

    try {
      await executeSlashCommand(ctx, "/model glm");
      expect(currentModel).toBe("z-ai/glm-5.3-flash");

      await executeSlashCommand(ctx, "/skills");
      expect(outputs.at(-1)).toContain("/skill:review");
      expect(outputs.at(-1)).not.toContain("/skill:internal");
      await executeSlashCommand(ctx, "/skill:review cli/src/tui.ts");
      expect(mock.state.sentMessages.at(-1)?.text).toBe("/skill:review cli/src/tui.ts");
      await executeSlashCommand(ctx, "/skill:internal");
      expect(errors.pop()).toContain("unavailable");

      await executeSlashCommand(ctx, "/mode yolo");
      expect(currentMode).toBe("yolo");
      expect(mock.state.approvalMode).toBe("yolo");

      await executeSlashCommand(ctx, "/btw why is tests failing?");
      expect(outputs.at(-1)).toContain("Side answer for: why is tests failing?");

      await executeSlashCommand(ctx, "/diff");
      expect(outputs.at(-1)).toContain("1 file changed +4 -1");

      await executeSlashCommand(ctx, "/backend");
      expect(outputs.at(-1)).toContain("Rust Host:");
      expect(outputs.at(-1)).toContain("Orchestrator:");

      await executeSlashCommand(ctx, "/plan");
      expect(planMode).toBe(true);
      await executeSlashCommand(ctx, "/plan review this change");
      expect(mock.state.sentMessages.at(-1)).toMatchObject({ text: "review this change", planMode: true });

      await executeSlashCommand(ctx, "/goal");
      expect(outputs.at(-1)).toContain("No goal set");
      await executeSlashCommand(ctx, "/goal Ship the release");
      expect(goal).toBe("Ship the release");
      expect(outputs.at(-1)).toContain("Goal set: Ship the release");
      expect(mock.state.sentMessages.at(-1)?.text).toContain("set_goal");
      expect(mock.state.sentMessages.at(-1)?.text).toContain("Ship the release");
      await executeSlashCommand(ctx, "/goal");
      expect(outputs.at(-1)).toContain("Goal: Ship the release");
      await executeSlashCommand(ctx, "/goal clear");
      expect(goal).toBeUndefined();
      expect(mock.state.sentMessages.at(-1)?.text).toContain("paused");

      await executeSlashCommand(ctx, "/compact");
      expect(mock.state.sentMessages.some((m) => m.text === "/compact")).toBe(true);

      const firstId = currentSession.id;
      await executeSlashCommand(ctx, "/new Feature X");
      expect(currentSession.id).not.toBe(firstId);

      await executeSlashCommand(ctx, "/sessions");
      expect(outputs.at(-1)).toContain(firstId);

      await executeSlashCommand(ctx, `/sessions ${firstId}`);
      expect(currentSession.id).toBe(firstId);

      await executeSlashCommand(ctx, "/help");
      expect(outputs.at(-1)).toContain("/btw <question>");

      const quitRes = await executeSlashCommand(ctx, "/quit");
      expect(quitRes.shouldQuit).toBe(true);
      expect(quitCalled).toBe(true);
      expect(errors).toEqual([]);
    } finally {
      mock.stop();
    }
  });
});

describe("TUI input, keyboard controls, and approval auto-dismissal", () => {
  test("PasteBurst and MultilineInputState handle rapid paste, cursor movement, and history", () => {
    const burst = new PasteBurst();
    let t = 1_000;
    for (let i = 0; i < 8; i++) {
      burst.onPlainChar(t);
      t += 2;
    }
    expect(burst.shouldInsertNewlineInsteadOfSubmit(t + 5)).toBe(true);
    expect(burst.shouldInsertNewlineInsteadOfSubmit(t + 500)).toBe(false);

    const input = new MultilineInputState();
    input.insertText("hello");
    input.insertNewline();
    input.insertText("world");
    expect(input.value).toBe("hello\nworld");
    input.moveHome();
    input.insertText("brave ");
    expect(input.value).toBe("hello\nbrave world");
    input.commitHistory("first prompt");
    input.clear();
    input.moveUpOrHistory();
    expect(input.value).toBe("first prompt");
  });

  test("parseTerminalKey & splitStdinTokens recognize Shift+Tab, Ctrl+M, Ctrl+C, Ctrl+L, Shift+Enter", () => {
    expect(splitStdinTokens("abc\x1b[Z\x1b[109;5u")).toEqual([
      "a",
      "b",
      "c",
      "\x1b[Z",
      "\x1b[109;5u",
    ]);
    expect(parseTerminalKey("\x1b[Z")).toBe("shift+tab");
    expect(parseTerminalKey("\x1b[9;2u")).toBe("shift+tab");
    expect(parseTerminalKey("\x1b[109;5u")).toBe("ctrl+m");
    expect(parseTerminalKey("\x1b[27;5;109~")).toBe("ctrl+m");
    expect(parseTerminalKey("\x03")).toBe("ctrl+c");
    expect(parseTerminalKey("\x0c")).toBe("ctrl+l");
    expect(parseTerminalKey("\x1b[13;2u")).toBe("shift+enter");
  });

  test("NovidiaTui handles Shift+Tab, Ctrl+M picker, inline approvals, and Desktop approval auto-dismissal", async () => {
    const mock = createMockBackend();
    const client = new NovidiaBackendClient({ baseUrl: mock.url });
    const session = await client.createSession({ title: "TUI Test", workspace: "/tmp/proj" });

    const tui = new NovidiaTui({
      client,
      session,
      cwd: "/tmp/proj",
      model: "orchestrator",
      approvalMode: "normal",
      gitBranch: "main",
    });

    // Silence stdout writes during unit test.
    const originalWrite = process.stdout.write.bind(process.stdout);
    const captured: string[] = [];
    process.stdout.write = ((chunk: string | Uint8Array) => {
      captured.push(typeof chunk === "string" ? chunk : new TextDecoder().decode(chunk));
      return true;
    }) as typeof process.stdout.write;

    try {
      // Shift+Tab cycles approval mode -> accept_edits.
      await tui.handleKey("shift+tab");
      expect(mock.state.approvalMode).toBe("accept_edits");

      // Ctrl+M opens model picker, Down + Enter picks GLM 5.3 Flash.
      await tui.handleKey("ctrl+m");
      await tui.handleKey("down");
      await tui.handleKey("enter");
      expect(captured.join("")).toContain("Model switched to GLM");

      // Incoming approval.requested shows inline prompt; pressing 'a' sends allow_session.
      tui.handleRealtimeEvent({
        id: 1,
        type: "approval.requested",
        sessionId: session.id,
        data: {
          id: "apr-cli-1",
          tool: "edit_file",
          arguments: { path: "cli/src/tui.ts" },
          humanTitle: "Edit tui.ts",
          riskLevel: "edit",
        },
        raw: {},
      });
      await tui.handleKey({ type: "text", text: "a" });
      expect(mock.state.approvalOutcomes).toEqual([
        { id: "apr-cli-1", decision: "allow_session", approved: true },
      ]);

      // Live-synced Desktop resolution auto-dismisses pending approval prompt!
      tui.handleRealtimeEvent({
        id: 2,
        type: "approval.requested",
        sessionId: session.id,
        data: {
          id: "apr-desktop-2",
          tool: "run_command",
          arguments: { command: "bun test" },
          humanTitle: "Run bun test",
        },
        raw: {},
      });
      tui.handleRealtimeEvent({
        id: 3,
        type: "approval.resolved",
        sessionId: session.id,
        data: {
          id: "apr-desktop-2",
          decision: "approved",
        },
        raw: {},
      });
      // Pressing 'y' afterwards should insert 'y' into input rather than resolving an already-dismissed prompt.
      await tui.handleKey({ type: "text", text: "y" });
      expect(mock.state.approvalOutcomes).toHaveLength(1);
      expect(stripAnsi(captured.join(""))).toContain("Approved: Run bun test");
    } finally {
      process.stdout.write = originalWrite;
      tui.close();
      mock.stop();
    }
  });

  test("renderStatusHeader includes brand, project, git branch, model, mode badge, and SSE dot", () => {
    const header = stripAnsi(
      renderStatusHeader({
        projectName: "nvidia-playground",
        gitBranch: "feat/cli",
        model: "thinkingmachines/inkling-2-mini",
        approvalMode: "yolo",
        sseStatus: "connected",
        running: false,
        color: false,
      }),
    );
    expect(header).toContain("● Novidia");
    expect(header).toContain("nvidia-playground (feat/cli)");
    expect(header).toContain("Inkling");
    expect(header).toContain("[YOLO]");
  });
});

describe("CLI argument parsing & one-shot prompt mode", () => {
  test("parseCliArgs resolves aliases, modes, flags, and runOneShotPrompt streams SSE", async () => {
    const args = parseCliArgs([
      "--prompt",
      "Hello Novidia",
      "--model",
      "kimi",
      "--mode",
      "accept_edits",
      "--session",
      "sess-42",
    ]);
    expect(args.prompt).toBe("Hello Novidia");
    expect(args.model).toBe("moonshotai/kimi-k3.1-pro");
    expect(args.mode).toBe("accept_edits");
    expect(args.sessionId).toBe("sess-42");
    expect(resolveModelAlias("orch")).toBe("orchestrator");
    expect(nextApprovalMode("normal")).toBe("accept_edits");

    const mock = createMockBackend();
    const client = new NovidiaBackendClient({ baseUrl: mock.url });
    const session = await client.createSession({ title: "OneShot" });

    let out = "";
    try {
      const result = await runOneShotPrompt({
        client,
        sessionId: session.id,
        prompt: "Ping",
        model: "orchestrator",
        write: (chunk) => {
          out += chunk;
        },
        writeErr: () => {},
      });
      expect(result.ok).toBe(true);
      expect(out).toContain("Echo: Ping");
    } finally {
      mock.stop();
    }
  });
});

describe("countTerminalRows", () => {
  test("conta quebras automáticas e \\n embutidos como linhas físicas", async () => {
    const { countTerminalRows } = await import("../tui/src/tui");
    expect(countTerminalRows(["abc"], 80)).toBe(1);
    expect(countTerminalRows(["x".repeat(81)], 80)).toBe(2);
    expect(countTerminalRows(["\x1b[36m/new\x1b[39m a\n  /model b"], 80)).toBe(2);
    expect(countTerminalRows(["a", "b"], 80)).toBe(2);
    expect(countTerminalRows([""], 80)).toBe(1);
  });
});

describe("/update and TUI update notice", () => {
  test("executes /update and /update apply against backend endpoints", async () => {
    const server = Bun.serve({
      port: 0,
      fetch(req) {
        const url = new URL(req.url);
        if (url.pathname === "/api/update/status") {
          return Response.json({
            current: "0.1.0",
            latest: "0.2.0",
            updateAvailable: true,
            tag: "v0.2.0",
          });
        }
        if (url.pathname === "/api/update/apply" && req.method === "POST") {
          return Response.json({
            ok: true,
            from: "0.1.0",
            to: "0.2.0",
            restartRequired: true,
          });
        }
        return new Response("not found", { status: 404 });
      },
    });

    try {
      const baseUrl = `http://127.0.0.1:${server.port}`;
      const outputs: string[] = [];
      const errors: string[] = [];
      const client = new NovidiaBackendClient({ baseUrl });

      const ctx: SlashCommandContext = {
        client,
        cwd: "/tmp/proj",
        sessionId: "sess-1",
        model: "orchestrator",
        approvalMode: "normal",
        planMode: false,
        color: false,
        setSession: () => {},
        setModel: () => {},
        setApprovalMode: () => {},
        setPlanMode: () => {},
        setGoal: () => {},
        setShowTools: () => {},
        print: (msg) => outputs.push(msg),
        printError: (msg) => errors.push(msg),
        clearScreen: () => {},
        quit: () => {},
      };

      const checkRes = await executeSlashCommand(ctx, "/update");
      expect(checkRes.handled).toBe(true);
      expect(outputs.at(-1)).toContain("Update available: v0.2.0");

      const applyRes = await executeSlashCommand(ctx, "/update apply");
      expect(applyRes.handled).toBe(true);
      expect(outputs.at(-1)).toContain("Backend updated: v0.1.0 -> v0.2.0");
      expect(errors).toEqual([]);
    } finally {
      server.stop(true);
    }
  });
});

describe("home screen & composer chrome", () => {
  test("renderHomeScreen centers the engraving and keeps the brand copy", async () => {
    const { renderHomeScreen } = await import("../tui/src/home");
    const lines = renderHomeScreen({
      cwd: "/home/dev/projects/novidia",
      gitBranch: "main",
      sessionId: "sess-1",
      model: "orchestrator",
      approvalMode: "normal",
      backendUrl: "http://127.0.0.1:8788",
      width: 80,
      rows: 32,
      color: false,
    });
    const plain = lines.join("\n");
    expect(plain).toContain("Novidia");
    expect(plain).toContain("A pocketknife for local AI.");
    expect(plain).toContain("What should we build today?");
    expect(plain).toContain("/help commands");
    // Primeira linha da gravura braille: texto alinhado ao restante da TUI.
    expect(lines.some((line) => line.trimStart().startsWith("⠰"))).toBe(true);
    expect(plain).not.toContain("\x1b");
  });

  test("renderHomeScreen omits the engraving when the viewport is short", async () => {
    const { renderHomeScreen } = await import("../tui/src/home");
    const lines = renderHomeScreen({
      cwd: "/tmp/proj",
      gitBranch: null,
      sessionId: "sess-1",
      model: "orchestrator",
      approvalMode: "normal",
      backendUrl: "http://127.0.0.1:8788",
      width: 80,
      rows: 12,
      color: false,
    });
    expect(lines.join("\n")).not.toContain("⠰");
    expect(lines.join("\n")).toContain("What should we build today?");
  });

  test("composer hints switch between send and running states", async () => {
    const { renderComposerHints } = await import("../tui/src/home");
    const idle = renderComposerHints({
      model: "orchestrator",
      approvalMode: "normal",
      running: false,
      width: 60,
      color: false,
    });
    const running = renderComposerHints({
      model: "orchestrator",
      approvalMode: "normal",
      running: true,
      width: 60,
      color: false,
    });
    expect(idle).toContain("enviar");
    expect(running).toContain("Esc cancela");
  });
});
