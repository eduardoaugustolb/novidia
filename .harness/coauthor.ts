import { readFileSync, writeFileSync } from "node:fs";

export const DEFAULT_COAUTHOR_NAME = "Ivvo";
export const DEFAULT_COAUTHOR_EMAIL = "ivvo@eduardoaugusto.work";

export type CoauthorMode = "append" | "replace";

export interface CoauthorOptions {
  name?: string;
  email?: string;
  mode?: CoauthorMode;
  disabled?: boolean;
}

const TRAILER_LINE_RE = /^[A-Za-z0-9-]+:\s+\S/;
const COAUTHOR_LINE_RE = /^co-authored-by:\s*(.+)$/i;
const SCISSORS_RE = /^# -+ >8 -+$/m;
const AUTOSQUASH_RE = /^(?:fixup|squash|amend)! /;
const KNOWN_IVVO_HANDLE_RE = /\b(?:ivvo|withivvo|novidia)\b/i;

function isIvvoCoauthorLine(line: string, targetName: string, targetEmail: string): boolean {
  const match = COAUTHOR_LINE_RE.exec(line.trim());
  if (!match) return false;
  const value = match[1].trim();
  const lower = value.toLowerCase();
  if (lower.includes(targetEmail.toLowerCase())) return true;
  if (lower.includes(DEFAULT_COAUTHOR_EMAIL)) return true;
  if (KNOWN_IVVO_HANDLE_RE.test(value)) return true;

  const angleIdx = value.indexOf("<");
  const displayName = (angleIdx >= 0 ? value.slice(0, angleIdx) : value).trim().toLowerCase();
  return displayName.length > 0 && displayName === targetName.trim().toLowerCase();
}

function splitScissors(message: string): { head: string; scissors: string } {
  const match = SCISSORS_RE.exec(message);
  if (!match || match.index === undefined) {
    return { head: message, scissors: "" };
  }
  return {
    head: message.slice(0, match.index),
    scissors: message.slice(match.index),
  };
}

export function applyIvvoCoauthor(message: string, options: CoauthorOptions = {}): string {
  if (options.disabled) return message;

  const name = options.name?.trim() || DEFAULT_COAUTHOR_NAME;
  const email = options.email?.trim() || DEFAULT_COAUTHOR_EMAIL;
  const mode: CoauthorMode = options.mode === "replace" ? "replace" : "append";
  const canonical = `Co-authored-by: ${name} <${email}>`;

  const { head, scissors } = splitScissors(message);
  const lines = head.split(/\r?\n/);

  let lastNonCommentIdx = -1;
  for (let i = lines.length - 1; i >= 0; i--) {
    const trimmed = lines[i].trim();
    if (trimmed !== "" && !trimmed.startsWith("#")) {
      lastNonCommentIdx = i;
      break;
    }
  }
  if (lastNonCommentIdx === -1) return message;

  const firstActiveLine = lines.find((line) => {
    const trimmed = line.trim();
    return trimmed !== "" && !trimmed.startsWith("#");
  });
  if (firstActiveLine && AUTOSQUASH_RE.test(firstActiveLine)) {
    return message;
  }

  const activeLines = lines.slice(0, lastNonCommentIdx + 1);
  const trailingLines = lines.slice(lastNonCommentIdx + 1);

  let paragraphStart = activeLines.length - 1;
  while (paragraphStart > 0 && activeLines[paragraphStart - 1].trim() !== "") {
    paragraphStart--;
  }

  const finalParagraph = activeLines.slice(paragraphStart);
  const isTrailerBlock =
    paragraphStart > 0 && finalParagraph.every((line) => TRAILER_LINE_RE.test(line));

  let nextActiveLines: string[];
  if (isTrailerBlock) {
    const updatedTrailers: string[] = [];
    let insertedCanonical = false;

    for (const line of finalParagraph) {
      if (mode === "replace") {
        if (COAUTHOR_LINE_RE.test(line.trim())) {
          if (!insertedCanonical) {
            updatedTrailers.push(canonical);
            insertedCanonical = true;
          }
          continue;
        }
        updatedTrailers.push(line);
      } else {
        if (isIvvoCoauthorLine(line, name, email)) {
          if (!insertedCanonical) {
            updatedTrailers.push(canonical);
            insertedCanonical = true;
          }
          continue;
        }
        updatedTrailers.push(line);
      }
    }

    if (!insertedCanonical) {
      updatedTrailers.push(canonical);
    }

    nextActiveLines = [...activeLines.slice(0, paragraphStart), ...updatedTrailers];
  } else {
    nextActiveLines = [...activeLines, "", canonical];
  }

  const hasTrailingComment = trailingLines.some((line) => line.trim().startsWith("#"));
  let rebuiltHead: string;
  if (hasTrailingComment) {
    rebuiltHead = [...nextActiveLines, ...trailingLines].join("\n");
    if (scissors && !rebuiltHead.endsWith("\n")) {
      rebuiltHead += "\n";
    }
  } else {
    rebuiltHead = `${nextActiveLines.join("\n")}\n`;
  }

  return `${rebuiltHead}${scissors}`;
}

export function resolveCoauthorOptionsFromEnv(
  env: Record<string, string | undefined> = process.env,
): CoauthorOptions {
  const disabled = env.IVVO_NO_COAUTHOR === "1" || env.IVVO_COAUTHOR === "0";
  const rawMode = env.IVVO_COAUTHOR_MODE?.trim().toLowerCase();
  const mode: CoauthorMode = rawMode === "replace" ? "replace" : "append";
  return {
    name: env.IVVO_COAUTHOR_NAME,
    email: env.IVVO_COAUTHOR_EMAIL,
    mode,
    disabled,
  };
}

if (import.meta.main) {
  const [messageFile] = process.argv.slice(2);
  if (!messageFile) {
    console.error("Uso: coauthor.ts <commit-msg-file> [source]");
    process.exit(1);
  }
  const original = readFileSync(messageFile, "utf8");
  const updated = applyIvvoCoauthor(original, resolveCoauthorOptionsFromEnv());
  if (updated !== original) {
    writeFileSync(messageFile, updated, "utf8");
  }
}
