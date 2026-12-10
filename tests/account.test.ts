import { expect, test } from "bun:test";
import { mkdtemp, readFile, rm, stat } from "node:fs/promises";
import { join } from "node:path";
import { chromium } from "playwright";
import {
  accountIdentityPath, captureAccountIdentity, extractAccountIdentity, readAccountIdentity, writeAccountIdentity,
} from "../backend/playground/account";
import { attachLoginRecorder, readLoginFlow, replayLogin } from "../backend/playground/login-flow";

const executablePath = process.env.CHROMIUM_PATH || Bun.which("chromium") || undefined;
const b64 = (value: unknown) => Buffer.from(JSON.stringify(value)).toString("base64");

test("extrai o email do cookie __ngc_ui e do localStorage do Playground", () => {
  const fromCookie = extractAccountIdentity({
    cookies: [{ name: "__ngc_ui", value: b64({ name: "conta@example.com", orgName: "123" }) }] as never,
    origins: [],
  });
  expect(fromCookie).toMatchObject({ email: "conta@example.com", org: "123" });

  const fromStorage = extractAccountIdentity({
    cookies: [],
    origins: [{
      origin: "https://build.nvidia.com",
      localStorage: [{ name: "123:outra@example.com:help-center:api-key-generated", value: "true" }],
    }] as never,
  });
  expect(fromStorage).toMatchObject({ email: "outra@example.com" });

  expect(extractAccountIdentity({ cookies: [], origins: [] })).toBeNull();
});

test("persiste a identidade e deriva do storage-state quando account.json não existe", async () => {
  const dir = await mkdtemp("/tmp/playground-identity-");
  try {
    await Bun.write(join(dir, "storage-state.json"), JSON.stringify({
      cookies: [{ name: "__ngc_ui", value: b64({ name: "sessao@example.com", orgName: "org-1" }) }],
      origins: [],
    }));
    expect(await readAccountIdentity(dir)).toMatchObject({ email: "sessao@example.com", org: "org-1" });
    expect(await captureAccountIdentity(dir)).toMatchObject({ email: "sessao@example.com" });
    expect((await stat(accountIdentityPath(dir))).mode & 0o777).toBe(0o600);

    await writeAccountIdentity(dir, { email: "nova@example.com", source: "manual", updatedAt: new Date().toISOString() });
    const saved = JSON.parse(await readFile(accountIdentityPath(dir), "utf8"));
    expect(saved).toMatchObject({ version: 1, email: "nova@example.com" });
    expect(await readAccountIdentity(dir)).toMatchObject({ email: "nova@example.com", source: "manual" });
  } finally {
    await rm(dir, { recursive: true, force: true });
  }
});

test("grava as ações do login assistido e reproduz em um contexto novo", async () => {
  const dir = await mkdtemp("/tmp/playground-flow-");
  const origin = Bun.serve({
    hostname: "127.0.0.1",
    port: 0,
    fetch(request) {
      const url = new URL(request.url);
      if (url.pathname === "/entrar") {
        return new Response(`<!doctype html><form action="/painel">
          <input name="email" aria-label="Email" placeholder="voce@exemplo.com">
          <input name="password" type="password" aria-label="Senha">
          <button id="entrar" type="submit">Entrar</button>
        </form>`, { headers: { "content-type": "text/html" } });
      }
      return new Response(`<!doctype html><h1>painel ${url.searchParams.get("email") ?? ""}</h1>`, {
        headers: { "content-type": "text/html" },
      });
    },
  });
  const flowPath = join(dir, "login-flow.json");
  const browser = await chromium.launch({ executablePath, headless: true });
  try {
    const context = await browser.newContext();
    const recorder = await attachLoginRecorder(context, flowPath);
    const page = await context.newPage();
    await page.goto(origin.url + "entrar");
    await page.fill('input[name="email"]', "conta@example.com");
    await page.fill('input[name="password"]', "segredo-forte");
    await page.click("#entrar");
    await page.waitForURL(/\/painel/);
    await page.waitForTimeout(150);
    await context.close();

    const flow = await recorder.save("conta", origin.url + "entrar");
    expect(flow?.steps.some(step => step.kind === "fill" && step.value === "conta@example.com")).toBe(true);
    expect(flow?.steps.some(step => step.kind === "fill" && step.secret && step.value === "segredo-forte")).toBe(true);
    expect(flow?.steps.some(step => step.kind === "click")).toBe(true);
    expect((await stat(flowPath)).mode & 0o777).toBe(0o600);

    const reread = await readLoginFlow(flowPath);
    expect(reread?.steps.length).toBe(flow?.steps.length);

    const replayContext = await browser.newContext();
    try {
      const replayPage = await replayContext.newPage();
      await replayPage.goto(origin.url + "entrar");
      await replayLogin(replayPage, reread!);
      await replayPage.waitForURL(/\/painel/);
      expect(replayPage.url()).toContain("email=conta%40example.com");
    } finally {
      await replayContext.close();
    }
  } finally {
    await browser.close();
    await origin.stop(true);
    await rm(dir, { recursive: true, force: true });
  }
}, 45_000);
