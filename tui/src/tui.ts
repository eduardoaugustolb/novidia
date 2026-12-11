import { execFile } from "node:child_process";
import { basename } from "node:path";
import { promisify } from "node:util";
import {
  Box,
  CombinedAutocompleteProvider,
  Container,
  Editor,
  HStack,
  isKeyRelease,
  Key,
  Loader,
  matchesKey,
  MouseRegion,
  ProcessTerminal,
  ScrollView,
  SelectList,
  Text,
  TuiAltScreen,
  VStack,
  type Component,
  type Terminal,
  type TUI,
} from "./pi-tui/index.ts";
import { HomeView, renderComposerHints, renderHomeScreen } from "./home";
import { MAX_CLIPBOARD_IMAGE_BYTES, readClipboard } from "./clipboard";
import { bold, dim as dimAnsi, fg } from "./palette";
import { fetchBackendUpdateStatus } from "./update";
import {
  DEFAULT_MODELS,
  nextApprovalMode,
  normalizeApprovalMode,
  type ApprovalDecision,
  type ApprovalMode,
  type EventSubscription,
  type FileDiffEntry,
  type ModelCatalogItem,
  type NovidiaBackendClient,
  type PendingApproval,
  type RealtimeEvent,
  type SessionDetail,
  type SessionSummary,
  type SkillCommandInfo,
  type SseConnectionStatus,
  type ToolSummary,
} from "./backend-client";
import {
  executeSlashCommand,
  matchSlashCommands,
  SLASH_COMMANDS,
  type SlashCommandContext,
} from "./commands";
import {
  formatApprovalModeBadge,
  formatApprovalPrompt,
  formatMarkdownHighlights,
  renderMarkdown,
  formatModelLabel,
  formatToolCallCard,
  formatToolResultCard,
  formatTurnDiffSummary,
  stripAnsi,
  truncateWidth,
  visibleWidth,
} from "./format";

const ACCENT = "38;2;242;228;203";
const execFileAsync = promisify(execFile);

const PASTE_BURST_MIN_CHARS = 8;
const PASTE_BURST_CHAR_INTERVAL_MS = 8;
const PASTE_BURST_ACTIVE_IDLE_TIMEOUT_MS = 30;
const PASTE_ENTER_SUPPRESS_WINDOW_MS = 120;

/**
 * Heuristic detector for non-bracketed paste bursts (adapted from `pi-tui`).
 * Prevents premature submission when multi-line text is pasted rapidly.
 */
export class PasteBurst {
  private lastPlainCharAt?: number;
  private consecutivePlainChars = 0;
  private activeUntil = 0;
  private enterSuppressUntil = 0;

  onPlainChar(now = Date.now()): void {
    if (
      this.lastPlainCharAt !== undefined &&
      now - this.lastPlainCharAt <= PASTE_BURST_CHAR_INTERVAL_MS
    ) {
      this.consecutivePlainChars++;
    } else {
      this.consecutivePlainChars = 1;
    }
    this.lastPlainCharAt = now;
    if (this.consecutivePlainChars >= PASTE_BURST_MIN_CHARS) {
      this.extendWindow(now);
    }
  }

  shouldInsertNewlineInsteadOfSubmit(now = Date.now()): boolean {
    if (now <= this.activeUntil || now <= this.enterSuppressUntil) {
      return true;
    }
    return (
      this.lastPlainCharAt !== undefined &&
      this.consecutivePlainChars >= PASTE_BURST_MIN_CHARS &&
      now - this.lastPlainCharAt <= PASTE_BURST_CHAR_INTERVAL_MS
    );
  }

  extendWindow(now = Date.now()): void {
    this.activeUntil = now + PASTE_BURST_ACTIVE_IDLE_TIMEOUT_MS;
    this.enterSuppressUntil = now + PASTE_ENTER_SUPPRESS_WINDOW_MS;
  }

  reset(): void {
    this.lastPlainCharAt = undefined;
    this.consecutivePlainChars = 0;
    this.activeUntil = 0;
    this.enterSuppressUntil = 0;
  }
}

export type ParsedKey =
  | "enter"
  | "shift+enter"
  | "alt+enter"
  | "tab"
  | "shift+tab"
  | "escape"
  | "backspace"
  | "alt+backspace"
  | "delete"
  | "up"
  | "down"
  | "left"
  | "right"
  | "home"
  | "end"
  | "ctrl+a"
  | "ctrl+c"
  | "ctrl+e"
  | "ctrl+j"
  | "ctrl+k"
  | "ctrl+l"
  | "ctrl+m"
  | "ctrl+u"
  | "ctrl+w"
  | "alt+m"
  | { type: "text"; text: string };

function decodeModifiers(mod: number): { shift: boolean; alt: boolean; ctrl: boolean } {
  const bits = Math.max(0, mod - 1);
  return {
    shift: Boolean(bits & 1),
    alt: Boolean(bits & 2),
    ctrl: Boolean(bits & 4),
  };
}

/**
 * Parses a single terminal token (Kitty CSI-u, modifyOtherKeys, xterm, or plain char).
 */
export function parseTerminalKey(seq: string): ParsedKey {
  // Kitty CSI-u: ESC [ <codepoint> ; <modifier> u
  const kitty = seq.match(/^\x1b\[(\d+)(?::\d*)?(?:;(\d+)(?::\d*)?)?u$/);
  if (kitty) {
    const cp = Number(kitty[1]);
    const mods = decodeModifiers(kitty[2] ? Number(kitty[2]) : 1);
    if (cp === 13) return mods.shift ? "shift+enter" : mods.alt ? "alt+enter" : "enter";
    if (cp === 9) return mods.shift ? "shift+tab" : "tab";
    if (cp === 27) return "escape";
    if (cp === 127 || cp === 8) return mods.alt ? "alt+backspace" : "backspace";
    if (mods.ctrl && cp === 99) return "ctrl+c";
    if (mods.ctrl && cp === 108) return "ctrl+l";
    if (mods.ctrl && cp === 109) return "ctrl+m";
    if (mods.ctrl && cp === 97) return "ctrl+a";
    if (mods.ctrl && cp === 101) return "ctrl+e";
    if (mods.ctrl && cp === 106) return "ctrl+j";
    if (mods.ctrl && cp === 107) return "ctrl+k";
    if (mods.ctrl && cp === 117) return "ctrl+u";
    if (mods.ctrl && cp === 119) return "ctrl+w";
    if (mods.alt && cp === 109) return "alt+m";
    if (!mods.ctrl && !mods.alt && cp >= 32) {
      return { type: "text", text: String.fromCodePoint(cp) };
    }
  }

  // modifyOtherKeys: ESC [ 27 ; <modifier> ; <codepoint> ~
  const mok = seq.match(/^\x1b\[27;(\d+);(\d+)~$/);
  if (mok) {
    const mods = decodeModifiers(Number(mok[1]));
    const cp = Number(mok[2]);
    if (cp === 13) return mods.shift ? "shift+enter" : mods.alt ? "alt+enter" : "enter";
    if (cp === 9) return mods.shift ? "shift+tab" : "tab";
    if (mods.ctrl && cp === 109) return "ctrl+m";
    if (mods.ctrl && cp === 99) return "ctrl+c";
    if (mods.ctrl && cp === 108) return "ctrl+l";
  }

  if (seq === "\r" || seq === "\x1bOM") return "enter";
  if (seq === "\n") return "ctrl+j";
  if (seq === "\x1b\r") return "alt+enter";
  if (seq === "\t") return "tab";
  if (seq === "\x1b[Z") return "shift+tab";
  if (seq === "\x1b") return "escape";
  if (seq === "\x7f" || seq === "\x08") return "backspace";
  if (seq === "\x1b\x7f" || seq === "\x1b\x08") return "alt+backspace";
  if (seq === "\x1b[3~") return "delete";
  if (seq === "\x1b[A" || seq === "\x1bOA") return "up";
  if (seq === "\x1b[B" || seq === "\x1bOB") return "down";
  if (seq === "\x1b[C" || seq === "\x1bOC") return "right";
  if (seq === "\x1b[D" || seq === "\x1bOD") return "left";
  if (seq === "\x1b[H" || seq === "\x1bOH" || seq === "\x1b[1~") return "home";
  if (seq === "\x1b[F" || seq === "\x1bOF" || seq === "\x1b[4~") return "end";
  if (seq === "\x01") return "ctrl+a";
  if (seq === "\x03") return "ctrl+c";
  if (seq === "\x05") return "ctrl+e";
  if (seq === "\x0b") return "ctrl+k";
  if (seq === "\x0c") return "ctrl+l";
  if (seq === "\x15") return "ctrl+u";
  if (seq === "\x17") return "ctrl+w";
  if (seq === "\x1bm" || seq === "\x1bM") return "alt+m";

  return { type: "text", text: seq };
}

/**
 * Splits raw stdin data into discrete key sequences or plain characters.
 */
export function splitStdinTokens(input: string): string[] {
  const tokens: string[] = [];
  let i = 0;
  while (i < input.length) {
    if (input[i] === "\x1b") {
      if (i + 1 >= input.length) {
        tokens.push("\x1b");
        break;
      }
      const next = input[i + 1]!;
      if (next === "[" || next === "O") {
        let j = i + 2;
        while (j < input.length && input.charCodeAt(j) >= 0x20 && input.charCodeAt(j) <= 0x3f) {
          j++;
        }
        if (j < input.length) j++;
        tokens.push(input.slice(i, j));
        i = j;
        continue;
      }
      tokens.push(input.slice(i, i + 2));
      i += 2;
      continue;
    }
    const cp = input.codePointAt(i)!;
    const len = cp > 0xffff ? 2 : 1;
    tokens.push(input.slice(i, i + len));
    i += len;
  }
  return tokens;
}

/**
 * Multiline text editor state supporting cursor navigation, history, and kill-line ops.
 */
export class MultilineInputState {
  lines: string[] = [""];
  row = 0;
  col = 0;
  history: string[] = [];
  private historyIndex = -1;
  private draftBeforeHistory = "";

  get value(): string {
    return this.lines.join("\n");
  }

  setValue(text: string): void {
    this.lines = text ? text.split(/\r?\n/) : [""];
    this.row = this.lines.length - 1;
    this.col = this.lines[this.row]!.length;
  }

  clear(): void {
    this.lines = [""];
    this.row = 0;
    this.col = 0;
    this.historyIndex = -1;
    this.draftBeforeHistory = "";
  }

  insertText(text: string): void {
    const normalized = text.replace(/\r\n/g, "\n").replace(/\r/g, "\n");
    const parts = normalized.split("\n");
    const currentLine = this.lines[this.row]!;
    const before = currentLine.slice(0, this.col);
    const after = currentLine.slice(this.col);

    if (parts.length === 1) {
      this.lines[this.row] = before + parts[0]! + after;
      this.col += parts[0]!.length;
      return;
    }

    const first = before + parts[0]!;
    const middle = parts.slice(1, -1);
    const last = parts[parts.length - 1]! + after;
    this.lines.splice(this.row, 1, first, ...middle, last);
    this.row += parts.length - 1;
    this.col = parts[parts.length - 1]!.length;
  }

  insertNewline(): void {
    this.insertText("\n");
  }

  backspace(): void {
    if (this.col > 0) {
      const line = this.lines[this.row]!;
      this.lines[this.row] = line.slice(0, this.col - 1) + line.slice(this.col);
      this.col--;
      return;
    }
    if (this.row > 0) {
      const prevLen = this.lines[this.row - 1]!.length;
      this.lines[this.row - 1] += this.lines[this.row]!;
      this.lines.splice(this.row, 1);
      this.row--;
      this.col = prevLen;
    }
  }

  deleteForward(): void {
    const line = this.lines[this.row]!;
    if (this.col < line.length) {
      this.lines[this.row] = line.slice(0, this.col) + line.slice(this.col + 1);
      return;
    }
    if (this.row < this.lines.length - 1) {
      this.lines[this.row] += this.lines[this.row + 1]!;
      this.lines.splice(this.row + 1, 1);
    }
  }

  deleteWordBack(): void {
    const line = this.lines[this.row]!;
    if (this.col === 0) {
      this.backspace();
      return;
    }
    const left = line.slice(0, this.col);
    const trimmed = left.replace(/\S+\s*$/, "");
    const nextCol = trimmed.length === left.length ? Math.max(0, left.length - 1) : trimmed.length;
    this.lines[this.row] = line.slice(0, nextCol) + line.slice(this.col);
    this.col = nextCol;
  }

  killToStart(): void {
    const line = this.lines[this.row]!;
    this.lines[this.row] = line.slice(this.col);
    this.col = 0;
  }

  killToEnd(): void {
    const line = this.lines[this.row]!;
    this.lines[this.row] = line.slice(0, this.col);
  }

  moveLeft(): void {
    if (this.col > 0) {
      this.col--;
    } else if (this.row > 0) {
      this.row--;
      this.col = this.lines[this.row]!.length;
    }
  }

  moveRight(): void {
    const line = this.lines[this.row]!;
    if (this.col < line.length) {
      this.col++;
    } else if (this.row < this.lines.length - 1) {
      this.row++;
      this.col = 0;
    }
  }

  moveHome(): void {
    this.col = 0;
  }

  moveEnd(): void {
    this.col = this.lines[this.row]!.length;
  }

  moveUpOrHistory(): void {
    if (this.row > 0) {
      this.row--;
      this.col = Math.min(this.col, this.lines[this.row]!.length);
      return;
    }
    if (this.col !== 0 || this.history.length === 0) return;
    if (this.historyIndex === -1) {
      this.draftBeforeHistory = this.value;
      this.historyIndex = this.history.length - 1;
    } else if (this.historyIndex > 0) {
      this.historyIndex--;
    }
    this.setValue(this.history[this.historyIndex]!);
    this.row = this.col = 0;
  }

  moveDownOrHistory(): void {
    if (this.row < this.lines.length - 1) {
      this.row++;
      this.col = Math.min(this.col, this.lines[this.row]!.length);
      return;
    }
    if (this.historyIndex === -1) return;
    if (this.historyIndex < this.history.length - 1) {
      this.historyIndex++;
      this.setValue(this.history[this.historyIndex]!);
    } else {
      this.historyIndex = -1;
      this.setValue(this.draftBeforeHistory);
    }
  }

  commitHistory(entry: string): void {
    const trimmed = entry.trim();
    if (!trimmed) return;
    if (this.history[this.history.length - 1] !== trimmed) {
      this.history.push(trimmed);
    }
    this.historyIndex = -1;
    this.draftBeforeHistory = "";
  }
}

export async function detectGitBranch(cwd: string): Promise<string | null> {
  try {
    const { stdout } = await execFileAsync(
      "git",
      ["rev-parse", "--abbrev-ref", "HEAD"],
      { cwd, timeout: 1_500 },
    );
    const branch = stdout.trim();
    return branch || null;
  } catch {
    return null;
  }
}

export interface StatusHeaderData {
  projectName: string;
  gitBranch: string | null;
  model: string;
  approvalMode: ApprovalMode;
  sseStatus: SseConnectionStatus;
  running: boolean;
  planMode?: boolean;
  color?: boolean;
  width?: number;
  shineColumn?: number;
}

function visibleCellWidth(text: string): number {
  const plain = text.replace(/\x1b\[[0-9;?<>]*[A-Za-z]/g, "");
  let width = 0;
  for (const char of plain) {
    const code = char.codePointAt(0) ?? 0;
    if (code === 0 || (code >= 0x300 && code <= 0x36f) || code === 0x200d) continue;
    const wide =
      (code >= 0x1100 && code <= 0x115f) ||
      (code >= 0x2e80 && code <= 0xa4cf) ||
      (code >= 0xac00 && code <= 0xd7a3) ||
      (code >= 0xf900 && code <= 0xfaff) ||
      (code >= 0xfe30 && code <= 0xfe6f) ||
      (code >= 0xff00 && code <= 0xff60) ||
      (code >= 0x1f300 && code <= 0x1faff);
    width += wide ? 2 : 1;
  }
  return width;
}

/** Número de linhas físicas ocupadas por `lines` num terminal com `columns` colunas. */
export function countTerminalRows(lines: string[], columns: number): number {
  const cols = Math.max(1, columns);
  let rows = 0;
  for (const block of lines) {
    for (const physical of block.split("\n")) {
      rows += Math.max(1, Math.ceil(visibleCellWidth(physical) / cols));
    }
  }
  return Math.max(1, rows);
}

export function renderStatusHeader(data: StatusHeaderData): string {
  const useColor = data.color ?? Boolean(process.stdout.isTTY);
  const c = (code: string, close: string, text: string) =>
    useColor ? `\x1b[${code}m${text}\x1b[${close}m` : text;

  const dot =
    data.sseStatus === "connected"
      ? fg("accent", "●", useColor)
      : data.sseStatus === "reconnecting" || data.sseStatus === "connecting"
        ? fg("muted", "◐", useColor)
        : fg("dim", "○", useColor);

  const brand = bold(
    [..."Novidia"].map((letter, index) =>
      fg(index === data.shineColumn ? "ink" : "warm", letter, useColor),
    ).join(""),
    useColor,
  );
  const project = bold(fg("ink", data.projectName, useColor), useColor);
  const branch = data.gitBranch ? fg("dim", ` (${data.gitBranch})`, useColor) : "";
  const model = fg("muted", formatModelLabel(data.model), useColor);
  const modeBadge = formatApprovalModeBadge(data.approvalMode, { color: useColor });
  const planBadge = data.planMode ? ` ${c("34", "39", "[Plan]")}` : "";
  const runBadge = data.running ? ` ${fg("muted", "⟳ running", useColor)}` : "";

  const line = `${dot} ${brand}  ${project}${branch}  ·  ${model}  ${modeBadge}${planBadge}${runBadge}`;
  return data.width ? truncateWidth(line, data.width) : line;
}

export function renderModelPicker(
  models: readonly ModelCatalogItem[],
  selectedIndex: number,
  activeModel: string,
  color = Boolean(process.stdout.isTTY),
  maxVisible = models.length,
): string {
  const c = (code: string, close: string, text: string) =>
    color ? `\x1b[${code}m${text}\x1b[${close}m` : text;
  const lines = [
    c(`1;${ACCENT}`, "22;39", "Select Model") + c("2", "22", "  (↑/↓ move, Enter select, Esc cancel)"),
  ];
  const start = Math.max(0, Math.min(selectedIndex - Math.floor(maxVisible / 2), models.length - maxVisible));
  models.slice(start, start + maxVisible).forEach((m, offset) => {
    const idx = start + offset;
    const pointer = idx === selectedIndex ? c(ACCENT, "39", "❯") : " ";
    const active = m.id === activeModel ? c("32", "39", " ✓") : "";
    const label = `${formatModelLabel(m.id).padEnd(14)} ${c("2", "22", m.id)}`;
    lines.push(`  ${pointer} [${idx + 1}] ${idx === selectedIndex ? c("1", "22", label) : label}${active}`);
  });
  return lines.join("\n");
}

export interface NovidiaTuiOptions {
  readClipboard?: typeof readClipboard;
  client: NovidiaBackendClient;
  session: SessionDetail;
  cwd: string;
  model: string;
  approvalMode: ApprovalMode;
  models?: readonly ModelCatalogItem[];
  gitBranch?: string | null;
  planMode?: boolean;
  goal?: string;
  onPreferencesChanged?: (prefs: { model: string; planMode: boolean; goal?: string }) => void;
}

/**
 * Assistant text rendered as visual markdown (headings, code blocks,
 * lists, emphasis) at the current width. Rendering happens per frame from
 * the raw source text, so streaming updates and terminal resizes stay
 * correct without cached fixed-width lines.
 */
class MarkdownText implements Component {
  constructor(
    private text: string,
    private readonly color: boolean,
  ) {}

  setText(text: string): void {
    this.text = text;
  }

  invalidate(): void {}

  render(width: number): readonly string[] {
    return renderMarkdown(this.text, { color: this.color, width });
  }
}

class ToolCallGroup extends Container {
  expanded = false;
  private calls = 0;
  private results = 0;
  private readonly header = new Text("", 0, 0);
  private readonly details = new Container();

  constructor(private readonly color: boolean, private readonly redraw: () => void) {
    super();
    this.addChild(new MouseRegion(this.header, (event) => {
      if (event.button !== "left") return;
      if (event.type === "click") this.setExpanded(!this.expanded);
      if (event.type === "press" || event.type === "click") return { handled: true };
    }));
  }

  append(card: string, kind: "call" | "result"): void {
    if (kind === "call") this.calls++;
    else this.results++;
    this.details.addChild(new Text(card, 1, 0));
    this.updateHeader();
  }

  setExpanded(expanded: boolean): void {
    if (this.expanded === expanded) return;
    this.expanded = expanded;
    if (expanded) this.addChild(this.details);
    else this.removeChild(this.details);
    this.updateHeader();
    this.redraw();
  }

  private updateHeader(): void {
    const count = this.calls || this.results;
    const label = this.calls ? "tool call" : "tool result";
    this.header.setText(fg("muted", `${this.expanded ? "▾" : "▸"} ${count} ${label}${count === 1 ? "" : "s"}`, this.color));
  }
}

export class NovidiaTui {
  private readonly readClipboard: typeof readClipboard;
  private clipboardRead?: Promise<void>;
  private draftImages: Buffer[] = [];
  private shineTimer?: ReturnType<typeof setInterval>;
  private shineColumn?: number;
  private readonly client: NovidiaBackendClient;
  private readonly cwd: string;
  private session: SessionDetail;
  private model: string;
  private approvalMode: ApprovalMode;
  private models: ModelCatalogItem[];
  private gitBranch: string | null;
  private planMode: boolean;
  private goal?: string;
  private readonly onPreferencesChanged?: (prefs: { model: string; planMode: boolean; goal?: string }) => void;
  private pendingTurn?: { sessionId: string; text: string; sawAnswer: boolean; reconciling?: boolean };

  private sseStatus: SseConnectionStatus = "connecting";
  private subscription: EventSubscription | null = null;
  private running = false;
  private turnStartedAt = 0;
  private spinnerIndex = 0;
  private spinnerTimer: ReturnType<typeof setInterval> | null = null;
  private piTui: TUI | null = null;
  private piTranscript: Container | null = null;
  private piStatusSlot: Container | null = null;
  private piLoader: Loader | null = null;
  private piStatusBar: Text | null = null;
  private piComposer: Container | null = null;
  private piComposerBox: Box | null = null;
  private piApprovalBox: Box | null = null;
  private piApprovalText: Text | null = null;
  private piComposerHints: Text | null = null;
  private piHistory: Container | null = null;
  private piScroll: ScrollView | null = null;
  private piHome: HomeView | null = null;
  private piModelPicker = new Text("", 0, 0);
  private skills: SkillCommandInfo[] = [];
  private piEditor: Editor | null = null;
  private piAssistantText: MarkdownText | null = null;
  private streamingReasoning = false;
  private streamingAssistantText = "";
  private turnDiffs: FileDiffEntry[] = [];

  private pendingApproval: PendingApproval | null = null;
  private submittingApprovalId: string | null = null;

  private sessionPicker?: { view: Container; list: SelectList };
  private modelPickerOpen = false;
  private modelPickerIndex = 0;

  private readonly input = new MultilineInputState();
  private readonly pasteBurst = new PasteBurst();
  private inBracketedPaste = false;
  private bracketedPasteBuffer = "";
  private lastCtrlCAt = 0;
  private promptDrawnLines = 0;
  private closed = false;
  private resolveClosed?: () => void;

  private readonly onStdinDataBound: (chunk: Buffer | string) => void;
  private readonly onResizeBound: () => void;

  constructor(options: NovidiaTuiOptions) {
    this.readClipboard = options.readClipboard ?? readClipboard;
    this.client = options.client;
    this.session = options.session;
    this.cwd = options.cwd;
    this.model = options.model;
    this.approvalMode = options.approvalMode;
    this.planMode = options.planMode ?? false;
    this.goal = options.goal?.trim() ? options.goal : undefined;
    this.onPreferencesChanged = options.onPreferencesChanged;
    this.models = [...(options.models?.length ? options.models : DEFAULT_MODELS)];
    this.gitBranch = options.gitBranch ?? null;
    this.pendingApproval =
      options.session.pendingApproval ?? options.session.pending_approval ?? null;
    this.running = options.session.state === "running" || options.session.state === "waiting_approval";

    this.onStdinDataBound = (chunk) => {
      void this.handleRawStdin(typeof chunk === "string" ? chunk : chunk.toString("utf8"));
    };
    this.onResizeBound = () => {
      this.redrawPrompt();
    };
  }

  private get color(): boolean {
    if (process.env.NO_COLOR !== undefined && process.env.NO_COLOR !== "") return false;
    return Boolean(process.stdout.isTTY);
  }

  private termWidth(): number {
    return process.stdout.columns || 80;
  }

  /** Texto em tom apagado (ANSI dim), respeitando `NO_COLOR` e saída não-TTY. */
  private dim(text: string): string {
    return this.color ? `\x1b[2m${text}\x1b[22m` : text;
  }

  async checkUpdateNotice(): Promise<void> {
    const status = await fetchBackendUpdateStatus({ backendUrl: this.client.baseUrl });
    if (status?.updateAvailable && status.tag) {
      this.writeLogLine(this.dim(`Update available: ${status.tag} (run /update or novidia update)`));
    }
  }

  async run(terminal: Terminal = new ProcessTerminal()): Promise<void> {
    if (!this.gitBranch) {
      this.gitBranch = await detectGitBranch(this.cwd);
    }

    const existingApprovals = await this.client.listApprovals().catch(() => []);
    if (this.closed) return;
    if (!this.pendingApproval && existingApprovals.length > 0) {
      this.pendingApproval =
        existingApprovals.find(
          (a) => (a.sessionId ?? a.session_id) === this.session.id,
        ) ?? null;
    }

    this.subscription = this.client.subscribeEvents({
      onEvent: (event) => this.handleRealtimeEvent(event),
      onStatusChange: (status) => {
        this.sseStatus = status;
        this.redrawPrompt();
      },
      onError: () => {
        // Reconnect status is shown via SSE status dot.
      },
    });

    const tui = new TuiAltScreen(terminal, undefined, undefined, {
      scrollToEndIndicator: () => fg("warm", "↓ Latest · Alt+B / Esc", this.color),
    });
    this.piTui = tui;

    if (this.closed) return;
    const reducedMotion = this.reducedMotion();
    const home = new HomeView({
      getState: () => ({
        cwd: this.cwd,
        gitBranch: this.gitBranch,
        sessionId: this.session.id,
        model: this.model,
        approvalMode: this.approvalMode,
        backendUrl: this.client.baseUrl,
      }),
      getRows: () => tui.terminal.rows || 30,
      requestRender: () => tui.requestRender(),
      color: this.color,
      reducedMotion,
    });
    this.piHome = home;

    const transcript = new Container();
    const statusSlot = new Container();
    const statusBar = new Text("", 0, 0);
    const editor = new Editor(
      tui,
      {
        borderColor: (t) => (this.color ? `\x1b[${ACCENT}m${t}\x1b[39m` : t),
        placeholderColor: (t) => dimAnsi(fg("dim", t, this.color), this.color),
        selectList: {
          selectedPrefix: (t) => (this.color ? `\x1b[${ACCENT}m${t}\x1b[39m` : t),
          selectedText: (t) => (this.color ? `\x1b[1m${t}\x1b[22m` : t),
          description: (t) => (this.color ? `\x1b[2m${t}\x1b[22m` : t),
          scrollInfo: (t) => (this.color ? `\x1b[2m${t}\x1b[22m` : t),
          noMatch: (t) => (this.color ? `\x1b[2m${t}\x1b[22m` : t),
        },
      },
      {
        borderless: true,
        placeholder: "Ask anything — / comandos · @ arquivos",
      },
    );
    editor.onSubmit = async (rawValue: string) => {
      const value = rawValue.trim();
      if (this.clipboardRead) {
        editor.setText(rawValue);
        return;
      }
      if (!value && !this.draftImages.length) return;
      await this.submitUserLine(value);
    };

    this.piTranscript = transcript;
    this.piStatusSlot = statusSlot;
    this.piStatusBar = statusBar;
    this.piEditor = editor;
    this.syncAutocomplete();
    void this.refreshSkills().catch(() => {});

    const composer = new VStack();
    const composerBox = new Box({
      border: true,
      borderStyle: "rounded",
      borderColor: (t) => fg(this.running ? "accent" : "bronze", t, this.color),
      padding: { left: 1, right: 1 },
    });
    const composerHints = new Text("", 0, 0);
    composerBox.addChild(editor);
    composerBox.addChild(composerHints);
    composer.addChild(composerBox);
    this.piComposer = composer;
    this.piComposerBox = composerBox;
    this.piComposerHints = composerHints;

    const approvalBox = new Box({
      border: true,
      borderStyle: "rounded",
      borderColor: (text) => fg("warning", text, this.color),
      padding: { left: 1, right: 1 },
    });
    const approvalText = new Text("", 0, 0);
    const approvalActions = new HStack([], { gap: 2 });
    approvalBox.addChild(approvalText);
    approvalBox.addChild(approvalActions);
    for (const [key, label, color, decision] of [
      ["y", "Approve once", "success", "approve"],
      ["a", "Allow for session", "info", "allow_session"],
      ["n", "Deny", "error", "deny"],
    ] as const) {
      const shortcut = bold(fg(color, `[${key}]`, this.color), this.color);
      const action = new Text(`${shortcut} ${label}`, 0, 0);
      approvalActions.addChild(new MouseRegion(action, (event) => {
        if (event.button !== "left" || event.x >= visibleWidth(action.render(event.width)[event.y] ?? "")) return;
        if (event.type === "click") void this.submitApprovalDecision(decision);
        if (event.type === "press" || event.type === "click") return { handled: true };
      }), { basis: label.length + 4 });
    }
    this.piApprovalBox = approvalBox;
    this.piApprovalText = approvalText;

    const history = new Container();
    history.addChild(home);
    history.addChild(transcript);
    this.piHistory = history;
    const scroll = new ScrollView(history, { follow: "end", primary: true, scrollbar: "auto" });
    this.piScroll = scroll;
    const dock = new VStack();
    dock.addChild(statusSlot, { shrink: 1, minSize: 0 });
    dock.addChild(composer, { shrink: 1, minSize: 1 });
    dock.addChild(statusBar, { shrink: 0 });
    const root = new VStack();
    root.addChild(scroll, {
      basis: 0, grow: 1, shrink: 1, minSize: 1,
    });
    root.addChild(dock, { basis: "auto", grow: 0, shrink: 1, minSize: 1 });
    tui.setLayoutRoot(root);
    tui.setFocus(editor);

    tui.addInputListener((data: string) => {
      if (isKeyRelease(data)) return undefined;
      const key = parseTerminalKey(data);
      if (this.pendingApproval && !matchesKey(data, Key.ctrl("c"))) {
        if (matchesKey(data, "y") || matchesKey(data, "shift+y")) void this.submitApprovalDecision("approve");
        if (matchesKey(data, "a") || matchesKey(data, "shift+a")) void this.submitApprovalDecision("allow_session");
        if (matchesKey(data, "n") || matchesKey(data, "shift+n")) void this.submitApprovalDecision("deny");
        return { consume: true };
      }
      if (!this.pendingApproval && this.sessionPicker) return undefined;
      if (!this.pendingApproval && (this.modelPickerOpen || key === "ctrl+m" || key === "alt+m")) {
        void this.handleKey(key);
        return { consume: true };
      }
      if (matchesKey(data, Key.ctrl("o"))) {
        const groups = transcript.children.filter((child) => child instanceof ToolCallGroup);
        const expand = groups.some((group) => !group.expanded);
        for (const group of groups) group.setExpanded(expand);
        return { consume: true };
      }
      if (matchesKey(data, Key.ctrl("v"))) {
        if (!this.clipboardRead) {
          this.clipboardRead = this.pasteIntoComposer(editor).finally(() => {
            this.clipboardRead = undefined;
          });
        }
        return { consume: true };
      }
      if (this.draftImages.length && matchesKey(data, Key.escape)) {
        this.draftImages.pop();
        this.redrawPrompt();
        return { consume: true };
      }
      if (!scroll.isAtEnd && (matchesKey(data, Key.alt("b")) ||
        (matchesKey(data, Key.escape) && !editor.isShowingAutocomplete()))) {
        scroll.scrollToEnd();
        return { consume: true };
      }
      if (matchesKey(data, Key.shift("tab"))) {
        void this.cycleApprovalModeAction();
        return { consume: true };
      }
      if (key === "ctrl+l") {
        tui.requestRender(true);
        return { consume: true };
      }
      if (matchesKey(data, Key.ctrl("c"))) {
        if (this.running) {
          void this.client.cancelSession(this.session.id).catch(() => {});
          this.running = false;
          this.stopSpinner();
          this.writeLogLine("Generation cancelled.");
        } else {
          this.close();
        }
        return { consume: true };
      }
      return undefined;
    });

    if (this.session.messages.length) {
      this.resetConversationView(this.session);
      this.piScroll.scrollToEnd();
    }
    this.syncPiStatus();
    tui.start();
    if (this.color && !reducedMotion) {
      let frame = 7;
      this.shineTimer = setInterval(() => {
        frame = (frame + 1) % 40;
        if (frame > 7) return;
        this.shineColumn = frame;
        this.syncStatusHeader(tui.terminal.columns || this.termWidth());
        tui.requestRender();
      }, 100);
      this.shineTimer.unref?.();
    }
    void this.checkUpdateNotice();

    return new Promise<void>((resolve) => {
      this.resolveClosed = resolve;
    });
  }

  private enterRawTerminal(): void {
    if (process.stdin.isTTY) {
      process.stdin.setRawMode(true);
    }
    process.stdin.resume();
    process.stdin.on("data", this.onStdinDataBound);
    process.stdout.on("resize", this.onResizeBound);
    // Enable bracketed paste and Kitty keyboard protocol (progressive enhancement).
    process.stdout.write("\x1b[?2004h\x1b[>1u");
  }

  private leaveRawTerminal(): void {
    process.stdout.write("\x1b[<u\x1b[?2004l");
    process.stdin.off("data", this.onStdinDataBound);
    process.stdout.off("resize", this.onResizeBound);
    if (process.stdin.isTTY) {
      try {
        process.stdin.setRawMode(false);
      } catch {
        // Ignore if stream already closed.
      }
    }
    process.stdin.pause();
  }

  private startSpinner(): void {
    this.turnStartedAt = Date.now();
    this.spinnerIndex = 0;
    if (this.spinnerTimer) return;
    this.spinnerTimer = setInterval(() => {
      if (!this.running || this.closed) {
        this.stopSpinner();
        return;
      }
      this.spinnerIndex = (this.spinnerIndex + 1) % 10;
      this.redrawPrompt();
    }, 120);
  }

  private stopSpinner(): void {
    if (this.spinnerTimer) {
      clearInterval(this.spinnerTimer);
      this.spinnerTimer = null;
    }
  }

  private currentStatusLabel(): string | undefined {
    if (!this.running) return undefined;
    const frames = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];
    const frame = frames[this.spinnerIndex % frames.length]!;
    const elapsed = this.turnStartedAt > 0
      ? ` ${((Date.now() - this.turnStartedAt) / 1000).toFixed(1)}s`
      : "";
    if (this.streamingReasoning) return `${frame} Thinking...${elapsed}`;
    return `${frame} Requesting...${elapsed}`;
  }

  get resumeState() {
    return { sessionId: this.session.id, model: this.model, planMode: this.planMode, goal: this.goal };
  }

  /** Persists model/plan/goal immediately, so a killed terminal cannot lose them. */
  private persistPreferences(): void {
    this.onPreferencesChanged?.({ model: this.model, planMode: this.planMode, goal: this.goal });
  }

  close(): void {
    if (this.closed) return;
    this.closed = true;
    clearInterval(this.shineTimer);
    this.piHome?.stop();
    this.stopSpinner();
    this.piLoader?.stop();
    this.piTui?.stop();
    if (!this.piTui) {
      this.clearPromptRegion();
      this.leaveRawTerminal();
      process.stdout.write("\n");
    }
    this.subscription?.close();
    this.resolveClosed?.();
  }

  private clearPromptRegion(): void {
    if (this.promptDrawnLines <= 0) return;
    // Move to top of drawn prompt area and clear to end of screen.
    if (this.promptDrawnLines > 1) {
      process.stdout.write(`\x1b[${this.promptDrawnLines - 1}A`);
    }
    process.stdout.write("\r\x1b[J");
    this.promptDrawnLines = 0;
  }

  private appendToolCard(card: string, kind: "call" | "result"): void {
    const transcript = this.piTranscript;
    if (!transcript) return this.writeLogLine(card);
    const previous = transcript.children.at(-1);
    const group = previous instanceof ToolCallGroup ? previous : new ToolCallGroup(this.color, () => this.piTui?.requestRender());
    if (group !== previous) transcript.addChild(group);
    group.append(card, kind);
    this.piTui?.requestRender();
  }

  private writeLogLine(text: string): void {
    if (this.piTui && this.piTranscript) {
      this.piTranscript.addChild(new Text(text.replace(/\n+$/, ""), 0, 0));
      this.syncPiStatus();
      this.piTui.requestRender();
      return;
    }
    this.clearPromptRegion();
    process.stdout.write(text.endsWith("\n") ? text : `${text}\n`);
    this.drawPrompt();
  }

  private syncPiStatus(): void {
    if (!this.piTui || !this.piStatusBar || !this.piStatusSlot) return;
    const columns = this.piTui.terminal.columns || this.termWidth();
    if (this.piComposer) {
      this.piComposer.clear();
      const approval = this.pendingApproval;
      if (approval && this.piApprovalBox) {
        this.piApprovalText?.setText(formatApprovalPrompt(approval, { color: this.color, showActions: false }));
        this.piComposer.addChild(this.piApprovalBox);
      } else if (this.sessionPicker) {
        this.piComposer.addChild(this.sessionPicker.view);
      } else if (this.modelPickerOpen) {
        this.piModelPicker.setText(
          renderModelPicker(
            this.models,
            this.modelPickerIndex,
            this.model,
            this.color,
            Math.max(1, Math.min(9, this.piTui.terminal.rows - 5)),
          ),
        );
        this.piComposer.addChild(this.piModelPicker);
      } else if (this.piComposerBox) {
        this.piComposer.addChild(this.piComposerBox);
      }
    }
    this.piTui.setFocus(this.pendingApproval || this.modelPickerOpen ? null : this.sessionPicker?.list ?? this.piEditor);
    this.piComposerHints?.setText(
      renderComposerHints({
        model: this.model,
        approvalMode: this.approvalMode,
        running: this.running,
        imageCount: this.draftImages.length,
        width: Math.max(1, columns - 4),
        color: this.color,
      }),
    );
    this.syncStatusHeader(columns);
    const active = this.running && !this.pendingApproval;
    if (active && !this.piLoader) {
      this.piLoader = new Loader(
        this.piTui,
        (t) => fg("accent", t, this.color),
        (t) => dimAnsi(t, this.color),
        "Requesting...",
      );
      this.piStatusSlot.clear();
      this.piStatusSlot.addChild(this.piLoader);
    } else if (!active && this.piLoader) {
      this.piLoader.stop();
      this.piLoader = null;
      this.piStatusSlot.clear();
    } else if (this.piLoader) {
      this.piLoader.setMessage(this.streamingReasoning ? "Thinking..." : "Requesting...");
    }
  }

  private syncStatusHeader(width: number): void {
    this.piStatusBar?.setText(renderStatusHeader({
      projectName: basename(this.cwd) || this.cwd,
      gitBranch: this.gitBranch,
      model: this.model,
      approvalMode: this.approvalMode,
      sseStatus: this.sseStatus,
      running: this.running,
      planMode: this.planMode,
      color: this.color,
      shineColumn: this.shineColumn,
      width,
    }));
  }

  private async pasteIntoComposer(editor: Editor): Promise<void> {
    const sessionId = this.session.id;
    try {
      const content = await this.readClipboard("image/png");
      if (this.closed || this.session.id !== sessionId || this.modelPickerOpen) return;
      if (content instanceof Uint8Array && content.length) {
        const image = Buffer.from(content);
        if (image.subarray(0, 8).toString("hex") !== "89504e470d0a1a0a") {
          throw new Error("Clipboard image must be PNG.");
        }
        const size = this.draftImages.reduce((total, item) => total + item.length, image.length);
        if (size > MAX_CLIPBOARD_IMAGE_BYTES) throw new Error("Draft images exceed 1 MiB in total.");
        this.draftImages.push(image);
        this.redrawPrompt();
        return;
      }
      const text = await this.readClipboard("text/plain");
      if (!this.closed && this.session.id === sessionId && !this.modelPickerOpen && typeof text === "string") {
        editor.handleInput(`\x1b[200~${text.replace(/\x1b/g, "")}\x1b[201~`);
        this.piTui?.requestRender();
      }
    } catch (error) {
      if (!this.closed && this.session.id === sessionId) {
        this.writeLogLine(fg("warm", error instanceof Error ? error.message : String(error), this.color));
      }
    }
  }

  private userMessage(text: string): Text {
    const color = this.color;
    const label = bold(fg("warm", "You", color), color);
    const body = fg("ink", `❯ ${text}`, color);
    return new Text(`${label}\n${body}`, 2, 1, color
      ? (line) => `\x1b[48;2;64;53;42m${line}\x1b[49m`
      : undefined);
  }

  private syncAutocomplete(): void {
    this.piEditor?.setAutocompleteProvider(new CombinedAutocompleteProvider([
      ...SLASH_COMMANDS.map(({ name, description }) => ({ name, description })),
      ...this.skills.map(({ name, description }) => ({ name: `skill:${name}`, description })),
    ], this.session.workspace || this.cwd, Bun.which("fd") ?? Bun.which("fdfind")));
  }

  private async refreshSkills(): Promise<SkillCommandInfo[]> {
    const workspace = this.session.workspace || this.cwd;
    const skills = await this.client.listSkills(workspace);
    if (workspace === (this.session.workspace || this.cwd)) {
      this.skills = skills;
      this.syncAutocomplete();
    }
    return skills;
  }

  private renderWelcome(): void {
    const lines = renderHomeScreen({
      cwd: this.cwd,
      gitBranch: this.gitBranch,
      sessionId: this.session.id,
      model: this.model,
      approvalMode: this.approvalMode,
      backendUrl: this.client.baseUrl,
      color: this.color,
      width: this.termWidth(),
      rows: process.stdout.rows ?? 30,
    });
    process.stdout.write(`${lines.join("\n")}\n`);
  }

  private reducedMotion(): boolean {
    if (process.env.NO_MOTION === "1" || process.env.NO_MOTION === "true") return true;
    return process.env.CI === "true" && !process.stdout.isTTY;
  }

  private createHomeView(): HomeView | null {
    const tui = this.piTui;
    if (!tui) return null;
    return new HomeView({
      getState: () => ({
        cwd: this.cwd,
        gitBranch: this.gitBranch,
        sessionId: this.session.id,
        model: this.model,
        approvalMode: this.approvalMode,
        backendUrl: this.client.baseUrl,
      }),
      getRows: () => tui.terminal.rows || 30,
      requestRender: () => tui.requestRender(),
      color: this.color,
      reducedMotion: this.reducedMotion(),
    });
  }

  /**
   * Limpa a conversa exibida e recoloca a home (ou reidrata a sessão quando
   * chamado por /sessions). É o que /new precisa fazer: criar a sessão no
   * backend não bastava, a tela continuava com o histórico anterior.
   */
  private resetConversationView(next?: SessionDetail): void {
    const transcript = this.piTranscript;
    this.piEditor?.clearHistory();
    this.input.history = [];
    this.input.clear();
    for (const message of next?.messages ?? []) {
      if (message.role === "user") this.rememberPrompt(message.text);
    }
    if (!transcript) return;
    this.piHome?.stop();
    this.piHome = null;
    transcript.clear();
    this.piAssistantText = null;
    this.pendingTurn = undefined;
    this.streamingAssistantText = "";
    this.streamingReasoning = false;
    this.draftImages = [];
    this.running = next?.state === "running" || next?.state === "waiting_approval";
    if (!this.running) this.stopSpinner();

    const history = this.piHistory;
    if (history) history.clear();

    const messages = next?.messages ?? [];
    const hasMessages = messages.length > 0;
    if (!hasMessages) {
      const home = this.createHomeView();
      this.piHome = home;
      if (history && home) history.addChild(home);
    }

    if (history) history.addChild(transcript);

    if (hasMessages) {
      const recent = messages.slice(-60);
      for (const message of recent) {
        const blocks = message.blocks?.length ? message.blocks : [{ type: "text" as const, text: message.text }];
        for (const block of blocks) {
          if (block.type === "tool_call") {
            this.appendToolCard(formatToolCallCard({ ...block, name: block.name ?? "tool" }, { color: this.color }), "call");
          } else if (block.type === "tool_result") {
            this.appendToolCard(formatToolResultCard({ text: block.content, isError: block.isError ?? block.is_error }, { color: this.color }), "result");
          } else if (block.type === "text" && block.text?.trim()) {
            if (message.role === "user") transcript.addChild(this.userMessage(block.text));
            if (message.role === "assistant") transcript.addChild(new MarkdownText(block.text, this.color));
          }
        }
      }
    }

    this.piScroll?.scrollTo(0);
    this.redrawPrompt();
    this.piTui?.requestRender(true);
  }

  /** Remove a home da conversa na primeira mensagem, como na versão desktop. */
  private dismissHome(): void {
    if (!this.piHome) return;
    this.piHome.stop();
    this.piHistory?.removeChild(this.piHome);
    this.piHome = null;
    this.piTui?.requestRender(true);
  }

  private drawPrompt(): void {
    if (this.closed) return;
    const width = this.termWidth();
    const header = renderStatusHeader({
      projectName: basename(this.cwd) || this.cwd,
      gitBranch: this.gitBranch,
      model: this.model,
      approvalMode: this.approvalMode,
      sseStatus: this.sseStatus,
      running: this.running,
      statusLabel: this.currentStatusLabel(),
      planMode: this.planMode,
      color: this.color,
      width,
    });

    const lines: string[] = [header];

    if (this.modelPickerOpen) {
      lines.push(renderModelPicker(this.models, this.modelPickerIndex, this.model, this.color));
    } else if (this.pendingApproval) {
      lines.push(
        this.color
          ? "\x1b[33mPending approval:\x1b[39m press [y] approve, [a] allow session, [n] deny"
          : "Pending approval: press [y] approve, [a] allow session, [n] deny",
      );
    } else {
      const promptPrefix = this.color ? `\x1b[1;${ACCENT}m❯\x1b[22;39m ` : "❯ ";
      const contPrefix = this.color ? "\x1b[2m·\x1b[22m " : "· ";
      this.input.lines.forEach((line, idx) => {
        lines.push(`${idx === 0 ? promptPrefix : contPrefix}${line}`);
      });

      const currentVal = this.input.value;
      if (currentVal.startsWith("/") && !currentVal.includes("\n")) {
        const matches = matchSlashCommands(currentVal).slice(0, 5);
        if (matches.length > 0) {
          const hint = matches
            .map((m) => (this.color ? `\x1b[${ACCENT}m/${m.name}\x1b[39m \x1b[2m${m.description}\x1b[22m` : `/${m.name} ${m.description}`))
            .join("\n  ");
          lines.push(`  ${hint}`);
        }
      }
    }

    process.stdout.write(lines.join("\n"));
    // Conta linhas físicas do terminal (quebras automáticas e "\n" embutidos),
    // senão o apagamento sobe poucas linhas e deixa elementos repetidos.
    this.promptDrawnLines = countTerminalRows(lines, width);
  }

  private redrawPrompt(): void {
    if (this.closed) return;
    if (this.piTui) {
      this.syncPiStatus();
      this.piTui.requestRender();
      return;
    }
    if (this.streamingAssistantText.length > 0 || this.streamingReasoning) return;
    this.clearPromptRegion();
    this.drawPrompt();
  }

  private finishTurnStreamIfAny(): void {
    const pi = this.piTui !== null;
    if (this.streamingReasoning) {
      this.streamingReasoning = false;
      if (!pi) process.stdout.write("\n");
    }
    if (this.streamingAssistantText) {
      if (!pi) {
        const formatted = formatMarkdownHighlights(this.streamingAssistantText, {
          color: this.color,
        });
        // Reprint nicely highlighted markdown if single-chunk streaming didn't already format it.
        if (!this.streamingAssistantText.endsWith("\n")) {
          process.stdout.write("\n");
        }
        void formatted;
      }
      this.streamingAssistantText = "";
      this.piAssistantText = null;
    }
  }

  /**
   * Handles incoming realtime SSE events from `/api/events`.
   */
  handleRealtimeEvent(event: RealtimeEvent): void {
    if (
      event.sessionId &&
      event.sessionId !== this.session.id &&
      event.type !== "approval.mode_changed" &&
      !event.type.startsWith("session.")
    ) {
      return;
    }

    switch (event.type) {
      case "assistant.reasoning": {
        const text =
          typeof event.data.text === "string"
            ? event.data.text
            : typeof event.data.reasoning === "string"
              ? event.data.reasoning
              : "";
        if (!text) return;
        if (this.piTui) {
          // O status bar já mostra "Thinking..."; não escrever no stdout cru.
          break;
        }
        this.clearPromptRegion();
        if (!this.streamingReasoning) {
          this.streamingReasoning = true;
          process.stdout.write(this.color ? "\x1b[2;3mthinking: " : "thinking: ");
        }
        process.stdout.write(text);
        if (this.color) process.stdout.write("\x1b[22;23m");
        break;
      }

      case "assistant.delta": {
        const text =
          typeof event.data.text === "string"
            ? event.data.text
            : typeof event.data.delta === "string"
              ? event.data.delta
              : "";
        if (!text) return;
        this.clearPromptRegion();
        if (this.streamingReasoning) {
          this.streamingReasoning = false;
          process.stdout.write("\n");
        }
        if (this.pendingTurn && text.trim()) this.pendingTurn.sawAnswer = true;
        this.streamingAssistantText += text;
        if (this.piTui && this.piTranscript) {
          if (!this.piAssistantText) {
            this.piAssistantText = new MarkdownText(this.streamingAssistantText, this.color);
            this.piTranscript.addChild(this.piAssistantText);
          } else {
            this.piAssistantText.setText(this.streamingAssistantText);
          }
          this.syncPiStatus();
          this.piTui.requestRender();
        } else {
          process.stdout.write(text);
        }
        break;
      }

      case "tool.called": {
        if (this.pendingTurn) this.pendingTurn.sawAnswer = false;
        this.finishTurnStreamIfAny();
        const name = String(event.data.name ?? event.data.tool ?? "tool");
        const summary: ToolSummary | null =
          (event.data.summary as ToolSummary | undefined) ??
          (event.data.humanTitle || event.data.human_title
            ? {
                humanTitle: (event.data.humanTitle ?? event.data.human_title) as string,
                humanDescription: (event.data.humanDescription ?? event.data.human_description) as string,
                target: (event.data.target as string | null | undefined) ?? null,
                riskLevel: (event.data.riskLevel ?? event.data.risk_level) as string | undefined,
                diffStats: (event.data.diffStats ?? event.data.diff_stats) as [number, number] | undefined,
              }
            : null);
        this.appendToolCard(
          formatToolCallCard(
            { name, arguments: event.data.arguments, summary },
            { color: this.color },
          ), "call",
        );
        break;
      }

      case "tool.result": {
        if (this.pendingTurn) this.pendingTurn.sawAnswer = false;
        this.finishTurnStreamIfAny();
        const isError = Boolean(event.data.isError ?? event.data.is_error);
        const text =
          typeof event.data.text === "string"
            ? event.data.text
            : typeof event.data.content === "string"
              ? event.data.content
              : "";
        this.appendToolCard(
          formatToolResultCard(
            { isError, text },
            { color: this.color },
          ), "result",
        );
        break;
      }

      case "turn.diff": {
        const entry: FileDiffEntry = {
          path: String(event.data.path ?? ""),
          operation: String(event.data.operation ?? "edit"),
          added: Number(event.data.added ?? 0),
          removed: Number(event.data.removed ?? 0),
          patch: String(event.data.patch ?? ""),
          callId: (event.data.callId ?? event.data.call_id ?? null) as string | null,
          createdAt: (event.data.createdAt ?? event.data.created_at ?? "") as string,
        };
        if (entry.path) {
          this.turnDiffs.push(entry);
        }
        break;
      }

      case "approval.requested": {
        this.finishTurnStreamIfAny();
        const approval: PendingApproval = {
          id: String(event.data.id ?? event.data.approvalId ?? ""),
          tool: String(event.data.tool ?? "tool"),
          arguments: event.data.arguments ?? {},
          createdAt: String(event.data.createdAt ?? event.at ?? ""),
          sessionId: event.sessionId ?? (event.data.sessionId as string | undefined) ?? null,
          callId: (event.data.callId as string | undefined) ?? null,
          humanTitle: (event.data.humanTitle ?? event.data.human_title ?? null) as string | null,
          humanDescription: (event.data.humanDescription ?? event.data.human_description ?? null) as string | null,
          target: (event.data.target ?? null) as string | null,
          riskLevel: (event.data.riskLevel ?? event.data.risk_level ?? null) as string | null,
          diffStats: (event.data.diffStats ?? event.data.diff_stats ?? null) as [number, number] | null,
        };
        if (approval.id) {
          this.pendingApproval = approval;
          this.running = true;
          if (this.piTui) {
            this.redrawPrompt();
          } else {
            this.writeLogLine(formatApprovalPrompt(approval, { color: this.color, width: this.termWidth() }));
          }
        }
        break;
      }

      case "approval.resolved": {
        const outcome = event.data.outcome as Record<string, unknown> | undefined;
        const resolvedId = String(
          event.data.id ??
            event.data.approvalId ??
            outcome?.approvalId ??
            outcome?.approval_id ??
            "",
        );
        if (
          this.pendingApproval &&
          (!resolvedId || resolvedId === this.pendingApproval.id)
        ) {
          const decisionRaw =
            event.data.decision ?? outcome?.decision ?? (outcome?.approved === false ? "deny" : "approve");
          const approved = String(decisionRaw).toLowerCase() !== "deny" && String(decisionRaw).toLowerCase() !== "denied";
          const title = this.pendingApproval.humanTitle ?? this.pendingApproval.tool;
          this.pendingApproval = null;
          this.writeLogLine(
            this.color
              ? approved
                ? `\x1b[32m✓ Approved:\x1b[39m ${title}`
                : `\x1b[31m✕ Denied:\x1b[39m ${title}`
              : `${approved ? "Approved" : "Denied"}: ${title}`,
          );
        }
        break;
      }

      case "approval.mode_changed": {
        const next = normalizeApprovalMode(event.data.mode);
        if (next && next !== this.approvalMode) {
          this.approvalMode = next;
          this.writeLogLine(
            `Approval mode changed to ${formatApprovalModeBadge(next, { color: this.color })}`,
          );
        }
        break;
      }

      case "session.created":
      case "session.cancelled":
      case "session.updated": {
        const sessionObj = event.data.session as Partial<SessionDetail> | undefined;
        if (sessionObj?.id === this.session.id) {
          this.session = { ...this.session, ...sessionObj };
          if (event.type === "session.cancelled") this.pendingApproval = null;
          if (
            this.running &&
            sessionObj.state &&
            ["idle", "completed", "failed", "cancelled"].includes(sessionObj.state)
          ) {
            this.finishTurnStreamIfAny();
            this.running = false;
            this.stopSpinner();
          }
          this.redrawPrompt();
        }
        break;
      }

      case "command.result": {
        const text = typeof event.data.text === "string" ? event.data.text : "";
        if (text) this.writeLogLine(text);
        break;
      }

      case "assistant.done":
      case "agent.done":
      case "agent.finished": {
        const turn = this.pendingTurn;
        if (turn && (event.data.reason === "Completed" || event.data.reason === "EndTurn")) {
          if (turn.reconciling) break;
          if (turn.sawAnswer) this.pendingTurn = undefined;
          else void this.restoreFinalReply(turn);
        } else if (event.data.reason === "Cancelled") {
          this.pendingTurn = undefined;
        }
        this.finishTurnStreamIfAny();
        this.running = false;
        this.stopSpinner();
        if (this.turnDiffs.length > 0) {
          const summary = formatTurnDiffSummary(this.turnDiffs, { color: this.color });
          this.turnDiffs = [];
          this.writeLogLine(summary);
        } else {
          this.redrawPrompt();
        }
        break;
      }

      case "agent.error": {
        this.pendingTurn = undefined;
        this.finishTurnStreamIfAny();
        this.running = false;
        this.stopSpinner();
        const msg =
          typeof event.data.message === "string"
            ? event.data.message
            : typeof event.data.error === "string"
              ? event.data.error
              : "Agent error";
        this.writeLogLine(
          this.color ? `\x1b[31mError:\x1b[39m ${msg}` : `Error: ${msg}`,
        );
        break;
      }
    }
  }

  private async handleRawStdin(rawChunk: string): Promise<void> {
    if (this.closed) return;
    let remaining = rawChunk;

    while (remaining.length > 0) {
      if (this.inBracketedPaste) {
        const endIdx = remaining.indexOf("\x1b[201~");
        if (endIdx === -1) {
          this.bracketedPasteBuffer += remaining;
          return;
        }
        this.bracketedPasteBuffer += remaining.slice(0, endIdx);
        remaining = remaining.slice(endIdx + 6);
        this.inBracketedPaste = false;
        const pasted = this.bracketedPasteBuffer;
        this.bracketedPasteBuffer = "";
        if (!this.pendingApproval && !this.modelPickerOpen && pasted.length > 0) {
          this.input.insertText(pasted);
          this.redrawPrompt();
        }
        continue;
      }

      const startIdx = remaining.indexOf("\x1b[200~");
      if (startIdx !== -1) {
        const before = remaining.slice(0, startIdx);
        if (before) await this.processTokens(splitStdinTokens(before));
        this.inBracketedPaste = true;
        this.bracketedPasteBuffer = "";
        remaining = remaining.slice(startIdx + 6);
        continue;
      }

      await this.processTokens(splitStdinTokens(remaining));
      break;
    }
  }

  private async processTokens(tokens: string[]): Promise<void> {
    for (const token of tokens) {
      const key = parseTerminalKey(token);
      await this.handleKey(key);
    }
  }

  private async submitApprovalDecision(decision: ApprovalDecision): Promise<void> {
    const target = this.pendingApproval;
    if (!target || this.submittingApprovalId === target.id) return;
    const sessionId = target.sessionId ?? target.session_id ?? this.session.id;
    this.submittingApprovalId = target.id;
    try {
      await this.client.resolveApproval(target.id, decision, sessionId);
      if (this.session.id === sessionId && this.pendingApproval?.id === target.id) {
        this.pendingApproval = null;
        this.redrawPrompt();
      }
    } catch (error) {
      if (this.session.id !== sessionId || this.pendingApproval?.id !== target.id) return;
      this.writeLogLine(
        this.color
          ? `\x1b[31mApproval error:\x1b[39m ${error instanceof Error ? error.message : String(error)}`
          : `Approval error: ${error instanceof Error ? error.message : String(error)}`,
      );
    } finally {
      if (this.submittingApprovalId === target.id) this.submittingApprovalId = null;
    }
  }

  private async cycleApprovalModeAction(): Promise<void> {
    const optimistic = nextApprovalMode(this.approvalMode);
    try {
      const updated = await this.client.setApprovalMode(optimistic);
      this.approvalMode = updated;
      this.writeLogLine(
        `Approval mode -> ${formatApprovalModeBadge(updated, { color: this.color })}`,
      );
    } catch (error) {
      this.writeLogLine(
        `Failed to cycle approval mode: ${error instanceof Error ? error.message : String(error)}`,
      );
    }
  }

  private openSessionPicker(sessions: SessionSummary[], open: (session: SessionDetail) => void): void {
    const tui = this.piTui;
    if (!tui || this.closed) return;
    const view = new Container();
    view.addChild(new Text(bold(fg("warm", "Sessions", this.color), this.color)
      + fg("muted", "  ↑↓ navigate · Enter open · Esc back", this.color), 1, 0));
    const list = new SelectList(sessions.map((session) => ({
      value: session.id,
      label: (stripAnsi(session.title || "").replace(/\s+/g, " ").replace(/[\x00-\x1f\x7f-\x9f]/g, "").trim() || "Untitled") + `  ·  ${session.id}`,
    })), Math.max(1, Math.min(9, tui.terminal.rows - 6)), {
      selectedPrefix: (text) => fg("warm", text, this.color),
      selectedText: (text) => bold(fg("warm", text, this.color), this.color),
      description: (text) => fg("muted", text, this.color),
      scrollInfo: (text) => fg("dim", text, this.color),
      noMatch: () => fg("muted", "  No sessions here · /new to create one", this.color),
    }, {
      truncatePrimary: ({ item, text, maxWidth }) => {
        const suffix = `  ·  ${item.value}`;
        return maxWidth > suffix.length
          ? truncateWidth(text.slice(0, -suffix.length), maxWidth - suffix.length) + suffix
          : truncateWidth(item.value, maxWidth);
      },
    });
    const picker = { list, view };
    this.sessionPicker = picker;
    list.onCancel = () => {
      this.sessionPicker = undefined;
      this.redrawPrompt();
    };
    let opening = false;
    list.onSelect = async ({ value }) => {
      if (opening) return;
      if (value === this.session.id) {
        list.onCancel?.();
        return;
      }
      opening = true;
      try {
        const next = await this.client.getSession(value);
        if (this.closed || this.sessionPicker !== picker) return;
        this.sessionPicker = undefined;
        open(next);
      } catch (error) {
        if (this.sessionPicker !== picker || this.closed) return;
        this.sessionPicker = undefined;
        this.writeLogLine(fg("error", `Could not open session: ${error instanceof Error ? error.message : String(error)}`, this.color));
      }
    };
    view.addChild(list);
    this.redrawPrompt();
  }

  private openModelPickerModal(): void {
    if (this.models.length === 0) {
      this.writeLogLine("No models available.");
      return;
    }
    this.modelPickerOpen = true;
    const idx = this.models.findIndex((m) => m.id === this.model);
    this.modelPickerIndex = idx >= 0 ? idx : 0;
    this.redrawPrompt();
  }

  async handleKey(key: ParsedKey): Promise<void> {
    if (this.closed) return;

    if (key === "ctrl+c") {
      this.pasteBurst.reset();
      if (this.modelPickerOpen) {
        this.modelPickerOpen = false;
        this.redrawPrompt();
        return;
      }
      if (this.running) {
        this.running = false;
        this.lastCtrlCAt = Date.now();
        await this.client.cancelSession(this.session.id).catch(() => {});
        this.writeLogLine(
          this.color
            ? "\x1b[33mCancelled active turn.\x1b[39m (Press Ctrl+C again to exit)"
            : "Cancelled active turn. (Press Ctrl+C again to exit)",
        );
        return;
      }
      const now = Date.now();
      if (this.input.value.length > 0 && now - this.lastCtrlCAt > 1_500) {
        this.input.clear();
        this.lastCtrlCAt = now;
        this.writeLogLine("Cleared input. Press Ctrl+C again to exit.");
        return;
      }
      if (now - this.lastCtrlCAt <= 1_500 || this.input.value.length === 0) {
        this.close();
        return;
      }
      this.lastCtrlCAt = now;
      return;
    }

    if (key === "ctrl+l") {
      process.stdout.write("\x1b[2J\x1b[H");
      this.promptDrawnLines = 0;
      this.renderWelcome();
      this.drawPrompt();
      return;
    }

    if (key === "shift+tab") {
      await this.cycleApprovalModeAction();
      return;
    }

    if (key === "ctrl+m" || key === "alt+m") {
      if (this.modelPickerOpen) {
        this.modelPickerOpen = false;
        this.redrawPrompt();
      } else {
        this.openModelPickerModal();
      }
      return;
    }

    if (this.modelPickerOpen) {
      if (key === "escape") {
        this.modelPickerOpen = false;
        this.redrawPrompt();
        return;
      }
      if (key === "up" || (typeof key === "object" && key.text === "k")) {
        this.modelPickerIndex =
          (this.modelPickerIndex - 1 + this.models.length) % this.models.length;
        this.redrawPrompt();
        return;
      }
      if (key === "down" || (typeof key === "object" && key.text === "j")) {
        this.modelPickerIndex = (this.modelPickerIndex + 1) % this.models.length;
        this.redrawPrompt();
        return;
      }
      if (key === "enter") {
        const chosen = this.models[this.modelPickerIndex];
        this.modelPickerOpen = false;
        if (chosen) {
          this.model = chosen.id;
          this.persistPreferences();
          this.writeLogLine(`Model switched to ${formatModelLabel(chosen.id)} (${chosen.id})`);
        } else {
          this.redrawPrompt();
        }
        return;
      }
      if (typeof key === "object" && /^[1-9]$/.test(key.text)) {
        const idx = Number(key.text) - 1;
        if (idx >= 0 && idx < this.models.length) {
          const chosen = this.models[idx]!;
          this.modelPickerOpen = false;
          this.model = chosen.id;
          this.persistPreferences();
          this.writeLogLine(`Model switched to ${formatModelLabel(chosen.id)} (${chosen.id})`);
        }
        return;
      }
      return;
    }

    if (this.pendingApproval) {
      if (typeof key === "object") {
        const ch = key.text.toLowerCase();
        if (ch === "y") {
          await this.submitApprovalDecision("approve");
          return;
        }
        if (ch === "a") {
          await this.submitApprovalDecision("allow_session");
          return;
        }
        if (ch === "n") {
          await this.submitApprovalDecision("deny");
          return;
        }
      }
      if (key === "escape") {
        await this.submitApprovalDecision("deny");
      }
      return;
    }

    if (key === "tab") {
      const val = this.input.value;
      if (val.startsWith("/") && !val.includes(" ") && !val.includes("\n")) {
        const matches = matchSlashCommands(val);
        if (matches.length > 0) {
          this.input.setValue(`/${matches[0]!.name} `);
          this.redrawPrompt();
        }
      }
      return;
    }

    if (key === "shift+enter" || key === "alt+enter" || key === "ctrl+j") {
      this.input.insertNewline();
      this.redrawPrompt();
      return;
    }

    if (key === "enter") {
      if (this.pasteBurst.shouldInsertNewlineInsteadOfSubmit()) {
        this.input.insertNewline();
        this.redrawPrompt();
        return;
      }
      const text = this.input.value.trim();
      if (!text) return;
      this.input.clear();
      this.clearPromptRegion();
      await this.submitUserLine(text);
      return;
    }

    if (key === "backspace") {
      this.input.backspace();
      this.redrawPrompt();
      return;
    }
    if (key === "alt+backspace" || key === "ctrl+w") {
      this.input.deleteWordBack();
      this.redrawPrompt();
      return;
    }
    if (key === "delete") {
      this.input.deleteForward();
      this.redrawPrompt();
      return;
    }
    if (key === "left") {
      this.input.moveLeft();
      this.redrawPrompt();
      return;
    }
    if (key === "right") {
      this.input.moveRight();
      this.redrawPrompt();
      return;
    }
    if (key === "up") {
      this.input.moveUpOrHistory();
      this.redrawPrompt();
      return;
    }
    if (key === "down") {
      this.input.moveDownOrHistory();
      this.redrawPrompt();
      return;
    }
    if (key === "home" || key === "ctrl+a") {
      this.input.moveHome();
      this.redrawPrompt();
      return;
    }
    if (key === "end" || key === "ctrl+e") {
      this.input.moveEnd();
      this.redrawPrompt();
      return;
    }
    if (key === "ctrl+u") {
      this.input.killToStart();
      this.redrawPrompt();
      return;
    }
    if (key === "ctrl+k") {
      this.input.killToEnd();
      this.redrawPrompt();
      return;
    }

    if (typeof key === "object") {
      this.pasteBurst.onPlainChar();
      this.input.insertText(key.text);
      this.redrawPrompt();
    }
  }

  private async restoreFinalReply(turn: NonNullable<NovidiaTui["pendingTurn"]>): Promise<void> {
    turn.reconciling = true;
    const session = await this.client.getSession(turn.sessionId).catch(() => undefined);
    if (this.pendingTurn !== turn) return;
    this.pendingTurn = undefined;
    if (!session || this.closed || turn.sawAnswer) return;
    const lastUser = session.messages.findLast((message) => message.role === "user");
    const final = session.messages.at(-1);
    if (lastUser?.text.trim() === turn.text.trim() && final?.role === "assistant"
      && final.text.trim() && !final.blocks?.some((block) => block.type === "tool_call")) {
      this.writeLogLine(renderMarkdown(final.text, { color: this.color, width: this.termWidth() }).join("\n"));
    }
  }

  private rememberPrompt(text: string): void {
    this.input.commitHistory(text);
    this.piEditor?.addToHistory(text);
  }

  private async submitUserLine(text: string): Promise<void> {
    if (text.startsWith("/")) {
      this.writeLogLine(this.color ? `\x1b[2m❯ ${text}\x1b[22m` : `❯ ${text}`);
      const ctx: SlashCommandContext = {
        client: this.client,
        cwd: this.cwd,
        sessionId: this.session.id,
        model: this.model,
        approvalMode: this.approvalMode,
        planMode: this.planMode,
        color: this.color,
        availableModels: this.models,
        availableSkills: this.skills,
        refreshSkills: () => this.refreshSkills(),
        setSession: (next) => {
          const previousWorkspace = this.session.workspace || this.cwd;
          this.session = next;
          if ((next.workspace || this.cwd) !== previousWorkspace) {
            this.skills = [];
            this.syncAutocomplete();
            void this.refreshSkills().catch(() => {});
          }
          this.turnDiffs = [];
          this.pendingApproval = next.pendingApproval ?? next.pending_approval ?? null;
          this.resetConversationView(next);
        },
        setModel: (next) => {
          this.model = next;
          this.persistPreferences();
          this.redrawPrompt();
        },
        setApprovalMode: (next) => {
          this.approvalMode = next;
          this.redrawPrompt();
        },
        setPlanMode: (next) => {
          this.planMode = next;
          this.persistPreferences();
          this.redrawPrompt();
        },
        goal: this.goal,
        setGoal: (next) => {
          this.goal = next?.trim() ? next : undefined;
          this.persistPreferences();
        },
        print: (msg) => this.writeLogLine(msg),
        printError: (msg) =>
          this.writeLogLine(this.color ? `\x1b[31m${msg}\x1b[39m` : msg),
        openSessionPicker: this.piTui ? (sessions) => this.openSessionPicker(sessions, ctx.setSession) : undefined,
        openModelPicker: () => this.openModelPickerModal(),
        quit: () => this.close(),
        onSessionMessageSent: () => {
          this.running = true;
          this.redrawPrompt();
        },
      };
      try {
        await executeSlashCommand(ctx, text);
      } catch (error) {
        this.writeLogLine(
          this.color
            ? `\x1b[31mCommand error:\x1b[39m ${error instanceof Error ? error.message : String(error)}`
            : `Command error: ${error instanceof Error ? error.message : String(error)}`,
        );
      }
      return;
    }

    const session = this.session;
    const sessionId = session.id;
    const turn = { sessionId, text, sawAnswer: false };
    this.pendingTurn = turn;
    const images = this.draftImages.splice(0);
    const attachmentLabel = images.length ? `[${images.length} PNG]` : "";
    const message = [text, attachmentLabel].filter(Boolean).join(" ");
    if (this.piTranscript) {
      this.piTranscript.addChild(this.userMessage(message));
    } else {
      this.writeLogLine(`You\n❯ ${message}`);
    }
    this.running = true;
    this.turnDiffs = [];
    this.streamingReasoning = false;
    this.streamingAssistantText = "";
    this.dismissHome();
    this.piScroll?.scrollToEnd();
    this.redrawPrompt();

    try {
      await this.client.sendMessage(sessionId, {
        text,
        model: this.model,
        planMode: this.planMode,
        attachments: images.map((image, index) => ({
          name: `clipboard-${index + 1}.png`,
          encoding: "base64",
          content: image.toString("base64"),
        })),
      });
      if (this.session.id === sessionId) this.rememberPrompt(text);
      if (text && !session.messages.some((entry) => entry.role === "user")) {
        const named = await this.client.nameSessionFromPrompt(session).catch(() => session);
        if (this.session.id === sessionId) this.session.title = named.title;
      }
    } catch (error) {
      if (this.session.id !== sessionId) return;
      if (this.pendingTurn === turn) this.pendingTurn = undefined;
      this.running = false;
      if (images.length) {
        this.draftImages.unshift(...images);
        if (!this.piEditor?.getText()) this.piEditor?.setText(text);
      }
      this.writeLogLine(
        this.color
          ? `\x1b[31mSend failed:\x1b[39m ${error instanceof Error ? error.message : String(error)}`
          : `Send failed: ${error instanceof Error ? error.message : String(error)}`,
      );
    }
  }
}
