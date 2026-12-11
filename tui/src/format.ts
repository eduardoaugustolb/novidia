import { basename } from "node:path";
import type {
  ApprovalMode,
  FileDiffEntry,
  PendingApproval,
  ToolSummary,
} from "./backend-client";

export type RiskLevel = "read" | "edit" | "command" | "destructive";

/**
 * Mirrors Kimi Code's `ToolInputDisplay` discriminated union for structured
 * client-side tool input summarization when server `ToolSummary` is absent.
 */
export type ToolInputDisplay =
  | {
      kind: "command";
      command: string;
      cwd?: string;
      description?: string;
      language?: "bash";
    }
  | {
      kind: "file_io";
      operation: "read" | "write" | "edit" | "glob" | "grep";
      path: string;
      detail?: string;
      content?: string;
      before?: string;
      after?: string;
    }
  | {
      kind: "diff";
      path: string;
      before: string;
      after: string;
      hunks?: number;
    }
  | {
      kind: "search";
      query: string;
      scope?: string;
    }
  | {
      kind: "url_fetch";
      url: string;
      method?: string;
    }
  | {
      kind: "agent_call";
      agent_name: string;
      prompt: string;
      background?: boolean;
    }
  | {
      kind: "skill_call";
      skill_name: string;
      args?: string;
    }
  | {
      kind: "todo_list";
      items: Array<{ title: string; status: string }>;
    }
  | {
      kind: "generic";
      summary: string;
      detail?: unknown;
    };

export interface NormalizedToolSummary {
  humanTitle: string;
  humanDescription: string;
  target: string | null;
  riskLevel: RiskLevel;
  diffStats: [number, number] | null;
  display: ToolInputDisplay;
}

export interface FormatOptions {
  color?: boolean;
  width?: number;
}

const ANSI_RE = /\x1b\[[0-9;]*[A-Za-z]/g;

export function stripAnsi(text: string): string {
  return text.replace(ANSI_RE, "");
}

export function visibleWidth(text: string): number {
  return [...stripAnsi(text)].length;
}

export function truncateWidth(text: string, maxWidth: number, ellipsis = "…"): string {
  if (maxWidth <= 0) return "";
  const plain = stripAnsi(text);
  const chars = [...plain];
  if (chars.length <= maxWidth) return text;
  if (maxWidth === 1) return ellipsis;
  return chars.slice(0, maxWidth - 1).join("") + ellipsis;
}

function shouldColor(options?: FormatOptions): boolean {
  if (options?.color !== undefined) return options.color;
  if (process.env.NO_COLOR !== undefined && process.env.NO_COLOR !== "") return false;
  return Boolean(process.stdout.isTTY);
}

function makeStyle(useColor: boolean) {
  const wrap = (code: string, close: string) => (text: string) =>
    useColor ? `\x1b[${code}m${text}\x1b[${close}m` : text;
  return {
    bold: wrap("1", "22"),
    dim: wrap("2", "22"),
    italic: wrap("3", "23"),
    underline: wrap("4", "24"),
    cyan: wrap("36", "39"),
    green: wrap("32", "39"),
    yellow: wrap("33", "39"),
    red: wrap("31", "39"),
    magenta: wrap("35", "39"),
    blue: wrap("34", "39"),
    gray: wrap("90", "39"),
    brightCyan: wrap("96", "39"),
    brightGreen: wrap("92", "39"),
    brightYellow: wrap("93", "39"),
    brightRed: wrap("91", "39"),
    bgRed: wrap("41;97", "49;39"),
    bgYellow: wrap("43;30", "49;39"),
    bgCyan: wrap("46;30", "49;39"),
    bgGreen: wrap("42;30", "49;39"),
  };
}

function asRecord(value: unknown): Record<string, unknown> {
  if (value && typeof value === "object" && !Array.isArray(value)) {
    return value as Record<string, unknown>;
  }
  if (typeof value === "string") {
    try {
      const parsed = JSON.parse(value);
      if (parsed && typeof parsed === "object" && !Array.isArray(parsed)) {
        return parsed as Record<string, unknown>;
      }
    } catch {
      // Non-JSON string arguments.
    }
  }
  return {};
}

function pickStr(obj: Record<string, unknown>, ...keys: string[]): string | undefined {
  for (const key of keys) {
    const val = obj[key];
    if (typeof val === "string" && val.trim().length > 0) return val;
  }
  return undefined;
}

function firstLine(text: string): string {
  const idx = text.indexOf("\n");
  return idx === -1 ? text : text.slice(0, idx);
}

function truncateStr(text: string, maxChars: number): string {
  const chars = [...text];
  if (chars.length <= maxChars) return text;
  return chars.slice(0, Math.max(1, maxChars - 1)).join("") + "…";
}

function compactPath(target: string): string {
  const trimmed = target.trim();
  if (trimmed === ".") return ".";
  const base = basename(trimmed);
  return truncateStr(base || trimmed, 48);
}

export function computeDiffStats(before: string, after: string): [number, number] {
  const oldLines = before === "" ? [] : before.split(/\r?\n/);
  const newLines = after === "" ? [] : after.split(/\r?\n/);
  let prefix = 0;
  while (
    prefix < oldLines.length &&
    prefix < newLines.length &&
    oldLines[prefix] === newLines[prefix]
  ) {
    prefix++;
  }
  let suffix = 0;
  while (
    prefix + suffix < oldLines.length &&
    prefix + suffix < newLines.length &&
    oldLines[oldLines.length - 1 - suffix] === newLines[newLines.length - 1 - suffix]
  ) {
    suffix++;
  }
  const removed = Math.max(0, oldLines.length - prefix - suffix);
  const added = Math.max(0, newLines.length - prefix - suffix);
  return [added, removed];
}

export function toToolInputDisplay(toolName: string, rawArgs: unknown): ToolInputDisplay {
  const args = asRecord(rawArgs);
  const name = toolName.trim().toLowerCase();

  if (["run_command", "bash", "shell", "exec"].includes(name)) {
    return {
      kind: "command",
      command: pickStr(args, "command", "cmd") ?? "",
      cwd: pickStr(args, "cwd", "workdir"),
      description: pickStr(args, "description"),
      language: "bash",
    };
  }

  if (["edit_file", "edit", "replace_file_content", "apply_patch"].includes(name)) {
    const path = pickStr(args, "file_path", "path", "target_file") ?? "";
    const before = pickStr(args, "old_string", "oldText", "before") ?? "";
    const after = pickStr(args, "new_string", "newText", "after") ?? "";
    if (before || after) {
      return { kind: "diff", path, before, after };
    }
    return { kind: "file_io", operation: "edit", path };
  }

  if (["write_file", "write", "create_file"].includes(name)) {
    return {
      kind: "file_io",
      operation: "write",
      path: pickStr(args, "file_path", "path", "target_file") ?? "",
      content: typeof args.content === "string" ? args.content : undefined,
    };
  }

  if (["read_file", "read", "view_file"].includes(name)) {
    return {
      kind: "file_io",
      operation: "read",
      path: pickStr(args, "file_path", "path", "target_file") ?? "",
    };
  }

  if (["glob", "find_files", "list_directory", "list"].includes(name)) {
    return {
      kind: "file_io",
      operation: "glob",
      path: pickStr(args, "path", "workdir", "pattern") ?? ".",
      detail: pickStr(args, "pattern"),
    };
  }

  if (["grep", "search", "search_files", "ripgrep"].includes(name)) {
    return {
      kind: "search",
      query: pickStr(args, "pattern", "query", "q") ?? "",
      scope: pickStr(args, "path", "workdir"),
    };
  }

  if (["web_fetch", "fetch_url", "http_request"].includes(name) || args.url) {
    return {
      kind: "url_fetch",
      url: pickStr(args, "url") ?? "",
      method: pickStr(args, "method"),
    };
  }

  if (["spawn_agent", "subagent", "agent"].includes(name)) {
    return {
      kind: "agent_call",
      agent_name: pickStr(args, "agent_name", "name", "role") ?? "subagent",
      prompt: pickStr(args, "prompt", "task") ?? "",
      background: Boolean(args.background),
    };
  }

  if (["skill", "run_skill"].includes(name)) {
    return {
      kind: "skill_call",
      skill_name: pickStr(args, "skill_name", "skill", "name") ?? "",
      args: pickStr(args, "args", "input"),
    };
  }

  if (["todo_write", "todos"].includes(name) && Array.isArray(args.items)) {
    const items = args.items
      .filter((i): i is Record<string, unknown> => Boolean(i && typeof i === "object"))
      .map((i) => ({
        title: String(i.title ?? i.content ?? ""),
        status: String(i.status ?? "pending"),
      }));
    return { kind: "todo_list", items };
  }

  const target = pickStr(args, "file_path", "path", "destination", "source", "pattern", "workdir", "url");
  return {
    kind: "generic",
    summary: target ? `${toolName}: ${compactPath(target)}` : `Run ${toolName}`,
    detail: rawArgs,
  };
}

function normalizeRiskLevel(raw: unknown, fallback: RiskLevel): RiskLevel {
  if (typeof raw !== "string") return fallback;
  const v = raw.trim().toLowerCase();
  if (v === "read" || v === "edit" || v === "command" || v === "destructive") {
    return v;
  }
  return fallback;
}

function normalizeDiffStats(raw: unknown): [number, number] | null {
  if (!Array.isArray(raw) || raw.length < 2) return null;
  const a = Number(raw[0]);
  const b = Number(raw[1]);
  if (!Number.isFinite(a) || !Number.isFinite(b)) return null;
  return [a, b];
}

export function normalizeServerToolSummary(
  summary: ToolSummary | null | undefined,
): Partial<Omit<NormalizedToolSummary, "display">> | null {
  if (!summary || typeof summary !== "object") return null;
  const title = summary.humanTitle ?? summary.human_title;
  const desc = summary.humanDescription ?? summary.human_description;
  const risk = summary.riskLevel ?? summary.risk_level;
  const stats = summary.diffStats ?? summary.diff_stats;
  if (!title && !desc) return null;
  return {
    humanTitle: title ?? undefined,
    humanDescription: desc ?? undefined,
    target: summary.target ?? null,
    riskLevel: risk ? normalizeRiskLevel(risk, "read") : undefined,
    diffStats: normalizeDiffStats(stats),
  };
}

export function summarizeToolCall(
  toolName: string,
  rawArgs: unknown,
  serverSummary?: ToolSummary | null,
): NormalizedToolSummary {
  const args = asRecord(rawArgs);
  const display = toToolInputDisplay(toolName, rawArgs);
  const server = normalizeServerToolSummary(serverSummary);
  const name = toolName.trim().toLowerCase();

  let fallbackTitle = `Run ${toolName}`;
  let fallbackDescription = `Invoke tool ${toolName}`;
  let fallbackTarget: string | null =
    pickStr(args, "file_path", "path", "destination", "source", "pattern", "workdir", "url") ?? null;
  let fallbackRisk: RiskLevel = "read";
  let fallbackStats: [number, number] | null = null;

  switch (display.kind) {
    case "command": {
      const cmdLine = truncateStr(firstLine(display.command.trim()), 48);
      fallbackTarget = display.command.trim() ? truncateStr(firstLine(display.command.trim()), 120) : null;
      fallbackTitle = display.description
        ? truncateStr(display.description, 60)
        : cmdLine
          ? `Run \`${cmdLine}\``
          : "Run shell command";
      fallbackDescription = display.command.trim()
        ? `Execute shell command: ${truncateStr(firstLine(display.command.trim()), 140)}`
        : "Execute a shell command in the workspace";
      fallbackRisk = "command";
      break;
    }
    case "diff": {
      const stats = computeDiffStats(display.before, display.after);
      fallbackTarget = display.path || null;
      fallbackStats = stats[0] > 0 || stats[1] > 0 ? stats : null;
      fallbackTitle = display.path ? `Edit ${compactPath(display.path)}` : "Edit file";
      fallbackDescription = display.path
        ? fallbackStats
          ? `Modify ${display.path} (+${fallbackStats[0]} -${fallbackStats[1]} lines)`
          : `Modify ${display.path}`
        : "Modify file contents";
      fallbackRisk = "edit";
      break;
    }
    case "file_io": {
      fallbackTarget = display.path || null;
      if (display.operation === "write") {
        const lines = display.content ? display.content.split(/\r?\n/).length : 0;
        fallbackStats = lines > 0 ? [lines, 0] : null;
        fallbackTitle = display.path ? `Write ${compactPath(display.path)}` : "Write file";
        fallbackDescription = display.path
          ? lines > 0
            ? `Write ${lines} lines to ${display.path}`
            : `Write file ${display.path}`
          : "Write file contents";
        fallbackRisk = "edit";
      } else if (display.operation === "edit") {
        fallbackTitle = display.path ? `Edit ${compactPath(display.path)}` : "Edit file";
        fallbackDescription = display.path ? `Modify ${display.path}` : "Modify file contents";
        fallbackRisk = "edit";
      } else if (display.operation === "glob") {
        fallbackTitle = display.detail
          ? `Search \`${truncateStr(display.detail, 36)}\``
          : display.path
            ? `List ${compactPath(display.path)}`
            : "List directory";
        fallbackDescription = display.path
          ? `List entries in ${display.path}`
          : "List workspace directory entries";
        fallbackRisk = "read";
      } else {
        fallbackTitle = display.path ? `Read ${compactPath(display.path)}` : "Read file";
        fallbackDescription = display.path ? `Read contents of ${display.path}` : "Read file contents";
        fallbackRisk = "read";
      }
      break;
    }
    case "search": {
      fallbackTarget = display.query || display.scope || null;
      fallbackTitle = display.query ? `Search \`${truncateStr(display.query, 36)}\`` : `Search (${toolName})`;
      fallbackDescription = display.query
        ? `Search workspace for pattern \`${truncateStr(display.query, 80)}\``
        : "Search workspace files";
      fallbackRisk = "read";
      break;
    }
    case "url_fetch": {
      fallbackTarget = display.url || null;
      fallbackTitle = display.url ? `Fetch ${truncateStr(display.url, 48)}` : "Fetch URL";
      fallbackDescription = display.url ? `${display.method ?? "GET"} ${display.url}` : "Fetch remote URL";
      fallbackRisk = "read";
      break;
    }
    case "agent_call": {
      fallbackTarget = display.agent_name;
      fallbackTitle = `Subagent ${display.agent_name}`;
      fallbackDescription = display.prompt
        ? truncateStr(firstLine(display.prompt), 120)
        : `Delegate task to ${display.agent_name}`;
      fallbackRisk = "command";
      break;
    }
    case "skill_call": {
      fallbackTarget = display.skill_name || null;
      fallbackTitle = display.skill_name ? `Skill ${display.skill_name}` : "Run skill";
      fallbackDescription = display.args
        ? `Invoke skill ${display.skill_name} (${truncateStr(display.args, 80)})`
        : `Invoke skill ${display.skill_name || toolName}`;
      fallbackRisk = "read";
      break;
    }
    case "todo_list": {
      fallbackTitle = `Update tasks (${display.items.length})`;
      fallbackDescription = `Track ${display.items.length} task item(s)`;
      fallbackRisk = "read";
      break;
    }
    default: {
      if (["delete_file", "delete", "rm"].includes(name) || args.destructive === true) {
        fallbackTitle = fallbackTarget ? `Delete ${compactPath(fallbackTarget)}` : "Delete file";
        fallbackDescription = fallbackTarget ? `Permanently delete ${fallbackTarget}` : "Permanently delete file";
        fallbackRisk = "destructive";
      } else if (["move_file", "move"].includes(name)) {
        const src = pickStr(args, "source") ?? "";
        const dst = pickStr(args, "destination") ?? "";
        fallbackTitle = dst ? `Move to ${compactPath(dst)}` : "Move file";
        fallbackDescription = src && dst ? `Move ${src} -> ${dst}` : "Move or rename path";
        fallbackRisk = "edit";
      } else if (["create_directory", "mkdir"].includes(name)) {
        fallbackTitle = fallbackTarget ? `Create directory ${compactPath(fallbackTarget)}` : "Create directory";
        fallbackDescription = fallbackTarget ? `Create directory ${fallbackTarget}` : "Create directory in workspace";
        fallbackRisk = "edit";
      } else {
        fallbackTitle = fallbackTarget ? `${toolName}: ${compactPath(fallbackTarget)}` : `Run ${toolName}`;
        fallbackDescription = fallbackTarget ? `Invoke ${toolName} on ${fallbackTarget}` : `Invoke tool ${toolName}`;
      }
      break;
    }
  }

  return {
    humanTitle: server?.humanTitle ?? fallbackTitle,
    humanDescription: server?.humanDescription ?? fallbackDescription,
    target: server?.target !== undefined ? server.target : fallbackTarget,
    riskLevel: server?.riskLevel ?? fallbackRisk,
    diffStats: server?.diffStats !== undefined ? server.diffStats : fallbackStats,
    display,
  };
}

export function formatModelLabel(modelId: string | null | undefined): string {
  const id = (modelId ?? "").trim();
  if (!id || id === "orchestrator") return "Orchestrator";
  if (id === "z-ai/glm-5.3-flash") return "GLM";
  if (id === "minimaxai/minimax-m3.1-flash") return "MiniMax";
  if (id === "thinkingmachines/inkling-2-mini") return "Inkling";
  if (id === "moonshotai/kimi-k3.1-pro") return "Kimi";
  return id.includes("/") ? id.split("/").pop() || id : id;
}

export function formatApprovalModeBadge(
  mode: ApprovalMode,
  options?: FormatOptions,
): string {
  const s = makeStyle(shouldColor(options));
  switch (mode) {
    case "normal":
      return s.cyan("[Normal]");
    case "accept_edits":
      return s.yellow("[Accept Edits]");
    case "yolo":
      return s.red("[YOLO]");
  }
}

function formatRiskBadge(risk: RiskLevel, useColor: boolean): string {
  const s = makeStyle(useColor);
  switch (risk) {
    case "read":
      return s.cyan("READ");
    case "edit":
      return s.yellow("EDIT");
    case "command":
      return s.magenta("CMD");
    case "destructive":
      return s.red("DESTRUCTIVE");
  }
}

export function formatToolCallCard(
  call: {
    name: string;
    arguments?: unknown;
    summary?: ToolSummary | null;
  },
  options?: FormatOptions,
): string {
  const useColor = shouldColor(options);
  const s = makeStyle(useColor);
  const summary = summarizeToolCall(call.name, call.arguments ?? {}, call.summary);
  const badge = formatRiskBadge(summary.riskLevel, useColor);
  const stats = summary.diffStats
    ? ` ${s.green(`+${summary.diffStats[0]}`)} ${s.red(`-${summary.diffStats[1]}`)}`
    : "";
  const header = `${s.cyan("▸")} ${s.bold(summary.humanTitle)} ${s.dim(`[${badge}]`)}${stats}`;
  const detailLines: string[] = [];
  if (summary.humanDescription && summary.humanDescription !== summary.humanTitle) {
    detailLines.push(`  ${s.dim(summary.humanDescription)}`);
  }
  return [header, ...detailLines].join("\n");
}

export function formatToolResultCard(
  result: {
    name?: string;
    isError?: boolean;
    text?: string;
    maxLines?: number;
  },
  options?: FormatOptions,
): string {
  const useColor = shouldColor(options);
  const s = makeStyle(useColor);
  const isError = Boolean(result.isError);
  const icon = isError ? s.red("✕") : s.green("✓");
  const rawText = (result.text ?? "").trim();
  if (!rawText) {
    return `  ${icon} ${isError ? s.red("Tool failed") : s.dim("Done")}`;
  }
  const lines = rawText.split(/\r?\n/);
  const limit = result.maxLines ?? 4;
  const shown = lines.slice(0, limit).map((line) => `    ${s.dim(truncateStr(line, 120))}`);
  if (lines.length > limit) {
    shown.push(`    ${s.gray(`… (+${lines.length - limit} more lines)`)}`);
  }
  const title = result.name ? `${result.name} ` : "";
  return [`  ${icon} ${isError ? s.red(`${title}error`) : s.dim(`${title}result`)}`, ...shown].join("\n");
}

export function formatTurnDiffSummary(
  diffs: readonly FileDiffEntry[],
  options?: FormatOptions & { includePatches?: boolean },
): string {
  const useColor = shouldColor(options);
  const s = makeStyle(useColor);
  if (!diffs.length) {
    return s.dim("No file changes in this session.");
  }

  // Group by file path so cumulative diff summary reflects distinct files changed.
  const byFile = new Map<string, { operation: string; added: number; removed: number; patches: string[] }>();
  for (const entry of diffs) {
    const prev = byFile.get(entry.path) ?? {
      operation: entry.operation,
      added: 0,
      removed: 0,
      patches: [],
    };
    prev.operation = entry.operation;
    prev.added += Number(entry.added) || 0;
    prev.removed += Number(entry.removed) || 0;
    if (entry.patch) prev.patches.push(entry.patch);
    byFile.set(entry.path, prev);
  }

  let totalAdded = 0;
  let totalRemoved = 0;
  for (const item of byFile.values()) {
    totalAdded += item.added;
    totalRemoved += item.removed;
  }

  const fileCount = byFile.size;
  const fileWord = fileCount === 1 ? "file" : "files";
  const headline = `${s.bold(`${fileCount} ${fileWord} changed`)} ${s.green(`+${totalAdded}`)} ${s.red(`-${totalRemoved}`)}`;
  const lines = [headline];

  for (const [filePath, item] of byFile.entries()) {
    const opTag =
      item.operation === "create"
        ? s.green("A")
        : item.operation === "delete"
          ? s.red("D")
          : s.yellow("M");
    lines.push(`  ${opTag} ${filePath} ${s.green(`+${item.added}`)} ${s.red(`-${item.removed}`)}`);
    if (options?.includePatches && item.patches.length > 0) {
      for (const patch of item.patches) {
        for (const pLine of patch.split(/\r?\n/).slice(0, 20)) {
          if (pLine.startsWith("+") && !pLine.startsWith("+++")) {
            lines.push(`    ${s.green(pLine)}`);
          } else if (pLine.startsWith("-") && !pLine.startsWith("---")) {
            lines.push(`    ${s.red(pLine)}`);
          } else if (pLine.startsWith("@@")) {
            lines.push(`    ${s.cyan(pLine)}`);
          } else {
            lines.push(`    ${s.dim(pLine)}`);
          }
        }
      }
    }
  }

  return lines.join("\n");
}

export function formatApprovalPrompt(
  approval: PendingApproval,
  options?: FormatOptions & { showActions?: boolean },
): string {
  const useColor = shouldColor(options);
  const s = makeStyle(useColor);
  const serverSummary: ToolSummary | null =
    approval.humanTitle || approval.human_title || approval.humanDescription || approval.human_description
      ? {
          humanTitle: approval.humanTitle ?? approval.human_title ?? undefined,
          humanDescription: approval.humanDescription ?? approval.human_description ?? undefined,
          target: approval.target ?? undefined,
          riskLevel: approval.riskLevel ?? approval.risk_level ?? undefined,
          diffStats: approval.diffStats ?? approval.diff_stats ?? undefined,
        }
      : null;

  const summary = summarizeToolCall(approval.tool, approval.arguments, serverSummary);
  const width = Math.max(48, Math.min(options?.width ?? 76, 96));
  const inner = width - 4;
  const riskBadge = formatRiskBadge(summary.riskLevel, useColor);
  const borderColor = summary.riskLevel === "destructive" ? s.red : s.yellow;

  const statsStr = summary.diffStats
    ? ` (+${summary.diffStats[0]} -${summary.diffStats[1]})`
    : "";

  const heading = `${s.bold("Approval Required")} [${riskBadge}]${s.dim(statsStr)}`;
  if (options?.showActions === false && summary.display.kind === "command" && summary.display.command.trim()) {
    const command = summary.display.command
      .replace(/[\x00-\x1f\x7f-\x9f\u202a-\u202e\u2066-\u2069]/g,
        (char) => `\\u${char.charCodeAt(0).toString(16).padStart(4, "0")}`);
    return `${heading}\n${s.cyan("$")} ${command}\n`;
  }

  const rows: string[] = [
    heading,
    s.bold(truncateWidth(summary.humanTitle, inner)),
    s.dim(truncateWidth(summary.humanDescription, inner)),
  ];

  if (summary.target) {
    rows.push(`${s.dim("Target:")} ${s.cyan(truncateWidth(summary.target, Math.max(12, inner - 8)))}`);
  }

  if (options?.showActions === false) return rows.join("\n");

  rows.push(
    `${s.green("[y] Approve")}  ${s.cyan("[a] Always in session")}  ${s.red("[n] Deny")}`,
  );

  const top = borderColor(`╭${"─".repeat(width - 2)}╮`);
  const bottom = borderColor(`╰${"─".repeat(width - 2)}╯`);
  const body = rows.map((row) => {
    const pad = Math.max(0, inner - visibleWidth(row));
    return `${borderColor("│")} ${row}${" ".repeat(pad)} ${borderColor("│")}`;
  });
  return [top, ...body, bottom].join("\n");
}

type MarkdownStyle = ReturnType<typeof makeStyle>;

/** Inline markdown: code spans, links, bold, italic, strikethrough. */
function formatMarkdownInline(text: string, s: MarkdownStyle): string {
  const codeSpans: string[] = [];
  let out = text.replace(/`([^`\n]+)`/g, (_m, code: string) => {
    codeSpans.push(s.cyan(code));
    return `\u0000${codeSpans.length - 1}\u0000`;
  });
  out = out
    .replace(/<((?:https?|ftp):\/\/[^>\s]+)>/g, (_m, url: string) => s.underline(url))
    .replace(/!\[([^\]]*)\]\(([^)\s]+)\)/g, (_m, alt: string, url: string) =>
      `${s.underline(alt || url)}${alt ? s.dim(` (${url})`) : ""}`,
    )
    .replace(/\[([^\]]+)\]\(([^)\s]+)\)/g, (_m, label: string, url: string) =>
      label === url ? s.underline(label) : `${s.underline(label)}${s.dim(` (${url})`)}`,
    )
    .replace(/\*\*([^*\n]+)\*\*/g, (_m, bold: string) => s.bold(bold))
    .replace(/__([^_\n]+)__/g, (_m, bold: string) => s.bold(bold))
    .replace(/~~([^~\n]+)~~/g, (_m, struck: string) => s.dim(struck))
    .replace(/(^|[^\w*])\*([^*\n]+)\*(?![\w*])/g, (_m, pre: string, italic: string) => `${pre}${s.italic(italic)}`)
    .replace(/(^|[^\w])_([^_\n]+)_(?![\w])/g, (_m, pre: string, italic: string) => `${pre}${s.italic(italic)}`);
  return out.replace(/\u0000(\d+)\u0000/g, (_m, index: string) => codeSpans[Number(index)] ?? "");
}

function wrapPlainWords(text: string, width: number, firstIndent: string, restIndent: string): string[] {
  const words = text.split(/\s+/).filter(Boolean);
  if (words.length === 0) return [firstIndent.trimEnd()];
  const lines: string[] = [];
  let indent = firstIndent;
  let line = "";
  const pushWord = (word: string) => {
    if (line) line += " ";
    line += word;
  };
  for (let word of words) {
    const avail = Math.max(1, width - visibleWidth(indent));
    if ([...line].length === 0 && [...word].length > avail) {
      // Hard-split words longer than the line.
      const chars = [...word];
      for (let i = 0; i < chars.length; i += avail) {
        if (i > 0) {
          lines.push(indent + line);
          indent = restIndent;
          line = "";
        }
        line = chars.slice(i, i + avail).join("");
      }
      continue;
    }
    if (line && visibleWidth(indent) + [...line].length + 1 + [...word].length > width) {
      lines.push(indent + line);
      indent = restIndent;
      line = word;
    } else {
      pushWord(word);
    }
  }
  if (line) lines.push(indent + line);
  return lines;
}

function splitTableRow(line: string): string[] {
  const trimmed = line.trim().replace(/^\|/, "").replace(/\|$/, "");
  return trimmed.split("|").map((cell) => cell.trim());
}

function isTableSeparator(line: string): boolean {
  return /^\s*\|?[\s:|-]+\|?\s*$/.test(line) && line.includes("-") && line.includes("|");
}

/**
 * Renders markdown to terminal lines: headings, emphasis, inline code,
 * fenced code blocks, lists, task lists, blockquotes, rules, links and
 * pipe tables. Markers are consumed (no literal `**`/`#`/backticks) and
 * paragraphs wrap to `width`. Unclosed constructs (mid-stream) degrade
 * gracefully: emphasis stays literal until closed, an open fence renders
 * as a code block to the end of the text.
 */
export function renderMarkdown(text: string, options?: FormatOptions): string[] {
  const useColor = shouldColor(options);
  const s = makeStyle(useColor);
  const width = Math.max(10, options?.width ?? 80);
  const source = text.replace(/\t/g, "   ").split(/\r?\n/);
  const out: string[] = [];
  let i = 0;

  const styled = (plainLine: string, firstIndent = "", restIndent = firstIndent): string[] =>
    wrapPlainWords(plainLine, width, firstIndent, restIndent).map((line) => {
      const indent = line.match(/^\s*/)?.[0] ?? "";
      return indent + formatMarkdownInline(line.slice(indent.length), s);
    });

  while (i < source.length) {
    const line = source[i]!;

    // Fenced code block.
    const fence = line.match(/^\s*```\s*([^`\s]*)\s*$/);
    if (fence) {
      const lang = fence[1] || "code";
      out.push(s.dim(`╭─ ${lang}`));
      i++;
      while (i < source.length && !/^\s*```\s*$/.test(source[i]!)) {
        out.push(`${s.dim("│ ")}${source[i]!}`);
        i++;
      }
      if (i < source.length) {
        out.push(s.dim("╰"));
        i++;
      }
      continue;
    }

    if (!line.trim()) {
      if (out.length && out[out.length - 1] !== "") out.push("");
      i++;
      continue;
    }

    // Heading.
    const heading = line.match(/^(#{1,6})\s+(.*?)\s*#*\s*$/);
    if (heading) {
      const level = heading[1]!.length;
      const label = s.dim("▎ ") + formatMarkdownInline(heading[2]!, s);
      out.push(level <= 2 ? s.bold(level === 1 ? s.brightCyan(label) : s.cyan(label)) : s.bold(label));
      i++;
      continue;
    }

    // Horizontal rule.
    if (/^\s*([-*_])(?:\s*\1){2,}\s*$/.test(line)) {
      out.push(s.dim("─".repeat(Math.min(width, 64))));
      i++;
      continue;
    }

    // Pipe table: header row followed by a separator row.
    if (line.includes("|") && i + 1 < source.length && isTableSeparator(source[i + 1]!)) {
      const rows: string[][] = [splitTableRow(line)];
      i += 2;
      while (i < source.length && source[i]!.includes("|") && source[i]!.trim()) {
        rows.push(splitTableRow(source[i]!));
        i++;
      }
      const cols = Math.max(...rows.map((row) => row.length));
      const widths = Array.from({ length: cols }, (_v, c) =>
        Math.max(3, ...rows.map((row) => [...(row[c] ?? "")].length)),
      );
      const renderRow = (row: string[]) =>
        row
          .map((cell, c) => {
            const padded = truncateWidth(formatMarkdownInline(cell, s), widths[c]!);
            return padded + " ".repeat(Math.max(0, widths[c]! - visibleWidth(padded)));
          })
          .join(s.dim(" │ "));
      out.push(s.bold(renderRow(rows[0]!)));
      out.push(s.dim("─".repeat(Math.min(width, widths.reduce((a, b) => a + b, 0) + (cols - 1) * 3))));
      for (const row of rows.slice(1)) {
        out.push(renderRow(row));
        if (visibleWidth(out[out.length - 1]!) > width) out[out.length - 1] = truncateWidth(out[out.length - 1]!, width);
      }
      continue;
    }

    // Blockquote: consecutive `>` lines share one bar.
    if (/^\s*>\s?/.test(line)) {
      const quoted: string[] = [];
      while (i < source.length && /^\s*>\s?/.test(source[i]!)) {
        quoted.push(source[i]!.replace(/^\s*>\s?/, ""));
        i++;
      }
      for (const qLine of quoted) {
        if (!qLine.trim()) {
          out.push(s.dim("│"));
        } else {
          for (const wrapped of styled(qLine, "", "  ")) {
            out.push(`${s.dim("│ ")}${s.italic(s.dim(wrapped))}`);
          }
        }
      }
      continue;
    }

    // List item (bullet, ordered, task).
    const item = line.match(/^(\s*)([-*+]|\d+[.)])\s+(.*)$/);
    if (item) {
      const indent = item[1]!.replace(/\t/g, "  ");
      let marker = item[2]!;
      let body = item[3]!;
      const task = body.match(/^\[([ xX])\]\s+(.*)$/);
      let renderedMarker: string;
      if (task) {
        renderedMarker = task[1]!.toLowerCase() === "x" ? s.green("☑") : s.dim("☐");
        body = task[2]!;
      } else if (/^\d+[.)]$/.test(marker)) {
        renderedMarker = s.dim(marker);
      } else {
        renderedMarker = s.cyan("•");
      }
      const firstPrefix = `${indent}${renderedMarker} `;
      const restPrefix = " ".repeat([...indent].length + [...marker].length + 1);
      const wrapped = wrapPlainWords(body, width, firstPrefix, restPrefix);
      wrapped.forEach((wrappedLine, index) => {
        if (index === 0) {
          out.push(firstPrefix + formatMarkdownInline(wrappedLine.slice([...firstPrefix].length), s));
        } else {
          out.push(wrappedLine.slice(0, [...restPrefix].length) + formatMarkdownInline(wrappedLine.slice([...restPrefix].length), s));
        }
      });
      i++;
      continue;
    }

    // Plain line: wrap this source line on its own. Chat replies use hard
    // line breaks intentionally (status lines, logs), so lines are never
    // joined into flowing paragraphs.
    out.push(...styled(line.trimEnd()));
    i++;
  }

  while (out.length && out[out.length - 1] === "") out.pop();
  return out;
}

export function formatMarkdownHighlights(
  text: string,
  options?: FormatOptions,
): string {
  const useColor = shouldColor(options);
  if (!useColor) return text;
  return renderMarkdown(text, { color: true, width: Number.MAX_SAFE_INTEGER }).join("\n");
}
