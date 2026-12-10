import { mkdir, readdir, readFile, rename, rm, rmdir, stat, writeFile } from "node:fs/promises";
import { join, resolve } from "node:path";
import type { BrowserContext, Page } from "playwright";
import { adapters, defaultModel, selectModel, type Model } from "./models";
import { hasConfiguredProxy, maskEnabled } from "./identity";
import { ask, playgroundSignedIn } from "./playground/page";
import { accountIdentityPath, accountLoginFlowPath, captureAccountIdentity, readAccountIdentity } from "./playground/account";
import { playgroundStateDir, printConfiguration, type Configuration } from "./proxy/config";
import {
  createSharedBrowser, existsDir, existsFile, profileOwner, runLogin, runWorker, runningWorkerPid,
  saveStorageState, type LaunchOptions, type Paths,
} from "./playground/session";

export { adapters, defaultModel, selectModel, type Adapter, type Model } from "./models";
export { acceptConsent, ask, playgroundSignedIn, predictionPattern, submitPrompt } from "./playground/page";

const repoRoot = resolve(import.meta.dir, "..");

import { applyBackendUpdate, checkForUpdate } from "./updater";

const commandHelp = {
  login: "login [--account NOME] [--model ID] [--record]\n  Abre o Chromium para autenticar ou renovar uma conta. Sem --account, usa default.\n  O primeiro login é assistido e gravado; os próximos são reproduzidos sozinhos.\n  --record ignora o fluxo gravado e grava um novo.",
  logout: "logout --account NOME\n  Apaga o perfil local do Chromium, incluindo cookies e dados de login. Use --account default para sair da conta principal.",
  rename: "rename NOME_ATUAL NOVO_NOME\n  Renomeia um perfil local. Pare o proxy antes de usar este comando.",
  serve: "serve [--all-accounts | --account NOME ...] [--nvidia-api] [--glm-min-output-tokens N]\n  Inicia o proxy em http://127.0.0.1:8788.\n  --all-accounts carrega todos os perfis locais. Repita --account para selecionar perfis.\n  --nvidia-api adiciona as chaves exportadas como NVIDIA_API_KEY, NVIDIA_API_KEY_2 e seguintes.\n  PLAYGROUND_KEYS_FILE aponta um arquivo NOME=valor, lido no boot e pelo botão Sincronizar do painel.\n  --glm-min-output-tokens altera o mínimo de saída do GLM-5.3-Flash (padrão: 16384).\n  Sem seleção de contas, usa PLAYGROUND_ACCOUNTS ou o perfil default.",
  restart: "restart [--dashboard-only]\n  Reinicia o proxy sem derrubar requisições em andamento (drena as ativas, segura novas requisições na fila e sobe o núcleo novo).\n  --dashboard-only recompila e recarrega apenas o dashboard imediatamente, sem aguardar nem interromper agentes.",
  models: "models\n  Lista os IDs aceitos por --model. Consulte /v1/models no proxy para os limites.",
  ask: 'ask [--account NOME] [--model ID] [--headed] [--tools] "pergunta"\n  Envia uma pergunta pelo perfil escolhido. --headed mostra o navegador; --tools ativa as ferramentas da página.',
  worker: "worker [--model ID] [--headed]\n  Inicia o worker de destilação. --headed mostra o navegador.",
  update: "update [--check] [--tag vX.Y.Z] [--force]\n  Verifica ou aplica atualizações do backend a partir das releases do GitHub.\n  --check apenas verifica sem aplicar. --tag força uma tag específica. --force ignora o cache.",
};

function showHelp(command?: string) {
  printConfiguration("ajuda", command && Object.hasOwn(commandHelp, command) ? [["Comando", command]] : []);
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
  restart  Reinicia o proxy ou só o dashboard sem quebrar agentes
  models   Lista os IDs disponíveis
  ask      Envia uma pergunta pelo Playground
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
  if (command === "update") {
    let checkOnly = false;
    let force = false;
    let requestedTag: string | undefined;
    for (let i = 0; i < args.length; i++) {
      const flag = args[i];
      if (flag === "--check") checkOnly = true;
      else if (flag === "--force") force = true;
      else if (flag === "--tag") {
        const next = args[++i];
        if (!next) throw new Error("Informe a tag após --tag.\n" + helpHint);
        requestedTag = next;
      } else if (flag.startsWith("--tag=")) {
        requestedTag = flag.slice("--tag=".length);
      } else {
        throw new Error(`Opção desconhecida para update: ${flag}\n${helpHint}`);
      }
    }

    const status = await checkForUpdate({ force });
    if (status.error && !requestedTag) {
      console.error(`Falha ao verificar atualizações: ${status.error}`);
      process.exitCode = 1;
      return;
    }

    if (checkOnly) {
      if (status.updateAvailable && status.tag) {
        console.log(`Nova versão disponível: ${status.tag} (atual: v${status.current}).`);
        if (status.url) console.log(`Release: ${status.url}`);
      } else {
        console.log(`Novidia backend já está atualizado (v${status.current}).`);
      }
      return;
    }

    const targetTag = requestedTag ?? status.tag;
    if (!targetTag || (!requestedTag && !status.updateAvailable)) {
      console.log(`Novidia backend já está atualizado (v${status.current}).`);
      return;
    }

    console.log(`Aplicando atualização do backend para ${targetTag}...`);
    const result = await applyBackendUpdate({ tag: targetTag });
    if (!result.ok) {
      console.error(`Falha ao atualizar: ${result.error ?? "erro desconhecido"}`);
      process.exitCode = 1;
      return;
    }
    console.log(`Atualizado de v${result.from} para v${result.to}.`);
    if (result.restartRequired) {
      console.log("Reinicie o proxy para carregar a nova versão (ex.: bun run novidia restart).");
    }
    return;
  }
  let headed = command === "login";
  let tools = false;
  let recordLogin = false;
  let model = defaultModel;
  let account = "default";
  let allAccounts = false;
  let nvidiaApi = false;
  let coreMode = false;
  let dashboardOnly = false;
  let glmMinOutputTokens: number | undefined;
  const selectedAccounts: string[] = [];
  if (command === "models" && args.length === 0) {
    printConfiguration("models", [["Modelo padrão", defaultModel]]);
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
    else if (flag === "--core" && command === "serve") coreMode = true;
    else if (flag === "--dashboard-only" && command === "restart") dashboardOnly = true;
    else if (flag === "--glm-min-output-tokens" && command === "serve") {
      const value = args.shift();
      glmMinOutputTokens = Number(value);
      if (!value || !/^\d+$/.test(value) || !Number.isSafeInteger(glmMinOutputTokens) || glmMinOutputTokens <= 0) {
        throw new Error("Informe um inteiro positivo após --glm-min-output-tokens.\n" + helpHint);
      }
    }
    else if (flag === "--headed" && (command === "ask" || command === "worker")) headed = true;
    else if (flag === "--record" && command === "login") recordLogin = true;
    else if (flag === "--tools" && command === "ask") tools = true;
    else throw new Error("Opção inválida para " + command + ": " + flag + "\n" + helpHint);
  }
  const prompt = args.join(" ").trim();
  if (!(command === "rename" ? args.length === 2 : command === "ask" ? prompt : ["login", "logout", "worker", "serve", "restart"].includes(command) && !prompt)) {
    throw new Error((command === "ask" ? "Informe a pergunta após ask." : "Argumentos extras para " + command + ".") + "\n" + helpHint);
  }
  const root = playgroundStateDir();
  const validAccount = /^[a-z0-9][a-z0-9_-]{0,63}$/;
  const stateFor = (name: string) => {
    if (!validAccount.test(name)) throw new Error("Nome de conta inválido: " + name);
    return name === "default" ? root : join(root, "accounts", name);
  };
  const profileFor = (name: string) => join(stateFor(name), "nvidia-playground");
  const storageStateFor = (name: string) => join(stateFor(name), "storage-state.json");
  const accountPaths = (name: string): Paths => {
    const state = stateFor(name);
    return {
      profile: profileFor(name), storageState: storageStateFor(name), worker: join(state, "worker.json"),
      request: join(state, "reauth.request"), ready: join(state, "reauth.ready"), done: join(state, "reauth.done"),
    };
  };
  const hasLocalAccount = async (name: string) =>
    await existsFile(storageStateFor(name)) || await existsDir(profileFor(name));
  const localAccounts = async () => {
    const entries = await readdir(join(root, "accounts"), { withFileTypes: true }).catch(error => {
      if (error.code === "ENOENT") return [];
      throw error;
    });
    const names = ["default", ...entries.filter(entry => entry.isDirectory() && validAccount.test(entry.name))
      .map(entry => entry.name).sort()];
    const found = await Promise.all([...new Set(names)].map(async name => ({
      name, exists: await hasLocalAccount(name),
    })));
    return found.filter(entry => entry.exists).map(entry => entry.name);
  };
  const renameProfile = async (from: string, to: string) => {
    const source = accountPaths(from);
    const target = accountPaths(to);
    if (!await hasLocalAccount(from)) throw new Error("Perfil não encontrado: " + from);
    if (await profileOwner(source.profile) !== null || await runningWorkerPid(source.worker) !== null) {
      throw new Error("O perfil " + from + " está em uso.");
    }
    if (await hasLocalAccount(to)) throw new Error("Já existe um perfil chamado " + to + ".");
    await mkdir(stateFor(to), { recursive: true, mode: 0o700 });
    let movedProfile = false;
    if (await existsDir(source.profile)) {
      // Reserva o destino sem sobrescrever outro perfil, mesmo se ele estiver vazio.
      try { await mkdir(target.profile, { mode: 0o700 }); }
      catch (error) {
        if ((error as NodeJS.ErrnoException).code === "EEXIST") throw new Error("Já existe um perfil chamado " + to + ".");
        throw error;
      }
      try {
        await rename(source.profile, target.profile);
        movedProfile = true;
      } catch (error) {
        await rmdir(target.profile).catch(() => {});
        throw error;
      }
    }
    if (await existsFile(source.storageState)) {
      try {
        await rename(source.storageState, target.storageState);
      } catch (error) {
        if (movedProfile) await rename(target.profile, source.profile).catch(() => {});
        throw error;
      }
    }
    for (const file of [accountIdentityPath(stateFor(from)), accountLoginFlowPath(stateFor(from))]) {
      if (!await existsFile(file)) continue;
      const destination = join(stateFor(to), file.slice(stateFor(from).length + 1));
      await rename(file, destination).catch(() => {});
    }
  };
  if (command === "rename") {
    const [from, to] = args;
    stateFor(from);
    stateFor(to);
    printConfiguration(command, [["Conta atual", from], ["Novo nome", to]]);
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
    const paths = accountPaths(name);
    printConfiguration(command, [["Conta", name]]);
    if (!await hasLocalAccount(name)) {
      console.log("Perfil local não encontrado para " + name + ".");
      return;
    }
    if (await profileOwner(paths.profile) !== null || await runningWorkerPid(paths.worker) !== null) {
      throw new Error("O perfil " + name + " está em uso. Pare o proxy ou feche o Chromium e tente novamente.");
    }
    await rm(paths.storageState, { force: true });
    await rm(paths.profile, { recursive: true, force: true });
    await rm(accountIdentityPath(stateFor(name)), { force: true }).catch(() => {});
    await rm(accountLoginFlowPath(stateFor(name)), { force: true }).catch(() => {});
    const database = join(root, "dashboard.sqlite");
    if (await existsFile(database)) {
      const { openDashboardState } = await import("./dashboard-state");
      const state = openDashboardState(database);
      try { state.remove(name); } finally { state.close(); }
    }
    console.log("Sessão local removida para " + name + ".");
    return;
  }
  if (command === "restart") {
    const port = Number(process.env.PLAYGROUND_PORT ?? 8788);
    const origin = "http://127.0.0.1:" + port;
    printConfiguration(command, [["Proxy", origin], ["Escopo", dashboardOnly ? "Dashboard" : "Proxy e dashboard"]]);
    let response: Response;
    try {
      response = await fetch(origin + "/dashboard/restart", {
        method: "POST",
        headers: { origin, "content-type": "application/json" },
        body: JSON.stringify({ scope: dashboardOnly ? "dashboard" : "all", wait: true }),
      });
    } catch {
      throw new Error("Não foi possível conectar ao proxy em " + origin + ".");
    }
    const result = await response.json().catch(() => null) as any;
    if (!response.ok || result?.ok === false) {
      throw new Error(result?.error?.message ?? result?.error ?? ("HTTP " + response.status));
    }
    console.log(dashboardOnly
      ? "Dashboard reconstruído e recarregado."
      : "Proxy reiniciado sem interrupções (geração #" + (result?.system?.restart?.generation ?? "?") + ").");
    return;
  }

  const paths = accountPaths(account);
  const profile = paths.profile;
  const options: LaunchOptions = {
    executablePath: process.env.CHROMIUM_PATH || Bun.which("chromium") || undefined,
    headless: !headed,
  };
  const databasePath = join(root, "dashboard.sqlite");
  const { loadDashboardSettings } = await import("./dashboard-state");
  const runtime = command === "serve" && !coreMode ? {} : await loadDashboardSettings(databasePath);
  const deviceMask = typeof runtime.deviceMask === "boolean" ? runtime.deviceMask : maskEnabled();
  const browserConfiguration = (): Configuration => {
    const rotation = typeof runtime.rotateDeviceMask === "boolean"
      ? runtime.rotateDeviceMask
      : !/^(0|off|false|nao|não)$/i.test((process.env.PLAYGROUND_DEVICE_MASK_ROTATE ?? "").trim());
    return [
      ["Navegador", headed ? "Chromium com janela" : "Chromium sem janela"],
      ["Máscara de dispositivo", deviceMask ? "Ativa" : "Desativada"],
      ["Regras de proxy de saída", hasConfiguredProxy() ? "Configuradas" : "Nenhuma (o IP não muda)"],
      ["Troca de máscara após stall local", rotation ? "Ativa" : "Desativada"],
    ];
  };

  if (command === "serve") {
    const { serveProxy, loadKeySources } = await import("./http");
    if (allAccounts && selectedAccounts.length) {
      throw new Error("Use --all-accounts ou --account, uma opção por vez.\n" + helpHint);
    }
    let names = selectedAccounts.length
      ? selectedAccounts
      : (process.env.PLAYGROUND_ACCOUNTS ?? "default").split(",").map(name => name.trim());
    if (allAccounts) names = await localAccounts();
    const profiles = [...new Set(names)];
    const found = [];
    for (const name of profiles) {
      if (await hasLocalAccount(name)) found.push({ account: name });
      else if (!allAccounts && (selectedAccounts.length || process.env.PLAYGROUND_ACCOUNTS)) {
        throw new Error("Perfil não encontrado. Execute bun playground login --account " + name + ".");
      }
    }
    if (!coreMode) {
      const { createSupervisor, runDashboardBuild, spawnBunCoreProcess, validateCoreModules } = await import("./supervisor");
      await mkdir(root, { recursive: true, mode: 0o700 });
      await runDashboardBuild(repoRoot);
      const coreArgs = [
        "serve",
        "--core",
        ...(allAccounts ? ["--all-accounts"] : selectedAccounts.flatMap(name => ["--account", name])),
        ...(nvidiaApi ? ["--nvidia-api"] : []),
        ...(glmMinOutputTokens !== undefined ? ["--glm-min-output-tokens", String(glmMinOutputTokens)] : []),
      ];
      const supervisor = createSupervisor({
        dashboardDir: join(repoRoot, "dashboard", "dist"),
        buildDashboard: () => runDashboardBuild(repoRoot),
        validateCore: () => validateCoreModules(repoRoot),
        spawnCore: ({ token, publicOrigin }) => spawnBunCoreProcess({
          scriptPath: join(import.meta.dir, "cli.ts"),
          args: coreArgs,
          cwd: repoRoot,
          env: {
            PLAYGROUND_SUPERVISOR_TOKEN: token,
            PLAYGROUND_SUPERVISOR_PUBLIC_ORIGIN: publicOrigin,
            PLAYGROUND_SUPERVISOR_PID: String(process.pid),
          },
        }),
      });
      const server = Bun.serve({
        hostname: "127.0.0.1",
        port: Number(process.env.PLAYGROUND_PORT ?? 8788),
        maxRequestBodySize: 16 * 1024 * 1024,
        fetch(request, server) {
          server.timeout(request, 0);
          return supervisor.handleFetch(request, server as any);
        },
        websocket: supervisor.websocket as any,
      });
      try {
        await supervisor.start(server.url.origin);
      } catch (error) {
        await supervisor.close().catch(() => {});
        void server.stop(true);
        throw error;
      }
      const supervisorFile = join(root, "supervisor.json");
      await writeFile(supervisorFile, JSON.stringify({
        pid: process.pid, port: server.port, startedAt: new Date().toISOString(),
      }), { mode: 0o600 }).catch(() => {});
      console.error("Aurea Playground proxy at " + server.url);
      console.error("Dashboard: " + server.url);
      await new Promise<void>(resolve => {
        const reload = () => {
          console.error("Supervisor: reinício gracioso solicitado...");
          void supervisor.restartAll().then(result => {
            if (!result.ok) console.error("Supervisor: reinício falhou: " + result.error);
            else console.error("Supervisor: proxy reiniciado (geração #" + result.system.restart.generation + ").");
          });
        };
        const stop = () => {
          process.off("SIGINT", stop);
          process.off("SIGTERM", stop);
          process.off("SIGUSR2", reload);
          process.off("SIGHUP", reload);
          const removeOwnedBackendFile = async () => {
            const { resolveNovidiaHome } = await import("./backend-hub");
            const backendFile = join(resolveNovidiaHome(), "backend.json");
            const raw = await readFile(backendFile, "utf8").catch(() => "");
            if (raw) {
              const parsed = JSON.parse(raw) as { pid?: unknown };
              if (parsed?.pid === process.pid) {
                await rm(backendFile, { force: true }).catch(() => {});
              }
            }
          };
          void rm(supervisorFile, { force: true }).catch(() => {})
            .then(() => removeOwnedBackendFile().catch(() => {}))
            .then(() => supervisor.close())
            .finally(() => {
              void server.stop(true);
              resolve();
            });
        };
        process.on("SIGUSR2", reload);
        process.on("SIGHUP", reload);
        process.on("SIGINT", stop);
        process.on("SIGTERM", stop);
      });
      return;
    }

    const apiSources = nvidiaApi ? await loadKeySources() : [];
    if (nvidiaApi && !apiSources.length) {
      const hint = "Nenhuma chave da API da NVIDIA pôde ser carregada. Confira NVIDIA_API_KEY e NVIDIA_API_KEY_2 no Fish ou o arquivo de PLAYGROUND_KEYS_FILE.";
      if (!found.length) throw new Error(hint);
      console.error(hint + " Iniciando com os perfis do Playground.");
    }
    await mkdir(root, { recursive: true, mode: 0o700 });
    const { openDashboardState } = await import("./dashboard-state");
    const dashboardState = openDashboardState(databasePath);
    // O serveProxy salva as sessões antes de fechar o Chromium.
    const sharedBrowser = createSharedBrowser({
      ...options, handleSIGINT: false, handleSIGTERM: false, handleSIGHUP: false,
    }, deviceMask);
    const source = (id: string) => {
      const account = accountPaths(id);
      return {
        account: id,
        launch: (signal?: AbortSignal) => sharedBrowser.openContext(id, account, signal),
        persist: async (context: BrowserContext) => {
          await saveStorageState(context, account.storageState);
        },
      };
    };
    await serveProxy([...found.map(({ account }) => source(account)), ...apiSources], {
      directory: join(repoRoot, "dashboard", "dist"),
      state: dashboardState, list: localAccounts, source,
      identity: id => readAccountIdentity(stateFor(id)),
      configuration: browserConfiguration(),
      browserSettings: { deviceMask },
      async perform(action, id, name, signal, context) {
        const paths = accountPaths(id);
        if (action === "rename") {
          await renameProfile(id, name);
        } else if (action === "remove") {
          if (await profileOwner(paths.profile) !== null || await runningWorkerPid(paths.worker) !== null) {
            throw new Error("Feche o Chromium ou pare o worker antes de remover este perfil.");
          }
          await rm(paths.storageState, { force: true });
          await rm(paths.profile, { recursive: true, force: true });
        } else if (action === "add") {
          const existing = await hasLocalAccount(id);
          await mkdir(stateFor(id), { recursive: true, mode: 0o700 });
          try {
            await runLogin(paths, { ...options, headless: false }, model, signal, id, deviceMask);
          } catch (error) {
            if (!existing && await profileOwner(paths.profile) === null) {
              await rm(paths.storageState, { force: true }).catch(() => {});
              await rm(paths.profile, { recursive: true, force: true }).catch(() => {});
            }
            throw error;
          }
        } else {
          if (!await hasLocalAccount(id)) throw new Error("Perfil não encontrado.");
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
    }, {
      glmMinOutputTokens,
      port: 0,
      onClose: () => sharedBrowser.close(),
      onListening: ({ port }) => {
        process.stdout.write("PLAYGROUND_CORE_READY:" + JSON.stringify({ port }) + "\n");
      },
    });
    return;
  }

  const configuration: Configuration = [
    ...browserConfiguration(),
    ["Conta", account],
    ["Modelo", model],
    ["Chaves da API NVIDIA", "Nenhuma neste comando"],
  ];
  if (command === "ask") configuration.push(["Ferramentas", tools ? "Ativas" : "Desativadas"]);
  printConfiguration(command, configuration);
  if (command === "ask" && !await hasLocalAccount(account)) {
    const available = await localAccounts();
    throw new Error(`A conta "${account}" não tem sessão local. ${available.length
      ? `Use --account NOME para selecionar uma conta salva (${available.join(", ")}).`
      : `Use bun playground login --account ${account} para autenticar.`}`);
  }
  await mkdir(stateFor(account), { recursive: true, mode: 0o700 });
  if (command === "worker") {
    await runWorker(paths, options, model, account, deviceMask);
    return;
  }
  if (command === "login") {
    await runLogin(paths, options, model, undefined, account, deviceMask,
      recordLogin ? { auto: false, fresh: true } : { auto: true });
    return;
  }

  const owner = await profileOwner(profile);
  if (owner !== null) {
    throw new Error(`O perfil do Chromium está em uso (pid ${owner}). Pare a destilação ou use ./reauth para reautenticar com ela rodando.`);
  }
  async function askWithBrowser() {
    const shared = createSharedBrowser(options, deviceMask);
    let context: BrowserContext | undefined;
    let persistSession = false;
    try {
      context = await shared.openContext(account, paths);
      const page = context.pages()[0] ?? await context.newPage();
      await page.goto(adapters[model].page, { waitUntil: "domcontentloaded", timeout: 30_000 });
      const profileMenu = page.locator('header button[aria-label="Profile"]:visible').first();
      if (headed && !await playgroundSignedIn(page)) {
        console.error(`Aguardando a sessão de "${account}". Se aparecer Login, autentique-se e volte ao Playground.`);
      }
      try {
        await profileMenu.waitFor({ state: "visible", timeout: headed ? 300_000 : 15_000 });
      } catch (error) {
        if (!(error instanceof Error) || error.name !== "TimeoutError") throw error;
        throw new Error(`O Playground não confirmou a sessão de "${account}". Use bun playground login --account ${account}.`);
      }
      persistSession = headed;
      const answer = await ask(page, prompt, headed, tools, false, model);
      persistSession = true;
      return answer;
    } finally {
      if (context && persistSession) await saveStorageState(context, paths.storageState).catch(() => {});
      if (persistSession) await captureAccountIdentity(stateFor(account)).catch(() => {});
      await context?.close().catch(() => {});
      await shared.close();
    }
  }

  console.log(await askWithBrowser());
}

if (import.meta.main) main().catch(error => {
  console.error(error instanceof Error ? error.message : error);
  process.exitCode = 1;
});
