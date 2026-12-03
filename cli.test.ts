import { expect, test } from "bun:test";
import { mkdir, mkdtemp, rm, stat, symlink, unlink } from "node:fs/promises";
import { join } from "node:path";
import { chromium } from "playwright";
import { adapters, ask, playgroundSignedIn } from "./cli";

test("logout só remove o perfil selecionado e recusa um perfil ativo", async () => {
  const state = await mkdtemp("/tmp/playground-logout-");
  const primary = join(state, "distill-llm", "nvidia-playground");
  const secondary = join(state, "distill-llm", "accounts", "secundaria", "nvidia-playground");
  const lock = join(secondary, "SingletonLock");
  const logout = (...args: string[]) => Bun.spawnSync(
    [process.execPath, join(import.meta.dir, "cli.ts"), "logout", ...args],
    { env: { ...process.env, XDG_STATE_HOME: state } },
  );
  try {
    await mkdir(primary, { recursive: true });
    await mkdir(secondary, { recursive: true });
    expect(logout().exitCode).toBe(1);
    await symlink("localhost-" + process.pid, lock);
    expect(logout("--account", "secundaria").exitCode).toBe(1);
    await unlink(lock);
    expect(logout("--account", "secundaria").exitCode).toBe(0);
    expect(await stat(secondary).catch(() => null)).toBeNull();
    expect((await stat(primary)).isDirectory()).toBe(true);
  } finally {
    await rm(state, { recursive: true, force: true });
  }
});

test("mostra ajuda geral e por comando sem abrir o Chromium", () => {
  const run = (...args: string[]) => Bun.spawnSync([process.execPath, import.meta.dir + "/cli.ts", ...args]);
  for (const args of [[], ["--help"], ["help", "login"], ["login", "--help"]]) {
    const result = run(...args);
    expect(result.exitCode).toBe(0);
    expect(result.stdout.toString()).toContain("Uso");
  }
  const missing = run("login", "--account");
  expect(missing.exitCode).toBe(1);
  expect(missing.stderr.toString()).toContain("Informe o nome após --account");
});

test("registra o adapter do GLM-5.3-Flash", () => {
  expect(adapters["z-ai/glm-5.3-flash"].page)
    .toBe("https://build.nvidia.com/z-ai/glm-5-3-flash/playground");
});

test("reconhece o menu autenticado apenas no Playground", async () => {
  const browser = await chromium.launch({ executablePath: process.env.CHROMIUM_PATH || Bun.which("chromium") || undefined });
  try {
    const page = await browser.newPage();
    const url = adapters["z-ai/glm-5.3-flash"].page;
    await page.route(url, route => route.fulfill({
      contentType: "text/html", body: "<header><button>Login</button></header>",
    }));
    await page.goto(url);
    expect(await playgroundSignedIn(page)).toBe(false);
    await page.setContent('<header><button aria-label="Profile">A</button></header>');
    expect(await playgroundSignedIn(page)).toBe(true);
    await page.goto("about:blank");
    await page.setContent('<header><button aria-label="Profile">A</button></header>');
    expect(await playgroundSignedIn(page)).toBe(false);
  } finally {
    await browser.close();
  }
});

test("waits for the composer, enables tools and returns the final generation", async () => {
  const browser = await chromium.launch({ executablePath: process.env.CHROMIUM_PATH || Bun.which("chromium") || undefined });
  try {
    const page = await browser.newPage();
    const url = "https://buildapi.ngc.nvidia.com/v2/predict/example";
    const submitted: { prompt: string; tools: boolean }[] = [];
    await page.route(url, async route => {
      submitted.push(route.request().postDataJSON());
      const choice = submitted.length === 1
        ? { finish_reason: "tool_calls", delta: {} }
        : { finish_reason: "stop", delta: { content: "Azul" } };
      await route.fulfill({
        contentType: "text/event-stream",
        body: 'data: ' + JSON.stringify({ choices: [choice] }) + '\n\ndata: [DONE]\n\n',
      });
    });
    await page.setContent(`
      <textarea aria-label="chat prompt"></textarea>
      <button aria-label="Send" disabled>Send</button>
      <dialog id="tools-side-panel">
        <label><input type="checkbox" role="switch">Activate All Tools</label>
        <form method="dialog"><button>Close Side Panel</button></form>
      </dialog>
      <script>
        const field = document.querySelector("textarea");
        const send = document.querySelector("button");
        const panel = document.querySelector("dialog");
        setTimeout(() => {
          field.oninput = () => { send.disabled = !field.value.trim(); };
          const tools = document.createElement("button");
          tools.setAttribute("aria-controls", panel.id);
          tools.textContent = "Tools";
          tools.onclick = () => panel.showModal();
          document.body.append(tools);
        }, 200);
        send.onclick = async () => {
          const payload = { prompt: field.value, tools: panel.querySelector("input").checked };
          const submit = () => fetch(${JSON.stringify(url)}, {
            method: "POST", body: JSON.stringify(payload),
          });
          await (await submit()).text();
          await submit();
        };
      </script>`);
    expect(await ask(page, "Qual é a cor?\nResponda em português.", false, true, false)).toBe("Azul");
    expect(submitted).toEqual(Array(2).fill({ prompt: "Qual é a cor?\nResponda em português.", tools: true }));
  } finally {
    await browser.close();
  }
}, 15_000);
