/**
 * Paleta única da TUI, alinhada ao DESIGN.md e ao brand/README.md.
 * O tom quente destaca marca e autoria sobre a base neutra.
 */
export const PALETTE = {
  ink: "#f2f2f2",
  accent: "#c6c6c6",
  muted: "#ababab",
  dim: "#7d7d7d",
  line: "#3b3b3b",
  canvas: "#171717",
  surface: "#202020",
  warm: "#f2e4cb",
  bronze: "#9e8264",
  warning: "#d8aa6d",
  success: "#a8c99b",
  info: "#a9c6dc",
  error: "#e1a19a",
} as const;

export type PaletteColor = keyof typeof PALETTE;

function hexToRgb(hex: string): [number, number, number] {
  const value = hex.replace("#", "");
  return [
    Number.parseInt(value.slice(0, 2), 16),
    Number.parseInt(value.slice(2, 4), 16),
    Number.parseInt(value.slice(4, 6), 16),
  ];
}

/** Aplica uma cor truecolor sem concatenação manual de `\x1b[38;2;...]`. */
export function fg(color: PaletteColor | string, text: string, enabled: boolean): string {
  if (!enabled) return text;
  const hex = color in PALETTE ? PALETTE[color as PaletteColor] : color;
  const [r, g, b] = hexToRgb(hex);
  return `\x1b[38;2;${r};${g};${b}m${text}\x1b[39m`;
}

export function bold(text: string, enabled: boolean): string {
  return enabled ? `\x1b[1m${text}\x1b[22m` : text;
}

export function dim(text: string, enabled: boolean): string {
  return enabled ? `\x1b[2m${text}\x1b[22m` : text;
}
