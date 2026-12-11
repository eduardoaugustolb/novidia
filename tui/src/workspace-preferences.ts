import { randomUUID } from "node:crypto";
import { mkdir, readFile, rename, rm, writeFile } from "node:fs/promises";
import { dirname, join, resolve } from "node:path";
import { resolveNovidiaHome } from "./backend-client";

export interface WorkspacePreferences {
  model?: string;
  planMode?: boolean;
  goal?: string;
}

function preferencesPath(workspace: string): string {
  const key = Bun.hash(resolve(workspace)).toString(16);
  return join(resolveNovidiaHome(), "cli", "workspaces", `${key}.json`);
}

export async function readWorkspacePreferences(workspace: string): Promise<WorkspacePreferences> {
  try {
    const saved = JSON.parse(await readFile(preferencesPath(workspace), "utf8"));
    return {
      model: typeof saved?.model === "string" ? saved.model : undefined,
      planMode: typeof saved?.planMode === "boolean" ? saved.planMode : undefined,
      goal: typeof saved?.goal === "string" && saved.goal.trim() ? saved.goal : undefined,
    };
  } catch {
    return {};
  }
}

export async function writeWorkspacePreferences(workspace: string, preferences: WorkspacePreferences): Promise<void> {
  const path = preferencesPath(workspace);
  const temp = `${path}.${randomUUID()}.tmp`;
  await mkdir(dirname(path), { recursive: true, mode: 0o700 });
  try {
    await writeFile(temp, JSON.stringify(preferences), { mode: 0o600, flag: "wx" });
    await rename(temp, path);
  } finally {
    await rm(temp, { force: true });
  }
}
