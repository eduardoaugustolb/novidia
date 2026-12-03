import { mkdir, readdir, readFile, readlink, rename, rm, rmdir, stat, writeFile } from "node:fs/promises";
import { homedir } from "node:os";
import { join } from "node:path";
import { createInterface } from "node:readline/promises";
import { chromium, type BrowserContext, type Page, type Request } from "playwright";

export type Adapter = {
  /** Página do Playground que resolve o captcha e monta a requisição. */
  page: string;
};

/**
 * Registro único de modelos. Cada entrada reusa o mesmo fluxo do proxy:
 * mesma página, mesmo TAP de captura, mesmo SSE e mesmas retentativas.
 */
export const adapters = {
  "moonshotai/kimi-k3.1-pro": { page: "https://build.nvidia.com/moonshotai/kimi-k3_1-pro/playground" },
  "minimaxai/minimax-m3.1-flash": { page: "https://build.nvidia.com/minimaxai/minimax-m3.1-flash/playground" },
  "z-ai/glm-5.3-flash": { page: "https://build.nvidia.com/z-ai/glm-5-3-flash/playground" },
} satisfies Record<string, Adapter>;
export type Model = keyof typeof adapters;
export const defaultModel: Model = "moonshotai/kimi-k3.1-pro";
export const predictionPattern = /^https:\/\/buildapi\.ngc\.nvidia\.com\/v2\/predict\//;

export function selectModel(value: unknown = defaultModel): Model {
  if (typeof value === "string" && Object.hasOwn(adapters, value)) return value as Model;
  throw new Error("Modelo inválido. Escolha " + Object.keys(adapters).join(" ou ") + ".");
}

type LaunchOptions = Parameters<typeof chromium.launchPersistentContext>[1];

type Paths = {
  profile: string;
  worker: string;
  request: string;
  ready: string;
  done: string;
};

const sleep = (ms: number) => new Promise<void>(resolve => { setTimeout(resolve, ms); });

const message = (error: unknown) => (error instanceof Error ? error.message : String(error));

async function exists(path: string) {
  try {
    await stat(path);
    return true;
  } catch {
    return false;
  }
}

async function waitForFile(path: string, timeoutMs: number) {
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    if (await exists(path)) return;
    await sleep(500);
  }
  throw new Error(`Tempo esgotado aguardando ${path}`);
}

async function runningWorkerPid(workerFile: string) {
  try {
    const { pid } = JSON.parse(await readFile(workerFile, "utf8"));
    if (typeof pid !== "number") return null;
    process.kill(pid, 0);
    if (process.platform === "linux") {
      const cmdline = await readFile(`/proc/${pid}/cmdline`, "utf8");
      if (!cmdline.includes("cli.ts")) return null;
    }
    return pid;
  } catch {
    return null;
  }
}

/** PID do Chromium que segura o perfil, lido do SingletonLock. */
async function profileOwner(profile: string) {
  try {
    const target = await readlink(join(profile, "SingletonLock"));
    const pid = Number(target.split("-").pop());
    if (!Number.isInteger(pid) || pid <= 0) return null;
    try {
      process.kill(pid, 0);
    } catch {
      return null;
    }
    return pid;
  } catch {
    return null;
  }
}

async function waitProfileFree(profile: string, timeoutMs: number, signal?: AbortSignal) {
  const deadline = Date.now() + timeoutMs;
  let announced = false;
  while (Date.now() < deadline) {
    signal?.throwIfAborted();
    if (await profileOwner(profile) === null) return;
    if (!announced) {
      announced = true;
      console.error("Playground: perfil do Chromium em uso; aguardando liberar...");
    }
    await sleep(500);
  }
  const owner = await profileOwner(profile);
  throw new Error(`O perfil do Chromium continua em uso (pid ${owner ?? "desconhecido"}).`);
}

const commandHelp = {
  login: "login [--account NOME] [--model ID]\n  Abre o Chromium para autenticar ou renovar uma conta. Sem --account, usa default.",
  logout: "logout --account NOME\n  Apaga o perfil local do Chromium, incluindo cookies e dados de login. Use --account default para sair da conta principal.",
  rename: "rename NOME_ATUAL NOVO_NOME\n  Renomeia um perfil local. Pare o proxy antes de usar este comando.",
  serve: "serve [--all-accounts | --account NOME ...] [--nvidia-api] [--glm-min-output-tokens N]\n  Inicia o proxy em http://127.0.0.1:8788.\n  --all-accounts carrega todos os perfis locais. Repita --account para selecionar perfis.\n  --nvidia-api adiciona as chaves exportadas como NVIDIA_API_KEY, NVIDIA_API_KEY_2 e seguintes.\n  --glm-min-output-tokens altera o mínimo de saída do GLM-5.3-Flash (padrão: 16384).\n  Sem seleção de contas, usa PLAYGROUND_ACCOUNTS ou o perfil default.",
  models: "models\n  Lista os IDs aceitos por --model. Consulte /v1/models no proxy para os limites.",
  ask: 'ask [--account NOME] [--model ID] [--headed] [--tools] "pergunta"\n  Envia uma pergunta pelo perfil escolhido. --headed mostra o navegador; --tools ativa as ferramentas da página.',
  worker: "worker [--model ID] [--headed]\n  Inicia o worker de destilação. --headed mostra o navegador.",
};

function showHelp(command?: string) {
  const usage = "bun run playground";
  if (command && Object.hasOwn(commandHelp, command)) {
    console.log("Uso\n  " + usage + " " + commandHelp[command as keyof typeof commandHelp]);
    return;
  }
  console.log(`NVIDIA Playground Proxy

Uso
  ${usage} <comando> [opções]
  ${usage} <comando> --help

Comandos
  login    Autentica uma conta no Chromium
  logout   Apaga a sessão local de uma conta
  rename   Renomeia um perfil local
  serve    Inicia o proxy local
  models   Lista os IDs disponíveis
  ask      Envia uma pergunta pelo Chromium
  worker   Inicia o worker de destilação

Primeiro uso
  ${usage} login
  ${usage} serve

Várias contas
  ${usage} login --account equipe-b
  ${usage} serve --all-accounts
  ${usage} serve --account default --account equipe-b

Endereços padrão
  API OpenAI          http://127.0.0.1:8788/v1
  Dashboard           http://127.0.0.1:8788/
  API Anthropic       http://127.0.0.1:8788
  Catálogo Kimi Code  http://127.0.0.1:8788/api.json
`);
}

async function main() {
  const [command, ...args] = Bun.argv.slice(2);
  if (!command || ["--help", "-h", "help"].includes(command)) {
    showHelp(command === "help" ? args[0] : undefined);
    return;
  }
  const helpHint = "Consulte bun run playground " + (Object.hasOwn(commandHelp, command) ? command + " " : "") + "--help.";
  if (!Object.hasOwn(commandHelp, command)) throw new Error("Comando desconhecido: " + command + "\n" + helpHint);
  if (["--help", "-h"].includes(args[0])) {
    showHelp(command);
    return;
  }
  let headed = command === "login";
  let tools = false;
  let model = defaultModel;
  let account = "default";
  let allAccounts = false;
  let nvidiaApi = false;
  let glmMinOutputTokens: number | undefined;
  const selectedAccounts: string[] = [];
  if (command === "models" && args.length === 0) {
    console.log(Object.keys(adapters).join("\n"));
    return;
  }
  while (args[0]?.startsWith("--")) {
    const flag = args.shift();
    if (flag === "--") break;
    if (flag === "--help") { showHelp(command); return; }
    if (flag === "--model" && ["ask", "login", "worker"].includes(command)) {
      if (!args[0] || args[0].startsWith("-")) throw new Error("Informe o ID após --model.\n" + helpHint);
      model = selectModel(args.shift());
    } else if (flag === "--account" && ["login", "logout", "ask", "serve"].includes(command)) {
      if (!args[0] || args[0].startsWith("-")) throw new Error("Informe o nome após --account.\n" + helpHint);
      const name = args.shift()!;
      if (command === "serve" || command === "logout") selectedAccounts.push(name);
      else account = name;
    }
    else if (flag === "--all-accounts" && command === "serve") allAccounts = true;
    else if (flag === "--nvidia-api" && command === "serve") nvidiaApi = true;
    else if (flag === "--glm-min-output-tokens" && command === "serve") {
      const value = args.shift();
      glmMinOutputTokens = Number(value);
      if (!value || !/^\d+$/.test(value) || !Number.isSafeInteger(glmMinOutputTokens) || glmMinOutputTokens <= 0) {
        throw new Error("Informe um inteiro positivo após --glm-min-output-tokens.\n" + helpHint);
      }
    }
    else if (flag === "--headed" && (command === "ask" || command === "worker")) headed = true;
    else if (flag === "--tools" && command === "ask") tools = true;
    else throw new Error("Opção inválida para " + command + ": " + flag + "\n" + helpHint);
  }
  const prompt = args.join(" ").trim();
  if (!(command === "rename" ? args.length === 2 : command === "ask" ? prompt : ["login", "logout", "worker", "serve"].includes(command) && !prompt)) {
    throw new Error((command === "ask" ? "Informe a pergunta após ask." : "Argumentos extras para " + command + ".") + "\n" + helpHint);
  }
  const root = join(process.env.XDG_STATE_HOME || join(homedir(), ".local", "state"), "distill-llm");
  const validAccount = /^[a-z0-9][a-z0-9_-]{0,63}$/;
  const stateFor = (name: string) => {
    if (!validAccount.test(name)) throw new Error("Nome de conta inválido: " + name);
    return name === "default" ? root : join(root, "accounts", name);
  };
  const profileFor = (name: string) => join(stateFor(name), "nvidia-playground");
  const accountPaths = (name: string): Paths => {
    const state = stateFor(name);
    return {
      profile: profileFor(name), worker: join(state, "worker.json"), request: join(state, "reauth.request"),
      ready: join(state, "reauth.ready"), done: join(state, "reauth.done"),
    };
  };
  const localAccounts = async () => {
    const entries = await readdir(join(root, "accounts"), { withFileTypes: true }).catch(error => {
      if (error.code === "ENOENT") return [];
      throw error;
    });
    const names = ["default", ...entries.filter(entry => entry.isDirectory() && validAccount.test(entry.name))
      .map(entry => entry.name).sort()];
    const found = await Promise.all([...new Set(names)].map(async name => ({
      name, exists: await stat(profileFor(name)).then(info => info.isDirectory(), error => {
        if (error.code === "ENOENT" || error.code === "ENOTDIR") return false;
        throw error;
      }),
    })));
    return found.filter(entry => entry.exists).map(entry => entry.name);
  };
  const renameProfile = async (from: string, to: string) => {
    const source = accountPaths(from);
    const target = profileFor(to);
    if (!await exists(source.profile)) throw new Error("Perfil não encontrado: " + from);
    if (await profileOwner(source.profile) !== null || await runningWorkerPid(source.worker) !== null) {
      throw new Error("O perfil " + from + " está em uso.");
    }
    await mkdir(stateFor(to), { recursive: true, mode: 0o700 });
    // Reserva o destino sem sobrescrever outro perfil, mesmo se ele estiver vazio.
    try { await mkdir(target, { mode: 0o700 }); }
    catch (error) {
      if ((error as NodeJS.ErrnoException).code === "EEXIST") throw new Error("Já existe um perfil chamado " + to + ".");
      throw error;
    }
    try { await rename(source.profile, target); }
    catch (error) {
      await rmdir(target).catch(() => {});
      throw error;
    }
  };
  if (command === "rename") {
    const [from, to] = args;
    await renameProfile(from, to);
    const { openDashboardState } = await import("./dashboard-state");
    const state = openDashboardState(join(root, "dashboard.sqlite"));
    try { state.rename(from, to); } finally { state.close(); }
    console.log("Perfil renomeado para " + to + ".");
    return;
  }
  if (command === "logout") {
    if (selectedAccounts.length !== 1) throw new Error("Informe uma conta com --account.\n" + helpHint);
    const name = selectedAccounts[0];
    const directory = join(stateFor(name), "nvidia-playground");
    if (!await exists(directory)) {
      console.log("Perfil local não encontrado para " + name + ".");
      return;
    }
    if (await profileOwner(directory) !== null) {
      throw new Error("O perfil " + name + " está em uso. Pare o proxy ou feche o Chromium e tente novamente.");
    }
    await rm(directory, { recursive: true });
    const database = join(root, "dashboard.sqlite");
    if (await exists(database)) {
      const { openDashboardState } = await import("./dashboard-state");
      const state = openDashboardState(database);
      try { state.remove(name); } finally { state.close(); }
    }
    console.log("Sessão local removida para " + name + ".");
    return;
  }
  const paths = accountPaths(account);
  const profile = paths.profile;
  const options: LaunchOptions = {
    executablePath: process.env.CHROMIUM_PATH || Bun.which("chromium") || undefined,
    headless: !headed,
  };

  if (command === "serve") {
    const { serveProxy, loadNvidiaApiSources } = await import("./http");
    if (allAccounts && selectedAccounts.length) {
      throw new Error("Use --all-accounts ou --account, uma opção por vez.\n" + helpHint);
    }
    let names = selectedAccounts.length
      ? selectedAccounts
      : (process.env.PLAYGROUND_ACCOUNTS ?? "default").split(",").map(name => name.trim());
    if (allAccounts) names = await localAccounts();
    const profiles = [...new Set(names)].map(account => ({
      account, directory: join(stateFor(account), "nvidia-playground"),
    }));
    const found = [];
    for (const profile of profiles) {
      const directory = await stat(profile.directory).catch(error => {
        if (error.code === "ENOENT" || error.code === "ENOTDIR") return undefined;
        throw error;
      });
      if (directory?.isDirectory()) found.push(profile);
      else if (!allAccounts && (selectedAccounts.length || process.env.PLAYGROUND_ACCOUNTS)) {
        throw new Error("Perfil não encontrado. Execute bun playground login --account " + profile.account + ".");
      }
    }
    const build = Bun.spawn([process.execPath, "run", "dashboard:build"], { cwd: import.meta.dir, stdout: "inherit", stderr: "inherit" });
    if (await build.exited !== 0) throw new Error("Falha ao preparar o dashboard.");
    const apiSources = nvidiaApi ? await loadNvidiaApiSources() : [];
    if (nvidiaApi && !apiSources.length) {
      const hint = "Nenhuma chave da API da NVIDIA pôde ser carregada. Confira NVIDIA_API_KEY e NVIDIA_API_KEY_2 no Fish.";
      if (!found.length) throw new Error(hint);
      console.error(hint + " Iniciando com os perfis do Playground.");
    }
    if (apiSources.length) console.error("API NVIDIA: " + apiSources.map(source => source.account).join(", "));
    await mkdir(root, { recursive: true, mode: 0o700 });
    const { openDashboardState } = await import("./dashboard-state");
    const dashboardState = openDashboardState(join(root, "dashboard.sqlite"));
    const source = (id: string) => ({
      account: id,
      async launch(signal?: AbortSignal) {
        const directory = profileFor(id);
        await waitProfileFree(directory, 120_000, signal);
        signal?.throwIfAborted();
        return chromium.launchPersistentContext(directory, options);
      },
    });
    await serveProxy([...found.map(({ account }) => source(account)), ...apiSources], {
      directory: join(import.meta.dir, "dashboard", "dist"),
      state: dashboardState, list: localAccounts, source,
      async perform(action, id, name, signal, context) {
        const paths = accountPaths(id);
        if (action === "rename") {
          await renameProfile(id, name);
        } else if (action === "remove") {
          if (await profileOwner(paths.profile) !== null || await runningWorkerPid(paths.worker) !== null) {
            throw new Error("Feche o Chromium ou pare o worker antes de remover este perfil.");
          }
          await rm(paths.profile, { recursive: true, force: true });
        } else if (action === "add") {
          const existing = await exists(paths.profile);
          await mkdir(paths.profile, { recursive: true, mode: 0o700 });
          try {
            await runLogin(paths, { ...options, headless: false }, model, signal);
          } catch (error) {
            if (!existing && await profileOwner(paths.profile) === null) {
              await rm(paths.profile, { recursive: true, force: true });
            }
            throw error;
          }
        } else {
          if (!await exists(paths.profile)) throw new Error("Perfil não encontrado.");
          const browser = context ?? await source(id).launch(signal);
          let page: Page | undefined;
          try {
            page = await browser.newPage();
            await page.goto(adapters[model].page, { waitUntil: "domcontentloaded", timeout: 30_000 });
            try {
              await page.locator('header button[aria-label="Profile"]:visible').first()
                .waitFor({ state: "visible", timeout: 10_000 });
              return { authenticated: await playgroundSignedIn(page) };
            } catch (error) {
              if ((error as Error).name !== "TimeoutError") throw error;
              if (await page.locator("header").getByRole("button", { name: "Login", exact: true }).first().isVisible()) {
                return { authenticated: false };
              }
              throw new Error("O Playground não mostrou o estado da sessão. Tente novamente.");
            }
          } finally {
            if (context) await page?.close().catch(() => {});
            else await browser.close().catch(() => {});
          }
        }
        return {};
      },
    }, { glmMinOutputTokens });
    return;
  }

  await mkdir(profile, { recursive: true, mode: 0o700 });
  if (command === "worker") {
    await runWorker(paths, options, model);
    return;
  }
  if (command === "login") {
    await runLogin(paths, options, model);
    return;
  }

  const owner = await profileOwner(profile);
  if (owner !== null) {
    throw new Error(`O perfil do Chromium está em uso (pid ${owner}). Pare a destilação ou use ./reauth para reautenticar com ela rodando.`);
  }
  const context = await chromium.launchPersistentContext(profile, options);
  try {
    const page = context.pages()[0] ?? await context.newPage();
    await page.goto(adapters[model].page, { waitUntil: "domcontentloaded", timeout: 30_000 });
    console.log(await ask(page, prompt, headed, tools, false, model));
  } finally {
    await context.close().catch(() => {});
  }
}

let lastDiagnostic = 0;

/** Salva uma captura e a URL quando uma amostra falha (no máximo uma por minuto). */
async function diagnose(page: Page, id: string, paths: Paths) {
  const now = Date.now();
  if (now - lastDiagnostic < 60_000) return;
  lastDiagnostic = now;
  const dir = join(paths.profile, "..", "diagnostics");
  await mkdir(dir, { recursive: true, mode: 0o700 });
  const stamp = new Date().toISOString().replace(/[:.]/g, "-");
  const base = join(dir, `${stamp}-${id}`);
  const url = page.url();
  const title = await page.title().catch(() => "");
  await writeFile(`${base}.json`, JSON.stringify({ id, url, title }, null, 2)).catch(() => {});
  await page.screenshot({ path: `${base}.png` }).catch(() => {});
  console.error(`Playground ${id}: diagnóstico salvo em ${base}.png (${url})`);
}

export async function playgroundSignedIn(page: Page) {
  if (new URL(page.url()).origin !== "https://build.nvidia.com") return false;
  // shortcut: usa o botão autenticado da NVIDIA, revise o seletor se o cabeçalho mudar.
  return page.locator('header button[aria-label="Profile"]:visible').first().isVisible().catch(() => false);
}

async function runLogin(paths: Paths, options: LaunchOptions, model: Model, signal?: AbortSignal) {
  const workerPid = await runningWorkerPid(paths.worker);
  if (workerPid !== null) {
    await rm(paths.ready, { force: true });
    await rm(paths.done, { force: true });
    await writeFile(paths.request, String(process.pid));
    console.error("Playground: destilação ativa — aguardando ela liberar o perfil...");
    try {
      await waitForFile(paths.ready, 180_000);
    } catch (error) {
      await rm(paths.request, { force: true }).catch(() => {});
      throw new Error(`A destilação não liberou o perfil a tempo. ${message(error)}`);
    }
  } else {
    await rm(paths.worker, { force: true }).catch(() => {});
    await rm(paths.request, { force: true }).catch(() => {});
    await rm(paths.ready, { force: true }).catch(() => {});
    await rm(paths.done, { force: true }).catch(() => {});
    const owner = await profileOwner(paths.profile);
    if (owner !== null) {
      throw new Error(
        `O perfil do Chromium está em uso (pid ${owner}) e não há worker de reautenticação ativo. ` +
        "Se a destilação está rodando, reinicie o serviço uma vez (./restart) para carregar o worker novo e tente ./reauth de novo.",
      );
    }
  }

  await waitProfileFree(paths.profile, 120_000, signal);
  const context = await chromium.launchPersistentContext(paths.profile, options);
  const cancel = () => { void context.close().catch(() => {}); };
  signal?.addEventListener("abort", cancel, { once: true });
  let completed = false;
  try {
    signal?.throwIfAborted();
    const page = context.pages()[0] ?? await context.newPage();
    await page.goto(adapters[model].page, { waitUntil: "domcontentloaded", timeout: 30_000 });
    console.error("No Chromium, clique em Login e volte ao Playground. A janela fecha quando a sessão for reconhecida.");
    const stop = new AbortController();
    const closed = context.waitForEvent("close", { timeout: 0 }).then(() => false);
    const checkSession = async () => {
      let confirmed: Page | undefined;
      while (!stop.signal.aborted) {
        let signedIn: Page | undefined;
        for (const candidate of context.pages()) {
          if (await playgroundSignedIn(candidate)) {
            signedIn = candidate;
            break;
          }
        }
        if (signedIn && signedIn === confirmed) return true;
        confirmed = signedIn;
        await sleep(750);
      }
      return false;
    };
    try {
      completed = await Promise.race([checkSession(), closed]);
    } finally {
      stop.abort();
    }
    if (!completed) throw new Error("O Chromium foi fechado antes de o Playground confirmar o login.");
    console.error("Sessão reconhecida. Fechando o Chromium.");
  } finally {
    signal?.removeEventListener("abort", cancel);
    await context.close().catch(() => {});
    if (workerPid !== null) {
      await rm(paths.ready, { force: true }).catch(() => {});
      await writeFile(paths.done, String(process.pid)).catch(() => {});
      console.error("Playground: a destilação vai reabrir o perfil agora.");
    }
  }
}

async function runWorker(paths: Paths, options: LaunchOptions, defaultWorkerModel: Model) {
  let context: BrowserContext | undefined;
  let gate: Promise<void> = Promise.resolve();
  let releaseGate: (() => void) | null = null;
  let reauthing = false;
  let launching = false;
  const jobs = new Set<Promise<void>>();

  const launch = async () => {
    await waitProfileFree(paths.profile, 120_000);
    const active = await chromium.launchPersistentContext(paths.profile, options);
    active.on("close", () => {
      if (!reauthing) context = undefined;
    });
    context = active;
    await writeFile(paths.worker, JSON.stringify({ pid: process.pid, startedAt: new Date().toISOString() }));
  };

  const launchWithRetry = async () => {
    let lastError: unknown;
    for (let attempt = 1; attempt <= 10; attempt++) {
      try {
        await launch();
        return;
      } catch (error) {
        lastError = error;
        console.error(`Playground: falha ao abrir o navegador (${attempt}/10): ${message(error)}`);
        await sleep(2_000);
      }
    }
    throw lastError;
  };

  const ensureBrowser = async () => {
    if (context || launching || reauthing) return;
    launching = true;
    try {
      await launchWithRetry();
      console.error("Playground: navegador reaberto automaticamente.");
    } catch (error) {
      console.error(`Playground: não foi possível reabrir o navegador: ${message(error)}`);
    } finally {
      launching = false;
    }
  };

  const reauthenticate = async () => {
    // Nunca dispute o perfil com uma abertura de navegador em andamento.
    while (launching) await sleep(200);
    if (reauthing) return;
    reauthing = true;
    console.error("Playground: reautenticação solicitada — drenando requisições em voo...");
    gate = new Promise<void>(resolve => { releaseGate = resolve; });
    await Promise.race([Promise.allSettled([...jobs]), sleep(20_000)]);
    await context?.close().catch(() => {});
    context = undefined;
    await rm(paths.request, { force: true });
    await writeFile(paths.ready, String(process.pid));
    console.error("Playground: perfil liberado. Conclua o login no Chromium.");
    try {
      await waitForFile(paths.done, 30 * 60_000);
      await rm(paths.done, { force: true });
      console.error("Playground: login concluído — recarregando a sessão com os dados novos...");
      await launchWithRetry();
      console.error("Playground: sessão recarregada; retomando a destilação.");
    } finally {
      await rm(paths.ready, { force: true }).catch(() => {});
      releaseGate?.();
      releaseGate = null;
      reauthing = false;
    }
  };

  await rm(paths.done, { force: true }).catch(() => {});
  await rm(paths.ready, { force: true }).catch(() => {});

  await launchWithRetry();

  const watcher = setInterval(() => {
    if (reauthing) return;
    exists(paths.request)
      .then(found => {
        if (found) {
          void reauthenticate().catch(error => console.error(`Playground: reautenticação falhou: ${message(error)}`));
          return;
        }
        void ensureBrowser();
      })
      .catch(() => {});
  }, 1_000);

  try {
    const input = createInterface({ input: process.stdin });
    for await (const line of input) {
      if (jobs.size >= 2) await Promise.race(jobs);
      const { id, prompt, tools, model } = JSON.parse(line);
      const job = (async () => {
        await gate;
        const active = context;
        if (!active) throw new Error("Navegador indisponível durante a reautenticação.");
        const page = await active.newPage();
        try {
          const selected = selectModel(model ?? defaultWorkerModel);
          const answer = await ask(page, prompt, false, tools === true, true, selected,
            selected === "minimaxai/minimax-m3.1-flash" ? 180_000 : undefined);
          console.log(JSON.stringify({ id, answer }));
        } catch (error) {
          await diagnose(page, id, paths).catch(() => {});
          throw error;
        } finally {
          await page.close().catch(() => {});
        }
      })().catch(error => {
        const reason = message(error).match(/HTTP \d{3}|CAPTCHA exigido|Aviso de uso pendente|aviso de privacidade|Falha ao [^.]+|Resposta de geração incompleta/)?.[0];
        console.error(`Playground ${id}: ${reason ?? "falha no navegador ou resposta incompleta"}`);
        console.log(JSON.stringify({ id }));
      });
      jobs.add(job);
      void job.then(() => jobs.delete(job));
    }
    await Promise.all(jobs);
  } finally {
    clearInterval(watcher);
    await rm(paths.worker, { force: true }).catch(() => {});
    await context?.close().catch(() => {});
  }
}

function generationEvents(body: string, streaming: boolean) {
  const payloads = streaming
    ? body.split(/\r?\n/).filter(line => line.startsWith("data:")).map(line => line.slice(5).trim())
    : [body];
  return payloads.filter(data => data && data !== "[DONE]").map(data => JSON.parse(data));
}

/**
 * Os avisos do Playground aparecem por modelo, não por sessão. Sem isto, o
 * primeiro acesso a um modelo novo quebra a geração em vez de seguir viagem.
 */
export async function acceptConsent(page: Page, timeout = 20_000) {
  const deadline = Date.now() + timeout;
  const acknowledge = page.locator("dialog[open] button").filter({ hasText: /^Acknowledge & Continue$/ }).first();
  const privacy = page.locator("#onetrust-banner-sdk, #onetrust-pc-sdk").filter({ visible: true });
  const accept = page.locator("#onetrust-accept-btn-handler").first();
  while (Date.now() < deadline) {
    let acted = false;
    if (await acknowledge.isVisible().catch(() => false)) {
      if (await acknowledge.click({ timeout: 5_000 }).then(() => true).catch(() => false)) acted = true;
    }
    if (await privacy.count().catch(() => 0)) {
      if (await accept.isVisible().catch(() => false)) {
        if (await accept.click({ timeout: 5_000 }).then(() => true).catch(() => false)) acted = true;
      }
    }
    if (!acted) return;
    await sleep(300);
  }
}

export async function submitPrompt(page: Page, prompt: string, headed: boolean, tools: boolean, setStage: (stage: string) => void = () => {}) {
  const consent = page.locator("dialog[open] button").filter({ hasText: /^Acknowledge & Continue$/ });
  const privacy = page.locator("#onetrust-banner-sdk, #onetrust-pc-sdk").filter({ visible: true });
  // O textarea é renderizado no servidor. O painel Tools só existe após a hidratação.
  const toolsButton = page.locator('button[aria-controls="tools-side-panel"]');
  await toolsButton.waitFor({ state: "attached", timeout: 30_000 });
  if (headed) {
    console.error("O CLI vai preencher e enviar o prompt. Conclua qualquer aviso ou verificação na janela.");
    await consent.first().waitFor({ state: "hidden", timeout: 60_000 });
    await privacy.first().waitFor({ state: "hidden", timeout: 60_000 });
  } else {
    await acceptConsent(page, 20_000);
    if (await consent.first().isVisible().catch(() => false)) {
      throw new Error("Aviso de uso pendente (Acknowledge & Continue).");
    }
    if (await privacy.count().catch(() => 0)) {
      throw new Error("O aviso de privacidade está aberto. Escolha sua preferência na janela.");
    }
  }

  if (tools) {
    setStage("ativar as ferramentas");
    const panel = page.locator("#tools-side-panel");
    const toggle = panel.getByRole("switch", { name: /Activate All Tools|tools enabled/i });
    for (let attempt = 0; ; attempt++) {
      await toolsButton.click({ timeout: 10_000 });
      try {
        await toggle.check({ timeout: 5_000 });
        break;
      } catch (error) {
        // As opções do modelo podem substituir o painel durante a inicialização.
        if (attempt > 0 || await panel.isVisible()) throw error;
      }
    }
    await panel.getByRole("button", { name: "Close Side Panel" }).click({ timeout: 10_000 });
    await panel.waitFor({ state: "hidden", timeout: 10_000 });
  }

  setStage("preencher o campo do chat");
  const textbox = page.getByRole("textbox", { name: "chat prompt", exact: true });
  const send = page.getByRole("button", { name: "Send", exact: true });
  const text = prompt.replace(/\r\n?/g, "\n");
  await textbox.fill(text, { timeout: 10_000 });
  if (await textbox.inputValue() !== text) {
    throw new Error("O campo do chat não reteve o prompt completo.");
  }
  setStage("clicar em Send");
  await send.click({ timeout: 10_000 });
  setStage("aguardar a requisição de geração");
}

export async function ask(
  page: Page, prompt: string, headed: boolean, tools: boolean, navigate = true, model: Model = defaultModel,
  timeout = headed ? 300_000 : tools ? 180_000 : 90_000,
) {
  if (navigate) await page.goto(adapters[model].page, { waitUntil: "domcontentloaded", timeout: 30_000 });
  const hint = "Para interagir com a página, use bun run playground ask --headed com o mesmo prompt.";
  const matches = (request: Request) => predictionPattern.test(request.url()) && request.method() === "POST";
  let stage = "preparar o chat";
  const isFinal = async (request: Request) => {
    if (!matches(request)) return false;
    const response = await request.response();
    if (!response?.ok()) return true;
    const streaming = response.headers()["content-type"]?.includes("text/event-stream") ?? false;
    const events = generationEvents(await response.text(), streaming);
    if (events.some(event => event.error)) return true;
    if (!events.some(event => event.choices?.[0]?.finish_reason === "tool_calls")) return true;
    stage = "aguardar a resposta após a chamada de ferramenta";
    return false;
  };
  let response;
  try {
    const [completed] = await Promise.all([
      Promise.race([
        page.waitForEvent("requestfinished", { predicate: isFinal, timeout }),
        page.waitForEvent("requestfailed", { predicate: matches, timeout }).then(request => {
          throw new Error(`Requisição interrompida pelo navegador (${request.failure()?.errorText}).`);
        }),
      ]),
      submitPrompt(page, prompt, headed, tools, value => { stage = value; }).catch(error => {
        if (!headed || page.isClosed() || stage !== "clicar em Send") throw error;
        console.error("O prompt foi preenchido. Se necessário, feche os avisos e clique em Send na janela.");
      }),
    ]);
    response = await completed.response();
  } catch (error) {
    if (headed && page.isClosed()) {
      throw new Error("A janela fechou antes de o CLI receber a resposta. Na próxima execução, deixe a janela aberta até a resposta aparecer no terminal.");
    }
    const detail = error instanceof Error ? error.message.split("\n")[0] : String(error);
    throw new Error(`Falha ao ${stage}. ${detail} ${hint}`);
  }

  if (!response?.ok()) {
    const status = response?.status() ?? "indisponível";
    const problem = await response?.json().catch(() => null);
    const captcha = problem?.detail === "Captcha required" ? " CAPTCHA exigido." : "";
    throw new Error(`A NVIDIA recusou a requisição (HTTP ${status}).${captcha} ${hint}`);
  }
  const body = await response.text();
  if (!response.headers()["content-type"]?.includes("text/event-stream")) {
    if (!navigate) return body;
    const result = JSON.parse(body);
    const choice = result.choices?.[0];
    if (choice?.finish_reason !== "stop" || typeof choice.message?.content !== "string") {
      throw new Error("Resposta de geração incompleta.");
    }
    return choice.message.content;
  }
  let answer = "";
  let finishReason;
  for (const event of generationEvents(body, true)) {
    if (event.error) throw new Error("A NVIDIA retornou um erro durante a geração.");
    finishReason = event.choices?.[0]?.finish_reason ?? finishReason;
    answer += event.choices?.[0]?.delta?.content ?? "";
  }
  if (!answer || (navigate && finishReason !== "stop")) throw new Error("Resposta de geração incompleta.");
  return answer;
}

if (import.meta.main) main().catch(error => {
  console.error(error instanceof Error ? error.message : error);
  process.exitCode = 1;
});
