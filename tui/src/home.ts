import type { Component } from "./pi-tui";
import type { ApprovalMode } from "./backend-client";
import { formatModelLabel, truncateWidth, visibleWidth } from "./format";
import { bold, dim, fg } from "./palette";

/**
 * Gravura do canivete convertida para braille. Braille é texto: acompanha a
 * baseline da TUI, não depende do protocolo de imagens do terminal e por isso
 * não desalinha como o PNG em células Kitty.
 */
const KNIFE_FULL = [
  "⠰⣶⣤⣤⣀⣀⡀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⣴⣿⠏⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀",
  "⠀⠘⢿⣶⣌⠻⢯⣷⣦⣄⠀⠀⠀⠀⠀⠀⠀⠀⢀⣼⠏⠉⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀",
  "⠀⠀⠀⠙⢿⣷⣤⣀⠉⠛⠿⢦⣀⠀⠀⠀⣠⢾⠟⠁⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀",
  "⠀⠀⠀⠀⠀⠈⠙⠻⢿⣶⣤⣼⣫⣷⣤⣾⣷⠓⠁⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀",
  "⠀⠀⠀⠀⠀⠀⠀⠀⠀⠈⠙⢻⣿⣿⣿⣿⣯⣗⣶⣤⣄⣀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀",
  "⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠐⢹⡿⠿⣫⣶⣾⣯⣿⣟⢿⣽⣓⠶⢤⣀⡀⠀⠀⠀⠀⠀⠀⠀⠀",
  "⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠈⠁⠒⠩⡻⣿⣿⣿⣿⣿⣽⣟⣶⢦⣭⣷⣦⣤⣀⠀⠀⠀⠀",
  "⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠈⠈⠉⠛⠻⠿⣿⣿⣿⣿⣿⣿⣿⡽⣻⢿⣷⣆⠀",
  "⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠈⠀⠊⠉⠛⠻⠿⢯⣞⣵⣿⣉⣻⠧",
  "⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠐⠬⡻⠛⠛⠿⠁",
] as const;

const KNIFE_SMALL = [
  "⠲⣶⢦⣤⣀⠀⠀⠀⠀⠀⢀⡾⠃⠀⠀⠀⠀⠀⠀⠀",
  "⠀⠙⠷⣬⡉⠳⣦⡀⢀⣴⠟⠀⠀⠀⠀⠀⠀⠀⠀⠀",
  "⠀⠀⠀⠈⠙⠳⢿⣿⣿⣯⣄⣀⠀⠀⠀⠀⠀⠀⠀⠀",
  "⠀⠀⠀⠀⠀⠀⠀⠛⠻⢿⣿⣿⣿⣵⣲⣄⣀⠀⠀⠀",
  "⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠙⠛⠿⣿⣿⣿⣿⣿⣶⡄",
  "⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠈⠉⠛⠿⠷⠏",
] as const;

export interface HomeScreenState {
  cwd: string;
  gitBranch?: string | null;
  sessionId: string;
  model: string;
  approvalMode: ApprovalMode;
  backendUrl: string;
}

export interface HomeScreenOptions extends HomeScreenState {
  width: number;
  rows?: number;
  color?: boolean;
  /** Linhas já reveladas da gravura. Ausente = gravura completa. */
  reveal?: number;
}

function center(text: string, width: number): string {
  const textWidth = visibleWidth(text);
  if (textWidth >= width) return truncateWidth(text, width);
  const left = Math.floor((width - textWidth) / 2);
  return `${" ".repeat(left)}${text}`;
}

function shortenPath(path: string, maxWidth: number): string {
  if (path.length <= maxWidth) return path;
  if (maxWidth <= 1) return "…";
  return `…${path.slice(path.length - (maxWidth - 1))}`;
}

function approvalLabel(mode: ApprovalMode): string {
  switch (mode) {
    case "accept_edits":
      return "Accept Edits";
    case "yolo":
      return "YOLO";
    default:
      return "Normal";
  }
}

function artFor(width: number, rows: number): { lines: readonly string[]; width: number; rows: number } | null {
  if (rows >= 22 && width >= KNIFE_FULL[0].length + 6) {
    return { lines: KNIFE_FULL, width: KNIFE_FULL[0].length, rows: KNIFE_FULL.length };
  }
  if (rows >= 16 && width >= KNIFE_SMALL[0].length + 4) {
    return { lines: KNIFE_SMALL, width: KNIFE_SMALL[0].length, rows: KNIFE_SMALL.length };
  }
  return null;
}

/**
 * Tela inicial da TUI. Grande, centralizada e sem caixa: a gravura é o herói
 * e o texto respira em volta dela, como na versão desktop.
 */
export function renderHomeScreen(options: HomeScreenOptions): string[] {
  const color = options.color ?? false;
  const width = Math.max(1, Math.floor(options.width));
  const rows = options.rows ?? 30;
  const art = artFor(width, rows);
  const reveal = options.reveal ?? art?.rows ?? 0;
  const ink = (text: string) => fg("ink", text, color);
  const accent = (text: string) => fg("warm", text, color);
  const muted = (text: string) => fg("muted", text, color);
  const subtle = (text: string) => dim(fg("dim", text, color), color);

  const lines: string[] = [""];

  if (art) {
    art.lines.forEach((line, index) => {
      if (index < reveal) {
        const edge = index === reveal - 1 && reveal < art.rows;
        lines.push(center(edge ? bold(accent(line), color) : accent(line), width));
      } else {
        lines.push("");
      }
    });
    lines.push("");
  }

  const wordmark = bold(accent("Novidia"), color);
  const tagline = muted("A pocketknife for local AI.");
  const greeting = ink("What should we build today?");
  const branch = options.gitBranch ? ` (${options.gitBranch})` : "";
  const meta = subtle(
    `${shortenPath(options.cwd, Math.max(20, width - 30))}${branch}  ·  ${formatModelLabel(options.model)}  ·  ${approvalLabel(options.approvalMode)}`,
  );
  const hints = subtle("/help commands   ·   Shift+Tab mode   ·   Ctrl+M model");

  lines.push(center(wordmark, width));
  if (width >= 42) lines.push(center(tagline, width));
  lines.push("");
  if (width >= 34) lines.push(center(greeting, width));
  lines.push("");
  if (width >= 36) {
    lines.push(center(meta, width));
    lines.push(center(hints, width));
  }
  lines.push("");

  return lines;
}

export interface HomeViewOptions {
  getState: () => HomeScreenState;
  getRows: () => number;
  requestRender: () => void;
  color?: boolean;
  /** Desativa o desenho progressivo (CI, movimento reduzido ou terminal burro). */
  reducedMotion?: boolean;
}

/**
 * Assinatura visual: a gravura é "afiada" linha a linha na abertura e volta a
 * aparecer inteira quando a sessão é reiniciada. É a única animação própria da
 * home; o resto da interface permanece estático.
 */
export class HomeView implements Component {
  private reveal: number;
  private timer: ReturnType<typeof setInterval> | null = null;
  private readonly total: number;

  constructor(private readonly options: HomeViewOptions) {
    this.total = KNIFE_FULL.length;
    this.reveal = options.reducedMotion ? this.total : 1;
    if (!options.reducedMotion) {
      this.timer = setInterval(() => {
        this.reveal += 1;
        if (this.reveal >= this.total) {
          this.reveal = this.total;
          this.stop();
        }
        this.options.requestRender();
      }, 42);
      this.timer.unref?.();
    }
  }

  stop(): void {
    if (!this.timer) return;
    clearInterval(this.timer);
    this.timer = null;
  }

  invalidate(): void {
    // A home não guarda cache: o estado (sessão, modelo, largura) vem do host.
  }

  render(width: number): string[] {
    return renderHomeScreen({
      ...this.options.getState(),
      width,
      rows: this.options.getRows(),
      color: this.options.color,
      reveal: this.reveal,
    });
  }
}

/** Linha de atalhos dentro do composer, alinhada à largura útil da caixa. */
export function renderComposerHints(options: {
  model: string;
  approvalMode: ApprovalMode;
  running: boolean;
  imageCount?: number;
  width: number;
  color?: boolean;
}): string {
  const color = options.color ?? false;
  const width = Math.max(1, options.width);
  const images = options.imageCount ? `${options.imageCount} PNG · Esc remover` : "";
  const left = images || `${formatModelLabel(options.model)}  ·  ${approvalLabel(options.approvalMode)}`;
  const right = options.running ? "Esc cancela  ·  aguarde" : "⏎ enviar  ·  ⇧⏎ nova linha";
  const plainLeft = left;
  const plainRight = right;
  if (plainLeft.length + plainRight.length + 2 > width) {
    return fg(images ? "warm" : "muted", truncateWidth(plainLeft, width), color);
  }
  const gap = " ".repeat(width - plainLeft.length - plainRight.length);
  return `${fg(images ? "warm" : "muted", plainLeft, color)}${gap}${fg("dim", plainRight, color)}`;
}
