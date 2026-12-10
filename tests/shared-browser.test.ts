import { expect, test } from "bun:test";
import { mkdtemp, rm, stat } from "node:fs/promises";
import { join } from "node:path";
import type { BrowserContext } from "playwright";
import { identityFor } from "../backend/identity";
import {
  createSharedBrowser, ensureStorageState, launchProfile, markPartialStorageContext, saveStorageState, type Paths,
} from "../backend/playground/session";
import { closeSpares, createBrowser, warmPage } from "../backend/proxy/transports/playground";

const executablePath = process.env.CHROMIUM_PATH || Bun.which("chromium") || undefined;

function accountPaths(root: string, name: string): Paths {
  const dir = name === "default" ? root : join(root, "accounts", name);
  return {
    profile: join(dir, "nvidia-playground"),
    storageState: join(dir, "storage-state.json"),
    worker: join(dir, "worker.json"),
    request: join(dir, "reauth.request"),
    ready: join(dir, "reauth.ready"),
    done: join(dir, "reauth.done"),
  };
}

test("um único Chromium isola sessão, máscara de dispositivo e persiste storage-state.json", async () => {
  const stateRoot = await mkdtemp("/tmp/playground-shared-");
  const origin = Bun.serve({
    hostname: "127.0.0.1",
    port: 0,
    fetch(request) {
      const url = new URL(request.url);
      if (url.pathname === "/set") {
        return new Response(
          `<!doctype html><script>localStorage.setItem("account_marker", ${JSON.stringify(url.searchParams.get("v") ?? "")});</script>`,
          {
            headers: {
              "content-type": "text/html",
              "set-cookie": `session_id=${encodeURIComponent(url.searchParams.get("v") ?? "")}; Path=/`,
            },
          },
        );
      }
      return new Response("<!doctype html><canvas id=\"c\"></canvas>", { headers: { "content-type": "text/html" } });
    },
  });

  const shared = createSharedBrowser({ executablePath, headless: true });
  try {
    const pathsA = accountPaths(stateRoot, "equipe-a");
    const pathsB = accountPaths(stateRoot, "equipe-b");

    const ctxA = await shared.openContext("equipe-a", pathsA);
    const ctxB = await shared.openContext("equipe-b", pathsB);
    try {
      expect(shared.isConnected()).toBe(true);
      expect(ctxA.browser()).toBe(ctxB.browser());

      const readFingerprint = async (context: BrowserContext) => {
        const page = await context.newPage();
        try {
          await page.goto(origin.url.href, { waitUntil: "domcontentloaded" });
          return await page.evaluate(() => {
            const canvas = document.getElementById("c") as HTMLCanvasElement;
            const gl = canvas.getContext("webgl");
            const renderer = gl ? gl.getParameter(37446) : null;
            return {
              webdriver: navigator.webdriver,
              platform: navigator.platform,
              languages: navigator.languages,
              cores: navigator.hardwareConcurrency,
              timezone: Intl.DateTimeFormat().resolvedOptions().timeZone,
              renderer,
              cookie: document.cookie,
              storage: localStorage.getItem("account_marker"),
            };
          });
        } finally {
          await page.close();
        }
      };

      const fpA = await readFingerprint(ctxA);
      const fpB = await readFingerprint(ctxB);
      const idA = identityFor("equipe-a");
      const idB = identityFor("equipe-b");

      expect(fpA.webdriver).toBe(false);
      expect(fpB.webdriver).toBe(false);
      expect(fpA.timezone).toBe(idA.timezone);
      expect(fpB.timezone).toBe(idB.timezone);
      expect(fpA.languages).toEqual(idA.languages);
      expect(fpB.languages).toEqual(idB.languages);
      expect(fpA.cores).toBe(idA.hardwareConcurrency);
      expect(fpB.cores).toBe(idB.hardwareConcurrency);
      if (fpA.renderer && fpB.renderer) {
        expect(fpA.renderer).toBe(idA.webglRenderer);
        expect(fpB.renderer).toBe(idB.webglRenderer);
      }

      const pageA = await ctxA.newPage();
      await pageA.goto(new URL("/set?v=token-a", origin.url).href, { waitUntil: "domcontentloaded" });
      await pageA.close();

      const afterB = await readFingerprint(ctxB);
      expect(afterB.cookie).toBe("");
      expect(afterB.storage).toBeNull();

      expect(await saveStorageState(ctxA, pathsA.storageState)).toBe(true);
      const info = await stat(pathsA.storageState);
      expect(info.mode & 0o777).toBe(0o600);
    } finally {
      await ctxA.close().catch(() => {});
      await ctxB.close().catch(() => {});
    }

    const reopenedA = await shared.openContext("equipe-a", pathsA);
    try {
      const page = await reopenedA.newPage();
      await page.goto(origin.url.href, { waitUntil: "domcontentloaded" });
      const persisted = await page.evaluate(() => ({
        cookie: document.cookie,
        storage: localStorage.getItem("account_marker"),
      }));
      expect(persisted.cookie).toContain("session_id=token-a");
      expect(persisted.storage).toBe("token-a");
      await page.close();
    } finally {
      await reopenedA.close().catch(() => {});
    }
  } finally {
    await shared.close();
    await origin.stop(true);
    await rm(stateRoot, { recursive: true, force: true });
  }
}, 45_000);

test("migra perfil persistente legado para storage-state.json automaticamente", async () => {
  const stateRoot = await mkdtemp("/tmp/playground-migrate-");
  const origin = Bun.serve({
    hostname: "127.0.0.1",
    port: 0,
    fetch() {
      return new Response(
        '<!doctype html><script>localStorage.setItem("migrated", "yes");</script>',
        { headers: { "content-type": "text/html", "set-cookie": "legacy=1; Path=/" } },
      );
    },
  });

  const paths = accountPaths(stateRoot, "legada");
  const legacyContext = await launchProfile("legada", paths.profile, { executablePath, headless: true });
  try {
    const page = await legacyContext.newPage();
    await page.goto(origin.url.href, { waitUntil: "domcontentloaded" });
    await page.route("https://build.nvidia.com/**", route => route.fulfill({
      contentType: "text/html",
      body: '<!doctype html><script>localStorage.setItem("legacy-marker", "yes");</script>',
    }));
    await page.goto("https://build.nvidia.com/", { waitUntil: "domcontentloaded" });
    await page.evaluate(() => new Promise<void>((resolve, reject) => {
      const db = indexedDB.open("legacy-db");
      db.onsuccess = () => { db.result.close(); resolve(); };
      db.onerror = () => reject(db.error);
    }));
    await page.close();
  } finally {
    await legacyContext.close();
  }

  const shared = createSharedBrowser({ executablePath, headless: true });
  try {
    const stateFile = await ensureStorageState("legada", paths, { executablePath, headless: true });
    expect(stateFile).toBe(paths.storageState);
    expect((await stat(paths.storageState)).mode & 0o777).toBe(0o600);
    const exported = await Bun.file(paths.storageState).json();
    const nvidia = exported.origins.find((entry: { origin: string }) => entry.origin === "https://build.nvidia.com");
    expect(nvidia?.localStorage).toEqual([{ name: "legacy-marker", value: "yes" }]);
    expect(nvidia?.indexedDB).toEqual([{ name: "legacy-db", version: 1, stores: [] }]);

    const ctx = await shared.openContext("legada", paths);
    try {
      const page = await ctx.newPage();
      await page.goto(origin.url.href, { waitUntil: "domcontentloaded" });
      const data = await page.evaluate(() => ({
        cookie: document.cookie,
        storage: localStorage.getItem("migrated"),
      }));
      expect(data.cookie).toContain("legacy=1");
      expect(data.storage).toBe("yes");
      await page.close();
    } finally {
      await ctx.close();
    }
  } finally {
    await shared.close();
    await origin.stop(true);
    await rm(stateRoot, { recursive: true, force: true });
  }
}, 45_000);

test("limita o total global de abas aquecidas com PLAYGROUND_WARM_POOL", async () => {
  const prevPages = process.env.PLAYGROUND_WARM_PAGES;
  const prevPool = process.env.PLAYGROUND_WARM_POOL;
  const prevTtl = process.env.PLAYGROUND_WARM_TTL;
  process.env.PLAYGROUND_WARM_PAGES = "1";
  process.env.PLAYGROUND_WARM_POOL = "2";
  process.env.PLAYGROUND_WARM_TTL = "60000";

  const pages: { closed: boolean }[] = [];
  const makeContext = () => ({
    async newPage() {
      const page = {
        closed: false,
        async addInitScript() {},
        async goto() {},
        getByRole() { return { async waitFor() {} }; },
        async close() { page.closed = true; },
        isClosed() { return page.closed; },
      };
      pages.push(page);
      return page;
    },
  } as unknown as BrowserContext);

  const ctx1 = makeContext();
  const ctx2 = makeContext();
  const ctx3 = makeContext();
  try {
    warmPage(ctx1, "moonshotai/kimi-k3.1-pro");
    await Bun.sleep(0);
    warmPage(ctx2, "moonshotai/kimi-k3.1-pro");
    await Bun.sleep(0);
    expect(pages.map(p => p.closed)).toEqual([false, false]);

    warmPage(ctx3, "moonshotai/kimi-k3.1-pro");
    await Bun.sleep(0);
    expect(pages.map(p => p.closed)).toEqual([true, false, false]);

    closeSpares(ctx2);
    await Bun.sleep(0);
    expect(pages.map(p => p.closed)).toEqual([true, true, false]);
  } finally {
    closeSpares(ctx1);
    closeSpares(ctx2);
    closeSpares(ctx3);
    if (prevPages === undefined) delete process.env.PLAYGROUND_WARM_PAGES;
    else process.env.PLAYGROUND_WARM_PAGES = prevPages;
    if (prevPool === undefined) delete process.env.PLAYGROUND_WARM_POOL;
    else process.env.PLAYGROUND_WARM_POOL = prevPool;
    if (prevTtl === undefined) delete process.env.PLAYGROUND_WARM_TTL;
    else process.env.PLAYGROUND_WARM_TTL = prevTtl;
  }
});

test("persiste e fecha contextos ociosos após PLAYGROUND_CONTEXT_IDLE_TTL", async () => {
  const prevIdle = process.env.PLAYGROUND_CONTEXT_IDLE_TTL;
  process.env.PLAYGROUND_CONTEXT_IDLE_TTL = "40";
  let launches = 0;
  let persists = 0;
  let closes = 0;
  const browser = createBrowser({
    account: "ociosa",
    async launch() {
      launches++;
      return {
        async close() { closes++; },
      } as unknown as BrowserContext;
    },
    async persist() {
      persists++;
    },
  });

  try {
    const lease = await browser.acquire();
    expect(browser.state()).toBe("open");
    await Bun.sleep(60);
    // Enquanto o lease está ativo, não pode evictar.
    expect(browser.state()).toBe("open");
    expect(closes).toBe(0);

    lease.release();
    await Bun.sleep(80);
    expect(browser.state()).toBe("closed");
    expect(persists).toBeGreaterThanOrEqual(1);
    expect(closes).toBe(1);

    const reopened = await browser.acquire();
    expect(launches).toBe(2);
    expect(browser.state()).toBe("open");
    reopened.release();
  } finally {
    await browser.close();
    if (prevIdle === undefined) delete process.env.PLAYGROUND_CONTEXT_IDLE_TTL;
    else process.env.PLAYGROUND_CONTEXT_IDLE_TTL = prevIdle;
  }
});

test("encerra o proxy durante a persistência ociosa sem salvar um contexto fechado", async () => {
  const saving = Promise.withResolvers<void>();
  const finish = Promise.withResolvers<void>();
  let closes = 0;
  let saves = 0;
  const browser = createBrowser({
    account: "ociosa",
    async launch() {
      return { async close() { closes++; } } as unknown as BrowserContext;
    },
    async persist() {
      saving.resolve();
      await finish.promise;
      expect(closes).toBe(0);
      saves++;
    },
  }, key => key === "PLAYGROUND_CONTEXT_IDLE_TTL" ? "1" : undefined);
  await browser.get();
  await saving.promise;
  const closing = browser.close();
  finish.resolve();
  await closing;
  expect(saves).toBe(2);
  expect(closes).toBe(1);
});

test("saveStorageState em contexto parcial preserva indexedDB já salvo em disco", async () => {
  const dir = await mkdtemp("/tmp/playground-partial-state-");
  const filePath = join(dir, "storage-state.json");
  try {
    await Bun.write(filePath, JSON.stringify({
      cookies: [{ name: "old", value: "1", domain: "build.nvidia.com", path: "/", expires: -1, httpOnly: false, secure: true, sameSite: "Lax" }],
      origins: [
        {
          origin: "https://build.nvidia.com",
          localStorage: [{ name: "k", value: "old" }],
          indexedDB: [{ name: "db", version: 1, stores: [{ name: "s", keyPath: null, autoIncrement: false, indexes: [], records: [] }] }],
        },
        {
          origin: "https://login.nvgs.nvidia.com",
          localStorage: [],
          indexedDB: [{ name: "auth-db", version: 1, stores: [] }],
        },
      ],
    }));
    const ctx = {
      async storageState(options?: { indexedDB?: boolean }) {
        expect(options?.indexedDB).toBeUndefined();
        return {
          cookies: [{ name: "aws-waf-token", value: "fresh", domain: ".build.nvidia.com", path: "/", expires: -1, httpOnly: false, secure: true, sameSite: "Lax" }],
          origins: [{ origin: "https://build.nvidia.com", localStorage: [{ name: "k", value: "new" }] }],
        };
      },
    } as unknown as BrowserContext;
    markPartialStorageContext(ctx);
    expect(await saveStorageState(ctx, filePath)).toBe(true);
    const saved = await Bun.file(filePath).json();
    expect(saved.cookies.map((c: any) => c.name)).toEqual(["aws-waf-token"]);
    const build = saved.origins.find((o: any) => o.origin === "https://build.nvidia.com");
    const login = saved.origins.find((o: any) => o.origin === "https://login.nvgs.nvidia.com");
    expect(build.localStorage).toEqual([{ name: "k", value: "new" }]);
    expect(build.indexedDB).toHaveLength(1);
    expect(login.indexedDB).toHaveLength(1);
  } finally {
    await rm(dir, { recursive: true, force: true });
  }
});
