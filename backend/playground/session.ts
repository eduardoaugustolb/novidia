import { mkdir, readFile, readlink, rename, rm, stat, writeFile } from "node:fs/promises";
import { dirname, join } from "node:path";
import { chromium, type Browser, type BrowserContext, type Page } from "playwright";
import {
  type BrowserLaunchOptions,
  deviceContextOptions,
  deviceLaunchOptions,
  deviceScript,
  hasConfiguredProxy,
  maskEnabled,
  sharedBrowserLaunchOptions,
} from "../identity";
import { adapters, defaultModel, selectModel, type Model } from "../models";
import { captureAccountIdentity, parentAccountDir } from "./account";
import { installNoiseBlocker } from "./network";
import { ask, playgroundSignedIn } from "./page";
import { attachLoginRecorder, readLoginFlow, replayLogin } from "./login-flow";

export type LaunchOptions = Parameters<typeof chromium.launchPersistentContext>[1];

export type Paths = {
  profile: string;
  storageState: string;
  worker: string;
  request: string;
  ready: string;
  done: string;
};

const sleep = (ms: number) => new Promise<void>(resolve => { setTimeout(resolve, ms); });

/**
 * Abre o perfil com a identidade de dispositivo da conta. O init script é
 * registrado antes da primeira navegação para valer em todas as páginas.
 */
export async function launchProfile(name: string, directory: string, options: LaunchOptions, deviceMask = maskEnabled()) {
  const context = await chromium.launchPersistentContext(directory, deviceLaunchOptions(name, options, deviceMask));
  try {
    if (options?.headless !== false) await installNoiseBlocker(context, { slimAssets: true });
    // A aba inicial mantém a janela viva entre os fechamentos das abas de geração.
    if (deviceMask) await context.addInitScript({ content: deviceScript(name, options?.headless === false) });
  } catch (error) {
    await context.close().catch(() => {});
    throw error;
  }
  return context;
}

const message = (error: unknown) => (error instanceof Error ? error.message : String(error));

export async function exists(path: string) {
  try {
    await stat(path);
    return true;
  } catch {
    return false;
  }
}

export async function existsFile(path: string) {
  try {
    return (await stat(path)).isFile();
  } catch {
    return false;
  }
}

export async function existsDir(path: string) {
  try {
    return (await stat(path)).isDirectory();
  } catch {
    return false;
  }
}

const stateSaves = new Map<string, Promise<boolean>>();
const migrations = new Map<string, Promise<string | undefined>>();
const partialStorageContexts = new WeakSet<BrowserContext>();

export function markPartialStorageContext(context: BrowserContext) {
  partialStorageContexts.add(context);
}

/** Persiste cookies, localStorage e IndexedDB de forma atômica em `storage-state.json`. */
export async function saveStorageState(context: BrowserContext, filePath: string): Promise<boolean> {
  const partial = partialStorageContexts.has(context);
  const previous = stateSaves.get(filePath) ?? Promise.resolve(false);
  const task = previous.catch(() => false).then(async () => {
    const state = await context.storageState(partial ? {} : { indexedDB: true });
    if (!(state.cookies?.length || state.origins?.length) && await existsFile(filePath)) {
      return false;
    }
    if (partial && await existsFile(filePath)) {
      try {
        const existing = JSON.parse(await readFile(filePath, "utf8")) as Awaited<ReturnType<BrowserContext["storageState"]>>;
        const preservedIdb = new Map<string, NonNullable<typeof existing.origins>[number]["indexedDB"]>();
        for (const entry of existing.origins ?? []) {
          if (entry.indexedDB?.length) preservedIdb.set(entry.origin, entry.indexedDB);
        }
        if (preservedIdb.size) {
          const origins = [...(state.origins ?? [])];
          for (let i = 0; i < origins.length; i++) {
            const originEntry = origins[i]!;
            const idb = preservedIdb.get(originEntry.origin);
            if (idb) {
              origins[i] = { ...originEntry, indexedDB: idb };
              preservedIdb.delete(originEntry.origin);
            }
          }
          for (const [origin, indexedDB] of preservedIdb) {
            origins.push({ origin, localStorage: [], indexedDB });
          }
          state.origins = origins;
        }
      } catch {
        // Arquivo pré-existente inválido não deve impedir gravação da sessão nova.
      }
    }
    await mkdir(dirname(filePath), { recursive: true, mode: 0o700 });
    const tmp = `${filePath}.${process.pid}.${Date.now()}.${Math.random().toString(36).slice(2, 8)}.tmp`;
    try {
      await writeFile(tmp, JSON.stringify(state), { mode: 0o600 });
      await rename(tmp, filePath);
      return true;
    } catch (error) {
      await rm(tmp, { force: true }).catch(() => {});
      throw error;
    }
  });
  stateSaves.set(filePath, task);
  try {
    return await task;
  } finally {
    if (stateSaves.get(filePath) === task) stateSaves.delete(filePath);
  }
}

/** Garante `storage-state.json`, migrando uma única vez de um perfil persistente legado. */
export async function ensureStorageState(
  account: string,
  paths: Paths,
  options: BrowserLaunchOptions,
  signal?: AbortSignal,
  deviceMask?: boolean,
): Promise<string | undefined> {
  if (await existsFile(paths.storageState)) return paths.storageState;
  if (!await existsDir(paths.profile)) return undefined;
  let pending = migrations.get(paths.storageState);
  if (!pending) {
    pending = (async () => {
      await waitProfileFree(paths.profile, 120_000, signal);
      signal?.throwIfAborted();
      const context = await launchProfile(account, paths.profile, { ...options, headless: true }, deviceMask);
      try {
        // O Playwright exporta o armazenamento apenas das origens visitadas neste contexto.
        const page = context.pages()[0] ?? await context.newPage();
        const origin = new URL(adapters[defaultModel].page).origin;
        await page.route(`${origin}/**`, route => route.fulfill({ contentType: "text/html", body: "<!doctype html>" }));
        await page.goto(origin, { waitUntil: "domcontentloaded", timeout: 30_000 });
        await saveStorageState(context, paths.storageState);
      } finally {
        await context.close().catch(() => {});
      }
      if (await existsFile(paths.storageState)) {
        console.error(`Playground: sessão de ${account} migrada para storage-state.json.`);
        return paths.storageState;
      }
      return undefined;
    })().finally(() => {
      if (migrations.get(paths.storageState) === pending) migrations.delete(paths.storageState);
    });
    migrations.set(paths.storageState, pending);
  }
  const result = await pending;
  signal?.throwIfAborted();
  return result;
}

export function createSharedBrowser(baseOptions: BrowserLaunchOptions = {}, deviceMask = maskEnabled()) {
  let browser: Browser | undefined;
  let launching: Promise<Browser> | undefined;
  let disposed = false;
  const perContextProxy = hasConfiguredProxy();

  const getBrowser = async (signal?: AbortSignal) => {
    if (disposed) throw new Error("O proxy está encerrando.");
    signal?.throwIfAborted();
    if (browser?.isConnected()) return browser;
    if (!launching) {
      launching = chromium.launch(sharedBrowserLaunchOptions(baseOptions, { perContextProxy })).then(active => {
        active.on("disconnected", () => {
          if (browser === active) browser = undefined;
        });
        if (disposed) {
          void active.close().catch(() => {});
          throw new Error("O proxy está encerrando.");
        }
        browser = active;
        return active;
      }).finally(() => {
        launching = undefined;
      });
    }
    const active = await launching;
    signal?.throwIfAborted();
    return active;
  };

  const openContext = async (account: string, paths: Paths, signal?: AbortSignal) => {
    if (disposed) throw new Error("O proxy está encerrando.");
    const storageState = await ensureStorageState(account, paths, baseOptions, signal, deviceMask);
    const active = await getBrowser(signal);
    const context = await active.newContext({
      ...deviceContextOptions(account, {}, {
        sharedProxyPlaceholder: perContextProxy, nativeViewport: baseOptions.headless === false, deviceMask,
      }),
      ...(storageState ? { storageState } : {}),
    });
    try {
      signal?.throwIfAborted();
      await installNoiseBlocker(context, { slimAssets: baseOptions.headless !== false });
      if (deviceMask) await context.addInitScript({ content: deviceScript(account, baseOptions.headless === false) });
    } catch (error) {
      await context.close().catch(() => {});
      throw error;
    }
    return context;
  };

  return {
    isConnected: () => Boolean(browser?.isConnected()),
    openContext,
    close: async () => {
      disposed = true;
      await launching?.catch(() => {});
      const active = browser;
      browser = undefined;
      await active?.close().catch(() => {});
    },
  };
}

async function waitForFile(path: string, timeoutMs: number) {
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    if (await exists(path)) return;
    await sleep(500);
  }
  throw new Error(`Tempo esgotado aguardando ${path}`);
}

export async function runningWorkerPid(workerFile: string) {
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
export async function profileOwner(profile: string) {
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

export async function waitProfileFree(profile: string, timeoutMs: number, signal?: AbortSignal) {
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

export type LoginStrategy = {
  /** Tenta reproduzir o fluxo gravado antes de pedir interação. Padrão: sim. */
  auto?: boolean;
  /** Grava as ações do login assistido para a próxima reprodução. Padrão: sim. */
  record?: boolean;
  /** Abre sem o `storage-state.json` para gravar um login partindo da tela deslogada. */
  fresh?: boolean;
};

/**
 * Confirma a sessão com duas leituras consecutivas para não confundir um
 * estado transitório do React com login concluído.
 */
async function confirmSession(context: BrowserContext, timeoutMs: number, signal?: AbortSignal) {
  const deadline = Date.now() + timeoutMs;
  let confirmed: Page | undefined;
  while (Date.now() < deadline) {
    signal?.throwIfAborted();
    let signedIn: Page | undefined;
    for (const candidate of context.pages()) {
      if (candidate.isClosed()) continue;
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
}

export async function runLogin(
  paths: Paths,
  options: LaunchOptions,
  model: Model,
  signal?: AbortSignal,
  account = "default",
  deviceMask = maskEnabled(),
  strategy: LoginStrategy = {},
) {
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
  const storageState = await ensureStorageState(account, paths, options, signal, deviceMask);
  const perContextProxy = hasConfiguredProxy();
  const browser = await chromium.launch(sharedBrowserLaunchOptions({ ...options, headless: false }, { perContextProxy }));
  const stateDir = parentAccountDir(paths.storageState);
  const flowPath = join(stateDir, "login-flow.json");
  const startUrl = adapters[model].page;
  const cancel = () => {
    void browser.close().catch(() => {});
  };
  signal?.addEventListener("abort", cancel, { once: true });
  let completed = false;
  try {
    const openContext = async () => {
      const context = await browser.newContext({
        ...deviceContextOptions(account, {}, { sharedProxyPlaceholder: perContextProxy, nativeViewport: true, deviceMask }),
        ...(storageState && !strategy.fresh ? { storageState } : {}),
      });
      if (deviceMask) await context.addInitScript({ content: deviceScript(account, true) });
      return context;
    };

    // 1. Reprodução automática: o usuário não participa enquanto o fluxo
    //    gravado continuar válido. Qualquer falha cai no login assistido.
    if (strategy.auto !== false && !strategy.fresh) {
      const flow = await readLoginFlow(flowPath).catch(() => null);
      if (flow) {
        const context = await openContext();
        try {
          signal?.throwIfAborted();
          const page = context.pages()[0] ?? await context.newPage();
          await page.goto(flow.startUrl || startUrl, { waitUntil: "domcontentloaded", timeout: 30_000 });
          if (!await confirmSession(context, 3_000, signal)) {
            console.error(`Playground: reproduzindo o login gravado de ${account} (${flow.steps.length} ações)...`);
            await replayLogin(page, flow);
          }
          if (await confirmSession(context, 90_000, signal)) {
            completed = true;
            await saveStorageState(context, paths.storageState);
            const identity = await captureAccountIdentity(stateDir).catch(() => null);
            console.error(identity?.email
              ? `Playground: sessão de ${account} renovada automaticamente (${identity.email}).`
              : `Playground: sessão de ${account} renovada automaticamente.`);
          } else {
            console.error("Playground: a reprodução automática não confirmou a sessão; abrindo o login assistido.");
          }
        } catch (error) {
          if (signal?.aborted) throw error;
          console.error(`Playground: reprodução automática falhou (${message(error)}); abrindo o login assistido.`);
        } finally {
          await context.close().catch(() => {});
        }
      }
    }

    // 2. Login assistido: grava as ações para as próximas renovações.
    if (!completed) {
      const context = await openContext();
      try {
        signal?.throwIfAborted();
        const recorder = strategy.record === false
          ? undefined
          : await attachLoginRecorder(context, flowPath).catch(error => {
            console.error(`Playground: não foi possível gravar o login (${message(error)}).`);
            return undefined;
          });
        const page = context.pages()[0] ?? await context.newPage();
        await page.goto(startUrl, { waitUntil: "domcontentloaded", timeout: 30_000 });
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
        await saveStorageState(context, paths.storageState);
        const identity = await captureAccountIdentity(stateDir).catch(() => null);
        if (identity?.email) console.error(`Playground: conta identificada como ${identity.email}.`);
        if (recorder) {
          const flow = await recorder.save(account, startUrl).catch(() => undefined);
          if (flow) console.error(`Playground: fluxo de login gravado (${flow.steps.length} ações) para ${account}.`);
        }
        console.error("Sessão reconhecida. Fechando o Chromium.");
      } finally {
        await context.close().catch(() => {});
      }
    }
  } finally {
    signal?.removeEventListener("abort", cancel);
    await browser.close().catch(() => {});
    if (workerPid !== null) {
      await rm(paths.ready, { force: true }).catch(() => {});
      await writeFile(paths.done, String(process.pid)).catch(() => {});
      console.error("Playground: a destilação vai reabrir o perfil agora.");
    }
  }
}

export async function runWorker(paths: Paths, options: LaunchOptions, defaultWorkerModel: Model, account = "default", deviceMask?: boolean) {
  const shared = createSharedBrowser(options, deviceMask);
  let context: BrowserContext | undefined;
  let gate: Promise<void> = Promise.resolve();
  let releaseGate: (() => void) | null = null;
  let reauthing = false;
  let launching = false;
  const jobs = new Set<Promise<void>>();

  const launch = async () => {
    const active = await shared.openContext(account, paths);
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
    if (context) await saveStorageState(context, paths.storageState).catch(() => {});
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
    if (context) await saveStorageState(context, paths.storageState).catch(() => {});
    await context?.close().catch(() => {});
    await shared.close();
  }
}
