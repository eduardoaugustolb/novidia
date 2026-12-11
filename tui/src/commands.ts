import { basename } from "node:path";
import { applyBackendUpdateViaApi, fetchBackendUpdateStatus } from "./update";
import {
  DEFAULT_MODELS,
  normalizeApprovalMode,
  resolveModelAlias,
  type ApprovalMode,
  type ModelCatalogItem,
  type NovidiaBackendClient,
  type SessionDetail,
  type SessionSummary,
  type SkillCommandInfo,
} from "./backend-client";
import {
  formatApprovalModeBadge,
  formatModelLabel,
  formatTurnDiffSummary,
} from "./format";

export interface SlashCommandSpec {
  name: string;
  aliases: readonly string[];
  usage: string;
  description: string;
  argHints?: readonly string[];
}

export const SLASH_COMMANDS: readonly SlashCommandSpec[] = [
  {
    name: "new",
    aliases: [],
    usage: "/new [title]",
    description: "Create a new session in the current workspace",
  },
  {
    name: "sessions",
    aliases: ["session"],
    usage: "/sessions [id]",
    description: "Open the session picker or switch to session <id>",
  },
  {
    name: "model",
    aliases: ["m"],
    usage: "/model [id]",
    description: "Switch active model (or open model picker)",
    argHints: ["orchestrator", "glm", "minimax", "inkling", "kimi"],
  },
  {
    name: "skills",
    aliases: [],
    usage: "/skills",
    description: "List skills available as /skill:<name>",
  },
  {
    name: "mode",
    aliases: ["approval"],
    usage: "/mode [normal|accept_edits|yolo]",
    description: "View or change tool approval mode",
    argHints: ["normal", "accept_edits", "yolo"],
  },
  {
    name: "btw",
    aliases: [],
    usage: "/btw <question>",
    description: "Ask a side question without interrupting the main session",
  },
  {
    name: "plan",
    aliases: [],
    usage: "/plan [on|off|task]",
    description: "Toggle plan mode or ask the agent to draft an implementation plan",
    argHints: ["on", "off"],
  },
  {
    name: "goal",
    aliases: [],
    usage: "/goal [objective|show|clear]",
    description: "Set, show or clear the current session goal",
  },
  {
    name: "compact",
    aliases: [],
    usage: "/compact",
    description: "Compact session conversation history",
  },
  {
    name: "diff",
    aliases: [],
    usage: "/diff",
    description: "Show file changes recorded in the current session",
  },
  {
    name: "backend",
    aliases: ["status"],
    usage: "/backend",
    description: "Inspect shared Novidia backend status and orchestrator state",
  },
  {
    name: "help",
    aliases: ["h", "?"],
    usage: "/help",
    description: "Show slash commands and keyboard shortcuts",
  },
  {
    name: "update",
    aliases: [],
    usage: "/update [apply]",
    description: "Check or apply Novidia backend updates",
  },
  {
    name: "quit",
    aliases: ["exit", "q"],
    usage: "/quit",
    description: "Exit the Novidia CLI",
  },
];

export interface ParsedSlashCommand {
  name: string;
  args: string;
  raw: string;
}

export function parseSlashCommand(input: string): ParsedSlashCommand | null {
  const trimmed = input.trim();
  if (!trimmed.startsWith("/")) return null;
  const body = trimmed.slice(1);
  if (!body) return { name: "help", args: "", raw: trimmed };
  const spaceIdx = body.search(/\s/);
  if (spaceIdx === -1) {
    return { name: body.toLowerCase(), args: "", raw: trimmed };
  }
  return {
    name: body.slice(0, spaceIdx).toLowerCase(),
    args: body.slice(spaceIdx + 1).trim(),
    raw: trimmed,
  };
}

export function findSlashCommandSpec(name: string): SlashCommandSpec | undefined {
  const lower = name.toLowerCase();
  return SLASH_COMMANDS.find(
    (cmd) => cmd.name === lower || cmd.aliases.includes(lower),
  );
}

export function matchSlashCommands(input: string): SlashCommandSpec[] {
  const trimmed = input.trimStart();
  if (!trimmed.startsWith("/")) return [];
  const prefix = trimmed.slice(1).split(/\s+/)[0]?.toLowerCase() ?? "";
  if (!prefix) return [...SLASH_COMMANDS];
  return SLASH_COMMANDS.filter(
    (cmd) =>
      cmd.name.startsWith(prefix) ||
      cmd.aliases.some((alias) => alias.startsWith(prefix)),
  );
}

export interface SlashCommandContext {
  client: NovidiaBackendClient;
  cwd: string;
  sessionId: string;
  model: string;
  approvalMode: ApprovalMode;
  planMode: boolean;
  goal?: string;
  color?: boolean;
  availableModels?: readonly ModelCatalogItem[];
  availableSkills?: readonly SkillCommandInfo[];
  refreshSkills?: () => Promise<readonly SkillCommandInfo[]>;
  setSession(session: SessionDetail): void;
  setModel(model: string): void;
  setApprovalMode(mode: ApprovalMode): void;
  setPlanMode(enabled: boolean): void;
  setGoal(goal: string | undefined): void;
  print(text: string): void;
  printError(text: string): void;
  openSessionPicker?: (sessions: SessionSummary[]) => void;
  openModelPicker?: () => void;
  quit?: () => void;
  onSessionMessageSent?: () => void;
}

export interface SlashCommandResult {
  handled: boolean;
  shouldQuit?: boolean;
}

export function formatHelpText(): string {
  const lines = [
    "Slash Commands:",
    ...SLASH_COMMANDS.map((cmd) => `  ${cmd.usage.padEnd(34)} ${cmd.description}`),
    "",
    "Keyboard Shortcuts:",
    "  Shift+Tab     Cycle approval mode (Normal -> Accept Edits -> YOLO)",
    "  Alt+M         Open model picker (Ctrl+M with extended keyboard support)",
    "  Ctrl+C        Cancel active turn (press again / when idle to exit)",
    "  Ctrl+L        Redraw screen",
    "  Ctrl+V        Paste clipboard text or attach a PNG",
    "  Esc           Remove the last attached image from the draft",
    "  Shift+Enter   Insert newline in prompt (or Alt+Enter / Ctrl+J)",
    "  Tab           Complete a slash command or mention",
    "  @file         Mention a workspace file",
    "  $skill        Mention a skill",
  ];
  return lines.join("\n");
}

export async function executeSlashCommand(
  ctx: SlashCommandContext,
  input: string,
): Promise<SlashCommandResult> {
  const parsed = parseSlashCommand(input);
  if (!parsed) return { handled: false };

  if (parsed.name.startsWith("skill:")) {
    const name = parsed.name.slice("skill:".length);
    const skills = ctx.availableSkills ?? await ctx.client.listSkills(ctx.cwd);
    if (!skills.some((skill) => skill.name === name)) {
      ctx.printError(`Skill "${name}" is unavailable. Run /skills to refresh the list.`);
    } else {
      await ctx.client.sendMessage(ctx.sessionId, {
        text: parsed.args ? `/skill:${name} ${parsed.args}` : `/skill:${name}`,
        model: ctx.model,
        planMode: ctx.planMode,
      });
      ctx.onSessionMessageSent?.();
    }
    return { handled: true };
  }

  const spec = findSlashCommandSpec(parsed.name);
  if (!spec) {
    ctx.printError(`Unknown command "/${parsed.name}". Type /help for available commands.`);
    return { handled: true };
  }

  switch (spec.name) {
    case "skills": {
      const skills = await (ctx.refreshSkills?.() ?? ctx.client.listSkills(ctx.cwd));
      ctx.print(skills.length
        ? skills.map((skill) => `  /skill:${skill.name}  ${skill.description}`).join("\n")
        : "No interactive skills available.");
      return { handled: true };
    }
    case "help": {
      ctx.print(formatHelpText());
      return { handled: true };
    }

    case "quit": {
      ctx.quit?.();
      return { handled: true, shouldQuit: true };
    }

    case "new": {
      const title = parsed.args || undefined;
      const created = await ctx.client.createSession({
        title,
        model: ctx.model,
        workspace: ctx.cwd,
      });
      ctx.setSession(created);
      ctx.print(`Started new session ${created.id} (${created.title})`);
      return { handled: true };
    }

    case "sessions": {
      const targetArg = parsed.args.trim();
      let sessions: SessionSummary[] = [];
      if (!targetArg || /^\d+$/.test(targetArg)) {
        const summaries = await ctx.client.listSessions(ctx.cwd);
        const entries = await Promise.all(summaries.map(async (summary) => {
          const detail = (summary.messageCount ?? summary.message_count ?? 0) > 0
            ? await ctx.client.getSession(summary.id).catch(() => undefined)
            : undefined;
          const last = detail?.messages.findLast((message) => message.role === "user" || message.role === "assistant");
          const activity = Date.parse(last?.createdAt ?? last?.created_at ?? summary.createdAt ?? summary.created_at ?? "") || 0;
          const session = detail && !targetArg && ctx.openSessionPicker
            ? await ctx.client.nameSessionFromPrompt(summary, detail).catch(() => detail)
            : summary;
          return { session: { ...summary, title: session.title }, activity };
        }));
        sessions = entries.sort((a, b) => b.activity - a.activity).map(({ session }) => session);
        if (ctx.openSessionPicker) {
          sessions = sessions.filter((s) => (s.messageCount ?? s.message_count ?? 0) > 0 && (!s.archived || s.id === ctx.sessionId));
          if (!targetArg) {
            ctx.openSessionPicker(sessions);
            return { handled: true };
          }
        }
      }
      if (targetArg) {
        let targetId = targetArg;
        if (/^\d+$/.test(targetArg)) {
          const idx = Number(targetArg) - 1;
          if (idx >= 0 && idx < sessions.length) {
            targetId = sessions[idx]!.id;
          }
        }
        const detail = await ctx.client.getSession(targetId);
        ctx.setSession(detail);
        ctx.print(
          `Switched to session ${detail.id} (${detail.title || "Untitled"}) [${detail.messages.length} messages]`,
        );
        return { handled: true };
      }

      if (sessions.length === 0) {
        ctx.print(`No sessions found for workspace ${ctx.cwd}. Use /new to create one.`);
        return { handled: true };
      }
      const lines = [`Sessions for ${basename(ctx.cwd) || ctx.cwd}:`];
      sessions.forEach((s, index) => {
        const activeMark = s.id === ctx.sessionId ? "*" : " ";
        const count = s.messageCount ?? s.message_count ?? 0;
        lines.push(
          `  ${activeMark} [${index + 1}] ${s.id}  ${s.title || "Untitled"}  (${s.state}, ${count} msgs)`,
        );
      });
      lines.push("Use /sessions <id or #> to switch.");
      ctx.print(lines.join("\n"));
      return { handled: true };
    }

    case "model": {
      if (!parsed.args) {
        if (ctx.openModelPicker) {
          ctx.openModelPicker();
          return { handled: true };
        }
        const models = ctx.availableModels?.length ? ctx.availableModels : DEFAULT_MODELS;
        const lines = [
          `Active model: ${formatModelLabel(ctx.model)} (${ctx.model})`,
          "Available models:",
          ...models.map((m) => `  ${m.id === ctx.model ? "*" : " "} ${m.id} (${m.name})`),
        ];
        ctx.print(lines.join("\n"));
        return { handled: true };
      }
      const resolved = resolveModelAlias(parsed.args);
      ctx.setModel(resolved);
      ctx.print(`Active model set to ${formatModelLabel(resolved)} (${resolved})`);
      return { handled: true };
    }

    case "mode": {
      if (!parsed.args) {
        ctx.print(
          `Approval mode: ${formatApprovalModeBadge(ctx.approvalMode, { color: ctx.color })} (${ctx.approvalMode})\nUsage: /mode normal | accept_edits | yolo`,
        );
        return { handled: true };
      }
      const next =
        parsed.args.toLowerCase() === "next"
          ? await ctx.client.cycleApprovalMode(ctx.approvalMode)
          : (() => {
              const normalized = normalizeApprovalMode(parsed.args);
              if (!normalized) return null;
              return ctx.client.setApprovalMode(normalized);
            })();
      if (!next) {
        ctx.printError(`Invalid mode "${parsed.args}". Choose normal, accept_edits, or yolo.`);
        return { handled: true };
      }
      const updated = await next;
      ctx.setApprovalMode(updated);
      ctx.print(`Approval mode set to ${formatApprovalModeBadge(updated, { color: ctx.color })}`);
      return { handled: true };
    }

    case "update": {
      const arg = parsed.args.trim().toLowerCase();
      if (arg === "apply" || arg === "--apply") {
        const res = await applyBackendUpdateViaApi({ backendUrl: ctx.client.baseUrl });
        if (!res.ok) {
          ctx.printError(`Update failed: ${res.error ?? "unknown error"}`);
        } else {
          ctx.print(
            `Backend updated: v${res.from ?? "?"} -> v${res.to ?? "?"}${res.restartRequired ? " (restarting...)" : ""}`,
          );
        }
        return { handled: true };
      }
      const status = await fetchBackendUpdateStatus({
        backendUrl: ctx.client.baseUrl,
        force: arg === "force" || arg === "--force",
      });
      if (!status) {
        ctx.printError("Could not reach backend /api/update/status.");
        return { handled: true };
      }
      if (status.error) {
        ctx.printError(`Update check failed: ${status.error}`);
        return { handled: true };
      }
      if (status.updateAvailable && status.tag) {
        ctx.print(`Update available: ${status.tag} (current: v${status.current ?? "?"}). Run /update apply or novidia update.`);
      } else {
        ctx.print(`Novidia is up to date (v${status.current ?? "?"}).`);
      }
      return { handled: true };
    }

    case "btw": {
      if (!parsed.args) {
        ctx.printError("Usage: /btw <question>");
        return { handled: true };
      }
      const res = await ctx.client.askBtw(ctx.sessionId, parsed.args, ctx.model);
      const label = res.model ? ` (${formatModelLabel(res.model)})` : "";
      ctx.print(`[btw${label}] ${res.answer}`);
      return { handled: true };
    }

    case "plan": {
      const arg = parsed.args.trim();
      const lower = arg.toLowerCase();
      if (!arg) {
        const next = !ctx.planMode;
        ctx.setPlanMode(next);
        ctx.print(`Plan mode ${next ? "enabled (read-only planning guidance)" : "disabled"}.`);
        return { handled: true };
      }
      if (lower === "on") {
        ctx.setPlanMode(true);
        ctx.print("Plan mode enabled.");
        return { handled: true };
      }
      if (lower === "off" || lower === "clear") {
        ctx.setPlanMode(false);
        ctx.print("Plan mode disabled.");
        return { handled: true };
      }
      ctx.setPlanMode(true);
      await ctx.client.sendMessage(ctx.sessionId, {
        text: arg,
        model: ctx.model,
        planMode: true,
      });
      ctx.onSessionMessageSent?.();
      return { handled: true };
    }

    case "goal": {
      const arg = parsed.args.trim();
      const lower = arg.toLowerCase();
      if (!arg || lower === "show") {
        ctx.print(ctx.goal ? `Goal: ${ctx.goal}` : "No goal set. Usage: /goal <objective>");
        return { handled: true };
      }
      if (lower === "clear" || lower === "off") {
        ctx.setGoal(undefined);
        ctx.print("Goal cleared.");
        await ctx.client.sendMessage(ctx.sessionId, {
          text: "Encerre o objetivo atual da sessão: chame set_goal no objetivo corrente com status \"paused\" e confirme. Não defina um objetivo novo.",
          model: ctx.model,
        });
        ctx.onSessionMessageSent?.();
        return { handled: true };
      }
      ctx.setGoal(arg);
      ctx.print(`Goal set: ${arg}`);
      await ctx.client.sendMessage(ctx.sessionId, {
        text: `Defina o objetivo atual da sessão usando a tool set_goal com objective ${JSON.stringify(arg)} e critérios derivados dele (status "active"). Depois prossiga com o trabalho para atingir esse objetivo, registrando progresso com evidência real.`,
        model: ctx.model,
      });
      ctx.onSessionMessageSent?.();
      return { handled: true };
    }

    case "compact": {
      await ctx.client.sendMessage(ctx.sessionId, {
        text: "/compact",
        model: ctx.model,
      });
      ctx.onSessionMessageSent?.();
      ctx.print("Requested session compaction…");
      return { handled: true };
    }

    case "diff": {
      const res = await ctx.client.getSessionDiffs(ctx.sessionId);
      ctx.print(
        formatTurnDiffSummary(res.diffs ?? [], {
          color: ctx.color,
          includePatches: true,
        }),
      );
      return { handled: true };
    }

    case "backend": {
      const [info, state] = await Promise.all([
        ctx.client.getBackendInfo(),
        ctx.client.getBackendState().catch(() => null),
      ]);
      const lines = [
        `Backend URL:   ${info.url}`,
        `Backend PID:   ${info.pid || "unknown"}`,
        `Version:       ${info.version}`,
        `Rust Host:     ${info.host_connected ? `connected (${info.host_url})` : "disconnected"}`,
      ];
      if (state) {
        const accounts = Array.isArray((state as Record<string, unknown>).accounts)
          ? ((state as Record<string, unknown>).accounts as Array<Record<string, unknown>>)
          : [];
        const activeReqs = Array.isArray((state as Record<string, unknown>).activeRequests)
          ? ((state as Record<string, unknown>).activeRequests as unknown[]).length
          : 0;
        const orch = (state as Record<string, unknown>).orchestrator as
          | { config?: { strategy?: string }; summary?: { leader?: string | null } }
          | undefined;
        lines.push(`Accounts:      ${accounts.length}`);
        lines.push(`Active Reqs:   ${activeReqs}`);
        if (orch) {
          lines.push(
            `Orchestrator:  strategy=${orch.config?.strategy ?? "balanced"}, leader=${orch.summary?.leader ?? "auto"}`,
          );
        }
      }
      ctx.print(lines.join("\n"));
      return { handled: true };
    }

    default:
      return { handled: false };
  }
}
