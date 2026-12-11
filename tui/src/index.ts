import { resolve } from "node:path";
import {
  NovidiaBackendClient,
  normalizeApprovalMode,
  resolveModelAlias,
  type ApprovalMode,
  type FileDiffEntry,
  type RealtimeEvent,
  type ToolSummary,
} from "./backend-client";
import {
  formatApprovalPrompt,
  formatToolCallCard,
  formatToolResultCard,
  formatTurnDiffSummary,
} from "./format";
import { NovidiaTui } from "./tui";
import { readWorkspacePreferences, writeWorkspacePreferences } from "./workspace-preferences";
import { applyBackendUpdateViaApi, applyCliUpdate, checkCliUpdate } from "./update";

export interface CliArgs {
  help: boolean;
  version: boolean;
  update?: boolean;
  updateCheck?: boolean;
  updateBackend?: boolean;
  prompt?: string;
  model?: string;
  mode?: ApprovalMode;
  sessionId?: string;
  resume: boolean;
  backendUrl?: string;
  autoSpawn: boolean;
}

export function parseCliArgs(argv: readonly string[]): CliArgs {
  const parsed: CliArgs = {
    help: false,
    version: false,
    resume: false,
    autoSpawn: true,
  };
  const positional: string[] = [];

  for (let i = 0; i < argv.length; i++) {
    const arg = argv[i]!;
    if (arg === "--help" || arg === "-h") {
      parsed.help = true;
      continue;
    }
    if (arg === "--version" || arg === "-v") {
      parsed.version = true;
      continue;
    }
    if (arg === "--update") {
      parsed.update = true;
      continue;
    }
    if (arg === "--check") {
      parsed.updateCheck = true;
      continue;
    }
    if (arg === "--resume" || arg === "-r") {
      parsed.resume = true;
      continue;
    }
    if (arg === "--no-spawn") {
      parsed.autoSpawn = false;
      continue;
    }
    if (arg === "--prompt" || arg === "-p") {
      const next = argv[++i];
      if (!next) throw new Error(`Missing value after ${arg}`);
      parsed.prompt = next;
      continue;
    }
    if (arg.startsWith("--prompt=")) {
      parsed.prompt = arg.slice("--prompt=".length);
      continue;
    }
    if (arg === "--model" || arg === "-m") {
      const next = argv[++i];
      if (!next) throw new Error(`Missing value after ${arg}`);
      parsed.model = resolveModelAlias(next);
      continue;
    }
    if (arg.startsWith("--model=")) {
      parsed.model = resolveModelAlias(arg.slice("--model=".length));
      continue;
    }
    if (arg === "--mode") {
      const next = argv[++i];
      const mode = normalizeApprovalMode(next);
      if (!mode) {
        throw new Error(`Invalid --mode "${next ?? ""}". Use normal, accept_edits, or yolo.`);
      }
      parsed.mode = mode;
      continue;
    }
    if (arg.startsWith("--mode=")) {
      const val = arg.slice("--mode=".length);
      const mode = normalizeApprovalMode(val);
      if (!mode) {
        throw new Error(`Invalid --mode "${val}". Use normal, accept_edits, or yolo.`);
      }
      parsed.mode = mode;
      continue;
    }
    if (arg === "--session" || arg === "-s") {
      const next = argv[++i];
      if (!next) throw new Error(`Missing value after ${arg}`);
      parsed.sessionId = next;
      continue;
    }
    if (arg.startsWith("--session=")) {
      parsed.sessionId = arg.slice("--session=".length);
      continue;
    }
    if (arg === "--backend") {
      const next = argv[i + 1];
      if (!next || next.startsWith("-")) {
        parsed.updateBackend = true;
        continue;
      }
      i += 1;
      parsed.backendUrl = next;
      continue;
    }
    if (arg.startsWith("--backend=")) {
      parsed.backendUrl = arg.slice("--backend=".length);
      continue;
    }
    if (arg.startsWith("-")) {
      throw new Error(`Unknown option: ${arg}`);
    }
    positional.push(arg);
  }

  if (parsed.prompt === undefined && positional.length > 0) {
    if (positional[0] === "update" && positional.length === 1) {
      parsed.update = true;
    } else {
      parsed.prompt = positional.join(" ");
    }
  }

  return parsed;
}

export async function readCliVersion(): Promise<string> {
  try {
    const pkg = await Bun.file(resolve(import.meta.dir, "../../package.json")).json();
    if (typeof pkg?.version === "string" && pkg.version.trim()) {
      return pkg.version.trim();
    }
  } catch {
    // Fallback below.
  }
  try {
    const ver = await Bun.file(resolve(import.meta.dir, "../version.json")).json();
    if (typeof ver?.version === "string" && ver.version.trim()) {
      return ver.version.trim();
    }
  } catch {
    // Fallback below.
  }
  const envVer = process.env.NOVIDIA_VERSION?.trim();
  if (envVer) return envVer;
  return "0.1.0";
}

export function formatCliHelp(): string {
  return `Novidia Interactive CLI

Usage:
  bun run cli [options]
  bun run cli --prompt "<message>" [options]

Options:
  -p, --prompt <text>     Run a single prompt non-interactively and exit
  -m, --model <id>        Model ID or alias (orchestrator, glm, minimax, inkling, kimi)
      --mode <mode>       Approval mode: normal | accept_edits | yolo
  -s, --session <id>      Attach to an existing session ID
  -r, --resume            Resume the most recent session for the current directory
      --backend <url>     Connect to a specific Novidia backend URL
      --no-spawn          Fail instead of auto-starting the shared local backend
  -h, --help              Show this help message
  -v, --version           Show version

Interactive Keys:
  Shift+Tab               Cycle approval mode (Normal -> Accept Edits -> YOLO)
  Alt+M                   Open model picker (Ctrl+M with extended keyboard support)
  Ctrl+C                  Cancel active turn or exit
  Ctrl+L                  Redraw screen
  Ctrl+V                  Paste clipboard text or attach a PNG
  Esc                     Remove the last attached image from the draft
  Shift+Enter             Insert newline (or Alt+Enter / Ctrl+J)

Slash Commands:
  /new, /sessions, /model, /skills, /skill:<name>, /mode, /btw, /plan,
  /compact, /diff, /backend, /update, /help, /quit
`;
}

export async function runOneShotPrompt(options: {
  client: NovidiaBackendClient;
  sessionId: string;
  prompt: string;
  model: string;
  timeoutMs?: number;
  write?: (chunk: string) => void;
  writeErr?: (chunk: string) => void;
}): Promise<{ ok: boolean; error?: string }> {
  const write = options.write ?? ((chunk) => process.stdout.write(chunk));
  const writeErr = options.writeErr ?? ((chunk) => process.stderr.write(chunk));
  const useColor = Boolean(process.stdout.isTTY && !process.env.NO_COLOR);
  const turnDiffs: FileDiffEntry[] = [];
  let sawNewline = true;

  return new Promise<{ ok: boolean; error?: string }>((resolveResult) => {
    let settled = false;
    let sendFallback: ReturnType<typeof setTimeout> | undefined;
    const finish = (result: { ok: boolean; error?: string }) => {
      if (settled) return;
      settled = true;
      clearTimeout(timer);
      if (sendFallback) clearTimeout(sendFallback);
      sub.close();
      if (!sawNewline) write("\n");
      if (turnDiffs.length > 0) {
        write(`${formatTurnDiffSummary(turnDiffs, { color: useColor })}\n`);
      }
      resolveResult(result);
    };

    const timer = setTimeout(() => {
      finish({ ok: false, error: "Timed out waiting for response." });
    }, options.timeoutMs ?? 120_000);
    (timer as { unref?: () => void }).unref?.();

    let messageSent = false;
    const sendOnceConnected = () => {
      if (messageSent || settled) return;
      messageSent = true;
      void options.client
        .sendMessage(options.sessionId, {
          text: options.prompt,
          model: options.model,
        })
        .catch((error) => {
          const msg = error instanceof Error ? error.message : String(error);
          writeErr(`Failed to send prompt: ${msg}\n`);
          finish({ ok: false, error: msg });
        });
    };

    const sub = options.client.subscribeEvents({
      onConnected() {
        sendOnceConnected();
      },
      onEvent(event: RealtimeEvent) {
        if (
          event.sessionId &&
          event.sessionId !== options.sessionId &&
          !event.type.startsWith("approval.")
        ) {
          return;
        }
        switch (event.type) {
          case "assistant.delta": {
            const text =
              typeof event.data.text === "string"
                ? event.data.text
                : typeof event.data.delta === "string"
                  ? event.data.delta
                  : "";
            if (text) {
              write(text);
              sawNewline = text.endsWith("\n");
            }
            break;
          }
          case "tool.called": {
            if (!sawNewline) {
              write("\n");
              sawNewline = true;
            }
            const name = String(event.data.name ?? event.data.tool ?? "tool");
            const summary = (event.data.summary as ToolSummary | undefined) ?? null;
            write(`${formatToolCallCard({ name, arguments: event.data.arguments, summary }, { color: useColor })}\n`);
            break;
          }
          case "tool.result": {
            const isError = Boolean(event.data.isError ?? event.data.is_error);
            const text =
              typeof event.data.text === "string"
                ? event.data.text
                : typeof event.data.content === "string"
                  ? event.data.content
                  : "";
            write(`${formatToolResultCard({ isError, text }, { color: useColor })}\n`);
            sawNewline = true;
            break;
          }
          case "turn.diff": {
            const path = String(event.data.path ?? "");
            if (path) {
              turnDiffs.push({
                path,
                operation: String(event.data.operation ?? "edit"),
                added: Number(event.data.added ?? 0),
                removed: Number(event.data.removed ?? 0),
                patch: String(event.data.patch ?? ""),
              });
            }
            break;
          }
          case "approval.requested": {
            const id = String(event.data.id ?? event.data.approvalId ?? "");
            const tool = String(event.data.tool ?? "tool");
            writeErr(
              `\n${formatApprovalPrompt({ id, tool, arguments: event.data.arguments }, { color: false })}\n`,
            );
            writeErr("Non-interactive mode cannot confirm approvals; denying request. Re-run with --mode yolo or approve in Desktop.\n");
            if (id) {
              void options.client.resolveApproval(id, "deny", options.sessionId).catch(() => {});
            }
            break;
          }
          case "command.result": {
            const text = typeof event.data.text === "string" ? event.data.text : "";
            if (text) {
              write(`${text}\n`);
              sawNewline = true;
            }
            break;
          }
          case "assistant.done":
          case "agent.done":
          case "agent.finished": {
            finish({ ok: true });
            break;
          }
          case "agent.error": {
            const msg =
              typeof event.data.message === "string"
                ? event.data.message
                : "Agent error";
            writeErr(`\nError: ${msg}\n`);
            finish({ ok: false, error: msg });
            break;
          }
        }
      },
      onError(err) {
        writeErr(`SSE warning: ${err.message}\n`);
      },
    });

    // Fallback in case SSE takes longer than 1.5s to report connected.
    sendFallback = setTimeout(sendOnceConnected, 1_500);
    (sendFallback as { unref?: () => void }).unref?.();
  });
}

async function readPipedStdin(): Promise<string | null> {
  if (process.stdin.isTTY) return null;
  try {
    const text = await new Response(Bun.stdin.stream()).text();
    const trimmed = text.trim();
    return trimmed ? trimmed : null;
  } catch {
    return null;
  }
}

async function main(): Promise<void> {
  let args: CliArgs;
  try {
    args = parseCliArgs(Bun.argv.slice(2));
  } catch (error) {
    console.error(error instanceof Error ? error.message : String(error));
    console.error('Run "bun run cli --help" for usage.');
    process.exit(2);
  }

  if (args.help) {
    console.log(formatCliHelp());
    return;
  }

  if (args.version) {
    console.log(await readCliVersion());
    return;
  }

  if (args.update) {
    const currentVersion = await readCliVersion();
    const status = await checkCliUpdate({ currentVersion });
    if (status.error) {
      console.error(`Failed to check for updates: ${status.error}`);
      process.exit(1);
    }
    if (args.updateCheck) {
      if (status.updateAvailable && status.tag) {
        console.log(`Update available: ${status.tag} (current: v${status.current})`);
        if (status.url) console.log(`Release: ${status.url}`);
      } else {
        console.log(`Novidia CLI is up to date (v${status.current}).`);
      }
      return;
    }
    if (!status.updateAvailable || !status.tag) {
      console.log(`Novidia CLI is up to date (v${status.current}).`);
      return;
    }
    const cliResult = await applyCliUpdate({ tag: status.tag, currentVersion });
    if (!cliResult.ok) {
      console.error(`Failed to update CLI: ${cliResult.error ?? "unknown error"}`);
      process.exit(1);
    }
    console.log(`CLI updated: v${cliResult.from} -> v${cliResult.to}`);
    if (args.updateBackend) {
      const { client } = await NovidiaBackendClient.connect({
        backendUrl: args.backendUrl,
        autoSpawn: false,
      });
      const backendRes = await applyBackendUpdateViaApi({
        backendUrl: client.baseUrl,
        tag: status.tag,
      });
      if (!backendRes.ok) {
        console.error(`Failed to update backend: ${backendRes.error ?? "unknown error"}`);
        process.exit(1);
      }
      console.log(`Backend updated: v${backendRes.from ?? "?"} -> v${backendRes.to ?? status.latest}`);
    }
    return;
  }

  const cwd = process.cwd();
  const { client } = await NovidiaBackendClient.connect({
    backendUrl: args.backendUrl,
    autoSpawn: args.autoSpawn,
  });

  await client.registerProject(cwd).catch(() => null);

  if (args.mode) {
    await client.setApprovalMode(args.mode).catch(() => args.mode!);
  }
  const approvalMode = args.mode ?? (await client.getApprovalMode().catch(() => "normal" as const));

  const models = await client.listModels().catch(() => []);
  const preferences = await readWorkspacePreferences(cwd);
  const preferredModel = args.model ?? preferences.model;

  const { session } = await client.findOrCreateWorkspaceSession(cwd, {
    sessionId: args.sessionId,
    resume: args.resume,
    model: preferredModel ?? "orchestrator",
  });
  // Preferences follow the session's workspace, not the launch directory:
  // resuming with --session from another cwd must still restore the model,
  // plan mode and goal saved for that project.
  const workspace = session.workspace || cwd;
  const sessionPreferences = workspace !== cwd ? await readWorkspacePreferences(workspace) : preferences;
  const rememberedModel = args.model ?? sessionPreferences.model ?? preferences.model;
  const activeModel = rememberedModel ?? session.model ?? "orchestrator";

  const pipedPrompt = args.prompt === undefined ? await readPipedStdin() : null;
  const oneShotPrompt = args.prompt ?? pipedPrompt;

  if (oneShotPrompt !== null && oneShotPrompt !== undefined) {
    const res = await runOneShotPrompt({
      client,
      sessionId: session.id,
      prompt: oneShotPrompt,
      model: activeModel,
    });
    if (!res.ok) process.exit(1);
    await client.nameSessionFromPrompt(session).catch(() => session);
    return;
  }

  const persistPreferences = async (prefs: { model: string; planMode: boolean; goal?: string }) => {
    await writeWorkspacePreferences(workspace, prefs).catch((error) => {
      console.error(`Could not save workspace preferences: ${error instanceof Error ? error.message : String(error)}`);
    });
    if (workspace !== cwd) {
      await writeWorkspacePreferences(cwd, prefs).catch(() => {});
    }
  };

  const tui = new NovidiaTui({
    client,
    session,
    cwd,
    model: activeModel,
    planMode: sessionPreferences.planMode ?? preferences.planMode,
    goal: sessionPreferences.goal ?? preferences.goal,
    approvalMode,
    models,
    onPreferencesChanged: (prefs) => {
      void persistPreferences(prefs);
    },
  });

  const onSigTerm = () => tui.close();
  process.on("SIGTERM", onSigTerm);
  process.on("SIGHUP", onSigTerm);
  try {
    await tui.run();
  } finally {
    process.off("SIGTERM", onSigTerm);
    process.off("SIGHUP", onSigTerm);
    const { sessionId, model, planMode, goal } = tui.resumeState;
    await persistPreferences({ model, planMode, goal });
    if (sessionId) {
      const quotedId = "'" + sessionId.replaceAll("'", "'\\''") + "'";
      console.log(`Resume this chat with novidia --session ${quotedId}`);
    }
  }
}

if (import.meta.main) {
  void main().catch((error) => {
    console.error(error instanceof Error ? error.message : String(error));
    process.exit(1);
  });
}
