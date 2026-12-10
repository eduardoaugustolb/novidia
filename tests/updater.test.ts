import { afterEach, describe, expect, test } from "bun:test";
import { existsSync } from "node:fs";
import { mkdir, mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import {
  applyBackendUpdate,
  checkForUpdate,
  compareVersions,
  fetchLatestRelease,
  isValidReleaseTag,
  parseVersion,
} from "../backend/updater";

const tempDirs: string[] = [];

async function makeTempDir(prefix: string): Promise<string> {
  const dir = await mkdtemp(join(tmpdir(), prefix));
  tempDirs.push(dir);
  return dir;
}

afterEach(async () => {
  while (tempDirs.length > 0) {
    const dir = tempDirs.pop()!;
    await rm(dir, { recursive: true, force: true }).catch(() => {});
  }
});

describe("updater", () => {
  test("parseVersion and compareVersions handle semver and ignore pre-release", () => {
    expect(parseVersion("v0.3.1")).toEqual({ major: 0, minor: 3, patch: 1 });
    expect(parseVersion("0.3.1-beta.2")).toEqual({ major: 0, minor: 3, patch: 1 });
    expect(parseVersion("invalid")).toBeNull();

    expect(compareVersions("0.1.0", "0.2.0")).toBe(-1);
    expect(compareVersions("0.2.0", "0.2.0-rc.1")).toBe(0);
    expect(compareVersions("0.3.1", "0.3.0")).toBe(1);
  });

  test("isValidReleaseTag accepts only v0.MINOR.PATCH", () => {
    expect(isValidReleaseTag("v0.1.0")).toBe(true);
    expect(isValidReleaseTag("v0.12.34")).toBe(true);
    expect(isValidReleaseTag("v1.0.0")).toBe(false);
    expect(isValidReleaseTag("0.1.0")).toBe(false);
    expect(isValidReleaseTag("v0.1.0-beta.1")).toBe(false);
  });

  test("fetchLatestRelease honors GITHUB_TOKEN and filters invalid tags", async () => {
    let seenAuth: string | null = null;
    const validFetch = async (_input: string | URL | Request, init?: RequestInit) => {
      const headers = new Headers(init?.headers);
      seenAuth = headers.get("authorization");
      return Response.json({
        tag_name: "v0.3.1",
        html_url: "https://github.com/eduardoaugustolb/novidia/releases/tag/v0.3.1",
        body: "Release notes",
        assets: [
          {
            name: "novidia-app-x86_64.AppImage",
            browser_download_url: "https://example.com/app.AppImage",
          },
        ],
      });
    };

    const release = await fetchLatestRelease({
      fetchImpl: validFetch,
      token: "test-token",
    });
    expect(seenAuth).toBe("Bearer test-token");
    expect(release?.tag).toBe("v0.3.1");
    expect(release?.version).toBe("0.3.1");
    expect(release?.assetUrls["novidia-app-x86_64.AppImage"]).toBe("https://example.com/app.AppImage");

    const invalidTagFetch = async () =>
      Response.json({
        tag_name: "v1.0.0",
        html_url: "https://example.com",
      });
    const ignored = await fetchLatestRelease({ fetchImpl: invalidTagFetch });
    expect(ignored).toBeNull();
  });

  test("checkForUpdate caches result for 6h unless force=true", async () => {
    const novidiaHome = await makeTempDir("novidia-home-");
    let fetchCount = 0;
    const fetchImpl = async () => {
      fetchCount += 1;
      return Response.json({
        tag_name: `v0.2.${fetchCount}`,
        html_url: "https://example.com/release",
        body: "notes",
        assets: [],
      });
    };

    const first = await checkForUpdate({
      novidiaHome,
      currentVersion: "0.1.0",
      fetchImpl,
      nowMs: 1_000_000,
    });
    expect(first.updateAvailable).toBe(true);
    expect(first.latest).toBe("0.2.1");
    expect(first.cached).toBeUndefined();
    expect(fetchCount).toBe(1);

    const second = await checkForUpdate({
      novidiaHome,
      currentVersion: "0.1.0",
      fetchImpl,
      nowMs: 1_000_000 + 60_000,
    });
    expect(second.cached).toBe(true);
    expect(second.latest).toBe("0.2.1");
    expect(fetchCount).toBe(1);

    const forced = await checkForUpdate({
      novidiaHome,
      currentVersion: "0.1.0",
      fetchImpl,
      force: true,
      nowMs: 1_000_000 + 60_000,
    });
    expect(forced.cached).toBeUndefined();
    expect(forced.latest).toBe("0.2.2");
    expect(fetchCount).toBe(2);
  });

  test("applyBackendUpdate refuses to run inside a git checkout", async () => {
    const backendDir = await makeTempDir("novidia-git-");
    await mkdir(join(backendDir, ".git"), { recursive: true });

    const res = await applyBackendUpdate({
      tag: "v0.2.0",
      backendDir,
      currentVersion: "0.1.0",
    });
    expect(res.ok).toBe(false);
    expect(res.restartRequired).toBe(false);
    expect(res.error).toContain(".git");
  });

  test("applyBackendUpdate stages, preserves .playground, writes version.json, and rolls back on failure", async () => {
    const root = await makeTempDir("novidia-apply-");
    const backendDir = join(root, "backend");
    await mkdir(join(backendDir, ".playground"), { recursive: true });
    await writeFile(join(backendDir, ".playground", "state.txt"), "keep-me", "utf8");
    await writeFile(join(backendDir, "package.json"), JSON.stringify({ version: "0.1.0" }), "utf8");

    const fetchImpl = async () => new Response(new Uint8Array([1, 2, 3]), { status: 200 });

    const failingSpawn = async (cmd: string[], opts: { cwd: string }) => {
      if (cmd[0] === "tar") {
        const extractDir = cmd[4]!;
        const inner = join(extractDir, "novidia-0.2.0");
        await mkdir(join(inner, "src"), { recursive: true });
        await writeFile(join(inner, "src", "cli.ts"), "// cli", "utf8");
        await writeFile(join(inner, "package.json"), JSON.stringify({ version: "0.2.0" }), "utf8");
        return { exitCode: 0, stdout: "", stderr: "" };
      }
      if (cmd[0] === "bun" && cmd[1] === "run" && cmd[2] === "dashboard:build") {
        return { exitCode: 1, stdout: "", stderr: "build failed" };
      }
      return { exitCode: 0, stdout: "", stderr: "" };
    };

    const failed = await applyBackendUpdate({
      tag: "v0.2.0",
      backendDir,
      currentVersion: "0.1.0",
      fetchImpl,
      spawnImpl: failingSpawn,
    });
    expect(failed.ok).toBe(false);
    expect(failed.error).toContain("dashboard:build");
    expect(await readFile(join(backendDir, ".playground", "state.txt"), "utf8")).toBe("keep-me");

    const okSpawn = async (cmd: string[]) => {
      if (cmd[0] === "tar") {
        const extractDir = cmd[4]!;
        const inner = join(extractDir, "novidia-0.2.0");
        await mkdir(join(inner, "src"), { recursive: true });
        await writeFile(join(inner, "src", "cli.ts"), "// cli v0.2.0", "utf8");
        await writeFile(join(inner, "package.json"), JSON.stringify({ version: "0.2.0" }), "utf8");
      }
      return { exitCode: 0, stdout: "", stderr: "" };
    };

    const succeeded = await applyBackendUpdate({
      tag: "v0.2.0",
      backendDir,
      currentVersion: "0.1.0",
      fetchImpl,
      spawnImpl: okSpawn,
    });
    expect(succeeded).toEqual({
      ok: true,
      from: "0.1.0",
      to: "0.2.0",
      restartRequired: true,
    });
    expect(existsSync(join(backendDir, "src", "cli.ts"))).toBe(true);
    expect(await readFile(join(backendDir, ".playground", "state.txt"), "utf8")).toBe("keep-me");
    const versionJson = JSON.parse(await readFile(join(backendDir, "version.json"), "utf8"));
    expect(versionJson.version).toBe("0.2.0");
    expect(versionJson.tag).toBe("v0.2.0");
  });
});
