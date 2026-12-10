import { existsSync } from "node:fs";
import { cp, mkdir, mkdtemp, readdir, rename, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";

export const DEFAULT_GITHUB_REPO = "eduardoaugustolb/novidia";
const VALID_TAG_RE = /^v0\.\d+\.\d+$/;

export type FetchLike = (input: string | URL | Request, init?: RequestInit) => Promise<Response>;
export type SpawnLike = (
  cmd: string[],
  opts: { cwd: string },
) => Promise<{ exitCode: number; stdout: string; stderr: string }>;

export interface CliUpdateStatus {
  current: string;
  latest: string | null;
  updateAvailable: boolean;
  tag: string | null;
  url: string | null;
  error?: string;
}

export interface CliApplyResult {
  ok: boolean;
  from: string;
  to: string;
  error?: string;
}

export function resolveCliDir(override?: string): string {
  const custom = override?.trim() || process.env.NOVIDIA_CLI_DIR?.trim();
  if (custom) return resolve(custom);
  return resolve(import.meta.dir, "..");
}

function parseVersion(raw: string): [number, number, number] | null {
  const cleaned = raw.trim().replace(/^v/i, "").split("-")[0]?.split("+")[0] ?? "";
  const match = /^(\d+)\.(\d+)\.(\d+)$/.exec(cleaned);
  if (!match) return null;
  return [Number(match[1]), Number(match[2]), Number(match[3])];
}

export function compareVersions(a: string, b: string): number {
  const pa = parseVersion(a);
  const pb = parseVersion(b);
  if (!pa || !pb) return 0;
  for (let i = 0; i < 3; i++) {
    if (pa[i]! !== pb[i]!) return pa[i]! < pb[i]! ? -1 : 1;
  }
  return 0;
}

export async function checkCliUpdate(options: {
  repo?: string;
  currentVersion: string;
  fetchImpl?: FetchLike;
  token?: string;
}): Promise<CliUpdateStatus> {
  const repo = options.repo?.trim() || DEFAULT_GITHUB_REPO;
  const fetchImpl = options.fetchImpl ?? fetch;
  const token = options.token?.trim() || process.env.GITHUB_TOKEN?.trim();
  const headers: Record<string, string> = {
    Accept: "application/vnd.github+json",
    "User-Agent": "novidia-cli-updater",
  };
  if (token) headers.Authorization = `Bearer ${token}`;

  try {
    const res = await fetchImpl(`https://api.github.com/repos/${repo}/releases/latest`, {
      headers,
      signal: AbortSignal.timeout(10_000),
    });
    if (!res.ok) {
      throw new Error(`GitHub API returned ${res.status}`);
    }
    const data = (await res.json()) as { tag_name?: string; html_url?: string };
    const tag = typeof data.tag_name === "string" ? data.tag_name.trim() : "";
    if (!VALID_TAG_RE.test(tag)) {
      return {
        current: options.currentVersion,
        latest: null,
        updateAvailable: false,
        tag: null,
        url: null,
      };
    }
    const latest = tag.slice(1);
    return {
      current: options.currentVersion,
      latest,
      updateAvailable: compareVersions(options.currentVersion, latest) < 0,
      tag,
      url: typeof data.html_url === "string" ? data.html_url : `https://github.com/${repo}/releases/tag/${tag}`,
    };
  } catch (error) {
    return {
      current: options.currentVersion,
      latest: null,
      updateAvailable: false,
      tag: null,
      url: null,
      error: error instanceof Error ? error.message : String(error),
    };
  }
}

async function defaultSpawn(cmd: string[], opts: { cwd: string }) {
  const proc = Bun.spawn(cmd, { cwd: opts.cwd, stdout: "pipe", stderr: "pipe" });
  const [stdout, stderr, exitCode] = await Promise.all([
    new Response(proc.stdout).text(),
    new Response(proc.stderr).text(),
    proc.exited,
  ]);
  return { exitCode, stdout, stderr };
}

async function findExtractedCliSrc(extractDir: string): Promise<string | null> {
  // Novo layout (cli/src/) com fallback para o layout legado (cli/src com index.ts na raiz do repo antigo).
  if (existsSync(join(extractDir, "cli", "src", "index.ts"))) {
    return join(extractDir, "cli", "src");
  }
  const entries = await readdir(extractDir, { withFileTypes: true });
  for (const entry of entries) {
    if (!entry.isDirectory()) continue;
    const candidate = join(extractDir, entry.name, "cli", "src");
    if (existsSync(join(candidate, "index.ts"))) {
      return candidate;
    }
  }
  return null;
}

export async function applyCliUpdate(options: {
  tag: string;
  repo?: string;
  cliDir?: string;
  currentVersion: string;
  fetchImpl?: FetchLike;
  spawnImpl?: SpawnLike;
  token?: string;
}): Promise<CliApplyResult> {
  const tag = options.tag.trim();
  const to = tag.startsWith("v") ? tag.slice(1) : tag;
  const cliDir = resolveCliDir(options.cliDir);

  if (!VALID_TAG_RE.test(tag)) {
    return { ok: false, from: options.currentVersion, to, error: `Invalid tag: ${tag}` };
  }

  if (existsSync(join(cliDir, ".git")) || existsSync(join(dirname(cliDir), ".git"))) {
    return {
      ok: false,
      from: options.currentVersion,
      to,
      error: "Refusing to self-update CLI inside a git checkout.",
    };
  }

  const repo = options.repo?.trim() || DEFAULT_GITHUB_REPO;
  const fetchImpl = options.fetchImpl ?? fetch;
  const spawnImpl = options.spawnImpl ?? defaultSpawn;
  const token = options.token?.trim() || process.env.GITHUB_TOKEN?.trim();

  const tempWorkDir = await mkdtemp(join(tmpdir(), "novidia-cli-update-"));
  const srcDir = join(cliDir, "src");
  const stagingSrc = `${srcDir}.staging.${Date.now()}`;
  const backupSrc = `${srcDir}.backup.${Date.now()}`;

  try {
    const headers: Record<string, string> = { "User-Agent": "novidia-cli-updater" };
    if (token) headers.Authorization = `Bearer ${token}`;
    const res = await fetchImpl(`https://github.com/${repo}/archive/refs/tags/${tag}.tar.gz`, {
      headers,
      signal: AbortSignal.timeout(60_000),
    });
    if (!res.ok) {
      throw new Error(`Failed to download tarball (${res.status})`);
    }

    const tarballPath = join(tempWorkDir, `${tag}.tar.gz`);
    await writeFile(tarballPath, new Uint8Array(await res.arrayBuffer()));

    const extractDir = join(tempWorkDir, "extracted");
    await mkdir(extractDir, { recursive: true });
    const tarRes = await spawnImpl(["tar", "-xzf", tarballPath, "-C", extractDir], { cwd: tempWorkDir });
    if (tarRes.exitCode !== 0) {
      throw new Error(`Failed to extract tarball: ${tarRes.stderr || tarRes.stdout}`);
    }

    const extractedCliSrc = await findExtractedCliSrc(extractDir);
    if (!extractedCliSrc) {
      throw new Error("Invalid archive: cli/src/index.ts not found.");
    }

    await mkdir(cliDir, { recursive: true });
    await cp(extractedCliSrc, stagingSrc, { recursive: true });
    const engraving = resolve(extractedCliSrc, "../../brand/engraving.png");
    if (existsSync(engraving)) {
      const brandDir = join(stagingSrc, "brand");
      await mkdir(brandDir, { recursive: true });
      await cp(engraving, join(brandDir, "engraving.png"));
    }

    const hadSrc = existsSync(srcDir);
    if (hadSrc) {
      await rename(srcDir, backupSrc);
    }
    try {
      await rename(stagingSrc, srcDir);
    } catch (err) {
      if (hadSrc && existsSync(backupSrc) && !existsSync(srcDir)) {
        await rename(backupSrc, srcDir).catch(() => {});
      }
      throw err;
    }
    if (hadSrc && existsSync(backupSrc)) {
      await rm(backupSrc, { recursive: true, force: true }).catch(() => {});
    }

    await writeFile(
      join(cliDir, "version.json"),
      JSON.stringify({ version: to, tag, updatedAt: new Date().toISOString() }, null, 2) + "\n",
      "utf8",
    );

    return { ok: true, from: options.currentVersion, to };
  } catch (error) {
    await rm(stagingSrc, { recursive: true, force: true }).catch(() => {});
    return {
      ok: false,
      from: options.currentVersion,
      to,
      error: error instanceof Error ? error.message : String(error),
    };
  } finally {
    await rm(tempWorkDir, { recursive: true, force: true }).catch(() => {});
  }
}

export async function fetchBackendUpdateStatus(options: {
  backendUrl: string;
  force?: boolean;
  fetchImpl?: FetchLike;
}): Promise<{ updateAvailable: boolean; current?: string; latest?: string | null; tag?: string | null; error?: string } | null> {
  const fetchImpl = options.fetchImpl ?? fetch;
  try {
    const clean = options.backendUrl.replace(/\/+$/, "");
    const suffix = options.force ? "?force=1" : "";
    const res = await fetchImpl(`${clean}/api/update/status${suffix}`, {
      signal: AbortSignal.timeout(3_000),
    });
    if (!res.ok) return null;
    return (await res.json()) as {
      updateAvailable: boolean;
      current?: string;
      latest?: string | null;
      tag?: string | null;
      error?: string;
    };
  } catch {
    return null;
  }
}

export async function applyBackendUpdateViaApi(options: {
  backendUrl: string;
  tag?: string;
  fetchImpl?: FetchLike;
}): Promise<{ ok: boolean; from?: string; to?: string; restartRequired?: boolean; error?: string }> {
  const fetchImpl = options.fetchImpl ?? fetch;
  try {
    const clean = options.backendUrl.replace(/\/+$/, "");
    const res = await fetchImpl(`${clean}/api/update/apply`, {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify(options.tag ? { tag: options.tag } : {}),
      signal: AbortSignal.timeout(120_000),
    });
    const data = (await res.json()) as {
      ok?: boolean;
      from?: string;
      to?: string;
      restartRequired?: boolean;
      error?: string;
    };
    return {
      ok: Boolean(data.ok),
      from: data.from,
      to: data.to,
      restartRequired: data.restartRequired,
      error: data.error,
    };
  } catch (error) {
    return {
      ok: false,
      error: error instanceof Error ? error.message : String(error),
    };
  }
}
