import { existsSync } from "node:fs";
import { cp, mkdir, mkdtemp, readdir, rename, rm, writeFile } from "node:fs/promises";
import { homedir, tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";

export const DEFAULT_GITHUB_REPO = "eduardoaugustolb/novidia";
export const UPDATE_CACHE_TTL_MS = 6 * 60 * 60 * 1000;
const VALID_TAG_RE = /^v0\.\d+\.\d+$/;

export interface SemverParts {
  major: number;
  minor: number;
  patch: number;
}

export interface ReleaseInfo {
  tag: string;
  version: string;
  url: string;
  tarballUrl: string;
  assetUrls: Record<string, string>;
  notes: string;
  publishedAt: string | null;
}

export interface UpdateStatus {
  current: string;
  latest: string | null;
  updateAvailable: boolean;
  tag: string | null;
  url: string | null;
  assetUrls: Record<string, string>;
  notes: string | null;
  checkedAt: string;
  cached?: boolean;
  error?: string;
}

export interface ApplyUpdateResult {
  ok: boolean;
  from: string;
  to: string;
  restartRequired: boolean;
  error?: string;
}

export interface SpawnResult {
  exitCode: number;
  stdout: string;
  stderr: string;
}

export type FetchLike = (input: string | URL | Request, init?: RequestInit) => Promise<Response>;
export type SpawnLike = (cmd: string[], opts: { cwd: string; env?: Record<string, string | undefined> }) => Promise<SpawnResult>;

export function resolveNovidiaHome(override?: string): string {
  const custom = override?.trim() || process.env.NOVIDIA_HOME?.trim();
  if (custom) return resolve(custom);
  return join(homedir(), ".novidia");
}

export function resolveBackendDir(override?: string): string {
  const custom = override?.trim() || process.env.NOVIDIA_BACKEND_DIR?.trim();
  if (custom) return resolve(custom);
  return resolve(import.meta.dir, "..");
}

export async function readCurrentVersion(baseDir = resolve(import.meta.dir, "..")): Promise<string> {
  try {
    const pkg = await Bun.file(join(baseDir, "package.json")).json();
    if (typeof pkg?.version === "string" && pkg.version.trim()) {
      return pkg.version.trim();
    }
  } catch {
    // Fallback below.
  }
  try {
    const ver = await Bun.file(join(baseDir, "version.json")).json();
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

export function parseVersion(raw: string): SemverParts | null {
  const cleaned = raw.trim().replace(/^v/i, "").split("-")[0]?.split("+")[0] ?? "";
  const match = /^(\d+)\.(\d+)\.(\d+)$/.exec(cleaned);
  if (!match) return null;
  return {
    major: Number(match[1]),
    minor: Number(match[2]),
    patch: Number(match[3]),
  };
}

export function compareVersions(a: string, b: string): number {
  const pa = parseVersion(a);
  const pb = parseVersion(b);
  if (!pa || !pb) return 0;
  if (pa.major !== pb.major) return pa.major < pb.major ? -1 : 1;
  if (pa.minor !== pb.minor) return pa.minor < pb.minor ? -1 : 1;
  if (pa.patch !== pb.patch) return pa.patch < pb.patch ? -1 : 1;
  return 0;
}

export function isValidReleaseTag(tag: string): boolean {
  return VALID_TAG_RE.test(tag.trim());
}

export async function fetchLatestRelease(options: {
  repo?: string;
  fetchImpl?: FetchLike;
  token?: string;
  timeoutMs?: number;
} = {}): Promise<ReleaseInfo | null> {
  const repo = options.repo?.trim() || DEFAULT_GITHUB_REPO;
  const fetchImpl = options.fetchImpl ?? fetch;
  const token = options.token?.trim() || process.env.GITHUB_TOKEN?.trim();
  const timeoutMs = options.timeoutMs ?? 10_000;

  const headers: Record<string, string> = {
    Accept: "application/vnd.github+json",
    "User-Agent": "novidia-updater",
  };
  if (token) {
    headers.Authorization = `Bearer ${token}`;
  }

  const res = await fetchImpl(`https://api.github.com/repos/${repo}/releases/latest`, {
    headers,
    signal: AbortSignal.timeout(timeoutMs),
  });

  if (!res.ok) {
    throw new Error(`GitHub API returned ${res.status}`);
  }

  const data = (await res.json()) as {
    tag_name?: string;
    html_url?: string;
    body?: string;
    published_at?: string;
    assets?: Array<{ name?: string; browser_download_url?: string }>;
  };

  const tag = typeof data.tag_name === "string" ? data.tag_name.trim() : "";
  if (!isValidReleaseTag(tag)) {
    return null;
  }

  const assetUrls: Record<string, string> = {};
  if (Array.isArray(data.assets)) {
    for (const asset of data.assets) {
      if (typeof asset?.name === "string" && typeof asset?.browser_download_url === "string") {
        assetUrls[asset.name] = asset.browser_download_url;
      }
    }
  }

  return {
    tag,
    version: tag.slice(1),
    url: typeof data.html_url === "string" ? data.html_url : `https://github.com/${repo}/releases/tag/${tag}`,
    tarballUrl: `https://github.com/${repo}/archive/refs/tags/${tag}.tar.gz`,
    assetUrls,
    notes: typeof data.body === "string" ? data.body : "",
    publishedAt: typeof data.published_at === "string" ? data.published_at : null,
  };
}

export async function checkForUpdate(options: {
  repo?: string;
  force?: boolean;
  novidiaHome?: string;
  currentVersion?: string;
  fetchImpl?: FetchLike;
  token?: string;
  nowMs?: number;
} = {}): Promise<UpdateStatus> {
  const novidiaHome = resolveNovidiaHome(options.novidiaHome);
  const cachePath = join(novidiaHome, "update-state.json");
  const current = options.currentVersion?.trim() || (await readCurrentVersion());
  const nowMs = options.nowMs ?? Date.now();

  if (!options.force) {
    try {
      const cached = (await Bun.file(cachePath).json()) as UpdateStatus;
      if (cached && typeof cached.checkedAt === "string") {
        const checkedMs = Date.parse(cached.checkedAt);
        if (Number.isFinite(checkedMs) && nowMs - checkedMs < UPDATE_CACHE_TTL_MS) {
          const updateAvailable =
            typeof cached.latest === "string" ? compareVersions(current, cached.latest) < 0 : false;
          return {
            ...cached,
            current,
            updateAvailable,
            cached: true,
          };
        }
      }
    } catch {
      // Cache miss or corrupt; fetch fresh.
    }
  }

  const checkedAt = new Date(nowMs).toISOString();
  try {
    const release = await fetchLatestRelease({
      repo: options.repo,
      fetchImpl: options.fetchImpl,
      token: options.token,
    });

    const status: UpdateStatus = release
      ? {
          current,
          latest: release.version,
          updateAvailable: compareVersions(current, release.version) < 0,
          tag: release.tag,
          url: release.url,
          assetUrls: release.assetUrls,
          notes: release.notes,
          checkedAt,
        }
      : {
          current,
          latest: null,
          updateAvailable: false,
          tag: null,
          url: null,
          assetUrls: {},
          notes: null,
          checkedAt,
        };

    try {
      await mkdir(novidiaHome, { recursive: true });
      await writeFile(cachePath, JSON.stringify(status, null, 2) + "\n", "utf8");
    } catch {
      // Non-fatal if cache cannot be persisted.
    }

    return status;
  } catch (error) {
    return {
      current,
      latest: null,
      updateAvailable: false,
      tag: null,
      url: null,
      assetUrls: {},
      notes: null,
      checkedAt,
      error: error instanceof Error ? error.message : String(error),
    };
  }
}

async function defaultSpawn(
  cmd: string[],
  opts: { cwd: string; env?: Record<string, string | undefined> },
): Promise<SpawnResult> {
  const proc = Bun.spawn(cmd, {
    cwd: opts.cwd,
    env: opts.env ?? process.env,
    stdout: "pipe",
    stderr: "pipe",
  });
  const [stdout, stderr, exitCode] = await Promise.all([
    new Response(proc.stdout).text(),
    new Response(proc.stderr).text(),
    proc.exited,
  ]);
  return { exitCode, stdout, stderr };
}

function looksLikeRepoRoot(dir: string): boolean {
  return existsSync(join(dir, "backend", "cli.ts")) && existsSync(join(dir, "package.json"));
}

async function findExtractedRoot(extractDir: string): Promise<string | null> {
  // Novo layout (backend/) com fallback para o layout legado (src/).
  if (looksLikeRepoRoot(extractDir) || (existsSync(join(extractDir, "src", "cli.ts")) && existsSync(join(extractDir, "package.json")))) {
    return extractDir;
  }
  const entries = await readdir(extractDir, { withFileTypes: true });
  for (const entry of entries) {
    if (!entry.isDirectory()) continue;
    const candidate = join(extractDir, entry.name);
    if (looksLikeRepoRoot(candidate) || (existsSync(join(candidate, "src", "cli.ts")) && existsSync(join(candidate, "package.json")))) {
      return candidate;
    }
  }
  return null;
}

export async function applyBackendUpdate(options: {
  tag: string;
  repo?: string;
  backendDir?: string;
  novidiaHome?: string;
  currentVersion?: string;
  fetchImpl?: FetchLike;
  spawnImpl?: SpawnLike;
  token?: string;
}): Promise<ApplyUpdateResult> {
  const tag = options.tag.trim();
  const targetVersion = tag.startsWith("v") ? tag.slice(1) : tag;
  const backendDir = resolveBackendDir(options.backendDir);
  const from = options.currentVersion?.trim() || (await readCurrentVersion(backendDir));

  if (!isValidReleaseTag(tag)) {
    return {
      ok: false,
      from,
      to: targetVersion,
      restartRequired: false,
      error: `Tag inválida: ${tag}. Esperado formato v0.MINOR.PATCH.`,
    };
  }

  if (existsSync(join(backendDir, ".git"))) {
    return {
      ok: false,
      from,
      to: targetVersion,
      restartRequired: false,
      error: "Auto-update recusado: executando a partir de um checkout git (.git detectado).",
    };
  }

  const repo = options.repo?.trim() || DEFAULT_GITHUB_REPO;
  const fetchImpl = options.fetchImpl ?? fetch;
  const spawnImpl = options.spawnImpl ?? defaultSpawn;
  const token = options.token?.trim() || process.env.GITHUB_TOKEN?.trim();

  const parentDir = dirname(backendDir);
  await mkdir(parentDir, { recursive: true });
  const tempWorkDir = await mkdtemp(join(tmpdir(), "novidia-update-"));
  const stagingDir = `${backendDir}.staging.${Date.now()}`;
  const backupDir = `${backendDir}.backup.${Date.now()}`;

  try {
    const tarballUrl = `https://github.com/${repo}/archive/refs/tags/${tag}.tar.gz`;
    const headers: Record<string, string> = { "User-Agent": "novidia-updater" };
    if (token) headers.Authorization = `Bearer ${token}`;

    const res = await fetchImpl(tarballUrl, {
      headers,
      signal: AbortSignal.timeout(60_000),
    });
    if (!res.ok) {
      throw new Error(`Falha ao baixar tarball (${res.status}) de ${tarballUrl}`);
    }

    const tarballPath = join(tempWorkDir, `${tag}.tar.gz`);
    await writeFile(tarballPath, new Uint8Array(await res.arrayBuffer()));

    const extractDir = join(tempWorkDir, "extracted");
    await mkdir(extractDir, { recursive: true });
    const tarRes = await spawnImpl(["tar", "-xzf", tarballPath, "-C", extractDir], { cwd: tempWorkDir });
    if (tarRes.exitCode !== 0) {
      throw new Error(`Falha ao extrair tarball: ${tarRes.stderr || tarRes.stdout}`);
    }

    const extractedRoot = await findExtractedRoot(extractDir);
    if (!extractedRoot) {
      throw new Error("Tarball inválido: src/cli.ts ou package.json ausente.");
    }

    await cp(extractedRoot, stagingDir, { recursive: true });

    let installRes = await spawnImpl(["bun", "install", "--frozen-lockfile"], { cwd: stagingDir });
    if (installRes.exitCode !== 0) {
      installRes = await spawnImpl(["bun", "install"], { cwd: stagingDir });
      if (installRes.exitCode !== 0) {
        throw new Error(`Falha no bun install: ${installRes.stderr || installRes.stdout}`);
      }
    }

    const buildRes = await spawnImpl(["bun", "run", "dashboard:build"], { cwd: stagingDir });
    if (buildRes.exitCode !== 0) {
      throw new Error(`Falha no dashboard:build: ${buildRes.stderr || buildRes.stdout}`);
    }

    const playgroundDir = join(backendDir, ".playground");
    if (existsSync(playgroundDir)) {
      await cp(playgroundDir, join(stagingDir, ".playground"), { recursive: true });
    }

    await writeFile(
      join(stagingDir, "version.json"),
      JSON.stringify({ version: targetVersion, tag, updatedAt: new Date().toISOString() }, null, 2) + "\n",
      "utf8",
    );

    const hadBackendDir = existsSync(backendDir);
    if (hadBackendDir) {
      await rename(backendDir, backupDir);
    }

    try {
      await rename(stagingDir, backendDir);
    } catch (swapError) {
      if (hadBackendDir && existsSync(backupDir) && !existsSync(backendDir)) {
        await rename(backupDir, backendDir).catch(() => {});
      }
      throw swapError;
    }

    if (hadBackendDir && existsSync(backupDir)) {
      await rm(backupDir, { recursive: true, force: true }).catch(() => {});
    }

    return {
      ok: true,
      from,
      to: targetVersion,
      restartRequired: true,
    };
  } catch (error) {
    await rm(stagingDir, { recursive: true, force: true }).catch(() => {});
    return {
      ok: false,
      from,
      to: targetVersion,
      restartRequired: false,
      error: error instanceof Error ? error.message : String(error),
    };
  } finally {
    await rm(tempWorkDir, { recursive: true, force: true }).catch(() => {});
  }
}
