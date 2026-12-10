import { expect, test } from "bun:test";
import { mkdir, mkdtemp, rm, stat, symlink, unlink, writeFile } from "node:fs/promises";
import { join, resolve } from "node:path";
import { chromium } from "playwright";
import { adapters, ask, playgroundSignedIn } from "../backend/cli";
import { openDashboardState } from "../backend/dashboard-state";
import { GenerationNotStartedError, submitPrompt } from "../backend/playground/page";
import { playgroundStateDir } from "../backend/proxy/config";

const repoRoot = resolve(import.meta.dir, "..");
const cliPath = join(repoRoot, "backend", "cli.ts");

test("logout só remove o perfil selecionado e recusa um perfil ativo", async () => {
  const state = await mkdtemp("/tmp/playground-logout-");
  const primary = join(state, "nvidia-playground");
  const secondaryRoot = join(state, "accounts", "secundaria");
  const secondary = join(secondaryRoot, "nvidia-playground");
  const secondaryState = join(secondaryRoot, "storage-state.json");
  const lock = join(secondary, "SingletonLock");
  const logout = (...args: string[]) => Bun.spawnSync(
    [process.execPath, cliPath, "logout", ...args],
    { env: { ...process.env, PLAYGROUND_STATE_DIR: state } },
  );
  try {
    await mkdir(primary, { recursive: true });
    await mkdir(secondary, { recursive: true });
    await writeFile(secondaryState, '{"cookies":[],"origins":[]}');
    expect(logout().exitCode).toBe(1);
    await symlink("localhost-" + process.pid, lock);
    expect(logout("--account", "secundaria").exitCode).toBe(1);
    await unlink(lock);
    expect(logout("--account", "secundaria").exitCode).toBe(0);
    expect(await stat(secondary).catch(() => null)).toBeNull();
    expect(await stat(secondaryState).catch(() => null)).toBeNull();
    expect((await stat(primary)).isDirectory()).toBe(true);
  } finally {
    await rm(state, { recursive: true, force: true });
  }
}, 30_000);

test("mostra ajuda geral e por comando sem abrir o Chromium", () => {
  const run = (...args: string[]) => Bun.spawnSync([process.execPath, cliPath, ...args]);
  for (const args of [[], ["--help"], ["help", "login"], ["login", "--help"], ["help", "restart"], ["restart", "--help"]]) {
    const result = run(...args);
    expect(result.exitCode).toBe(0);
    expect(result.stdout.toString()).toContain("Uso");
  }
  const missing = run("login", "--account");
  expect(missing.exitCode).toBe(1);
  expect(missing.stderr.toString()).toContain("Informe o nome após --account");
}, 30_000);

test("serve não expõe mais opções do Lightpanda", () => {
  const run = (...args: string[]) => Bun.spawnSync([process.execPath, cliPath, "serve", ...args]);
  const help = run("--help");
  expect(help.exitCode).toBe(0);
  expect(help.stdout.toString()).not.toContain("Lightpanda");
  expect(help.stdout.toString()).not.toContain("--chromium");
}, 30_000);

test("ask informa as contas salvas quando default não tem sessão", async () => {
  const state = await mkdtemp("/tmp/playground-ask-");
  try {
    await mkdir(join(state, "accounts", "equipe", "nvidia-playground"), { recursive: true });
    const result = Bun.spawnSync([process.execPath, cliPath, "ask", "teste"], {
      env: { ...process.env, PLAYGROUND_STATE_DIR: state },
    });
    expect(result.exitCode).toBe(1);
    expect(result.stdout.toString()).toBe("");
    expect(result.stderr.toString()).toContain("Navegador: Chromium sem janela");
    expect(result.stderr.toString()).toContain("Conta: default");
    expect(result.stderr.toString()).toContain('A conta "default" não tem sessão local.');
    expect(result.stderr.toString()).toContain("uma conta salva (equipe)");
  } finally {
    await rm(state, { recursive: true, force: true });
  }
}, 30_000);

test("registra o adapter do GLM-5.3-Flash", () => {
  expect(adapters["z-ai/glm-5.3-flash"].page)
    .toBe("https://build.nvidia.com/z-ai/glm-5-3-flash/playground");
});

test("ask carrega a máscara de dispositivo do dashboard em um novo processo", async () => {
  const state = await mkdtemp("/tmp/playground-config-");
  try {
    const dashboard = openDashboardState(join(state, "dashboard.sqlite"));
    dashboard.saveSettings({ deviceMask: false });
    dashboard.close();
    const run = (...args: string[]) => Bun.spawnSync([process.execPath, cliPath, "ask", ...args, "teste"], {
      env: { ...process.env, PLAYGROUND_STATE_DIR: state },
    }).stderr.toString();
    const output = run();
    expect(output).toContain("Navegador: Chromium sem janela");
    expect(output).toContain("Máscara de dispositivo: Desativada");
  } finally {
    await rm(state, { recursive: true, force: true });
  }
}, 30_000);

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

test("distingue timeout sem POST de timeout com geração em andamento", async () => {
  const browser = await chromium.launch({ executablePath: process.env.CHROMIUM_PATH || Bun.which("chromium") || undefined });
  try {
    const page = await browser.newPage();
    const url = "https://buildapi.ngc.nvidia.com/v2/predict/example";
    await page.route(url, () => {}); // Mantém o POST pendente.
    await page.setContent(`
      <textarea aria-label="chat prompt"></textarea>
      <button aria-label="Send">Send</button>
      <button aria-controls="tools-side-panel">Tools</button>
    `);
    await expect(ask(page, "teste", false, false, false, undefined, 15_000))
      .rejects.toBeInstanceOf(GenerationNotStartedError);
    await page.getByRole("button", { name: "Send" }).evaluate((button, target) => {
      button.addEventListener("click", () => { void fetch(target, { method: "POST" }).catch(() => {}); });
    }, url);
    await expect(ask(page, "teste", false, false, false, undefined, 15_000))
      .rejects.toThrow("Falha ao aguardar a requisição de geração");
  } finally {
    await browser.close();
  }
}, 45_000);

test("reenvia o evento de input quando o campo já existia antes da hidratação", async () => {
  const browser = await chromium.launch({ executablePath: process.env.CHROMIUM_PATH || Bun.which("chromium") || undefined });
  try {
    const page = await browser.newPage();
    await page.setContent(`
      <textarea aria-label="chat prompt"></textarea>
      <button disabled>Send</button>
      <output></output>
      <script>
        const field = document.querySelector("textarea");
        const send = document.querySelector("button");
        field.addEventListener("input", () => {
          setTimeout(() => {
            field.oninput = () => { send.disabled = !field.value.trim(); };
            const tools = document.createElement("button");
            tools.setAttribute("aria-controls", "tools-side-panel");
            document.body.append(tools);
          }, 50);
        }, { once: true });
        send.onclick = () => { document.querySelector("output").textContent = field.value; };
      </script>`);
    await submitPrompt(page, "primeira linha\r\nsegunda linha", false, false);
    expect(await page.locator("output").textContent()).toBe("primeira linha\nsegunda linha");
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

test("playgroundStateDir resolve .playground na raiz do repositório por padrão", () => {
  const previous = process.env.PLAYGROUND_STATE_DIR;
  delete process.env.PLAYGROUND_STATE_DIR;
  try {
    expect(playgroundStateDir()).toBe(join(repoRoot, ".playground"));
  } finally {
    if (previous === undefined) delete process.env.PLAYGROUND_STATE_DIR;
    else process.env.PLAYGROUND_STATE_DIR = previous;
  }
});
