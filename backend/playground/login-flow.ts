import { mkdir, readFile, rename, rm, writeFile } from "node:fs/promises";
import { dirname } from "node:path";
import type { BrowserContext, Frame, Locator, Page } from "playwright";

export type LoginTarget = {
  selector?: string;
  id?: string;
  name?: string;
  testid?: string;
  aria?: string;
  placeholder?: string;
  text?: string;
  tag?: string;
  type?: string;
  role?: string;
  x?: number;
  y?: number;
  url?: string;
};

export type LoginStep = {
  kind: "click" | "fill" | "select" | "press";
  target: LoginTarget;
  value?: string;
  secret?: boolean;
  key?: string;
};

export type LoginFlow = {
  version: 1;
  account: string;
  startUrl: string;
  recordedAt: string;
  steps: LoginStep[];
};

const MAX_STEPS = 250;
const MAX_VALUE = 8_192;
const sleep = (ms: number) => new Promise<void>(resolve => { setTimeout(resolve, ms); });
const pause = () => sleep(20 + Math.random() * 70);

/** Instalado em cada documento; envia as ações do usuário para o processo Bun. */
function recorderInit() {
  const key = "__novidiaLoginRecorder";
  const scope = window as unknown as Record<string, unknown> & {
    __novidiaLoginStep?: (step: unknown) => void;
    __novidiaLoginRecorder?: boolean;
  };
  if (scope[key]) return;
  scope[key] = true;

  const clean = (value: string | null | undefined) =>
    String(value ?? "").replace(/\s+/g, " ").trim().slice(0, 160);

  const cssEscape = (value: string) => {
    if (typeof CSS !== "undefined" && typeof CSS.escape === "function") return CSS.escape(value);
    return value.replace(/[^a-zA-Z0-9_-]/g, character => `\\${character}`);
  };

  const cssPath = (element: Element | null) => {
    if (!element) return undefined;
    if (element.id) return `#${cssEscape(element.id)}`;
    const testid = element.getAttribute("data-testid") ?? element.getAttribute("data-test-id");
    if (testid) return `[data-testid="${testid.replace(/\\/g, "\\\\").replace(/"/g, '\\"')}"]`;
    const parts: string[] = [];
    let node: Element | null = element;
    while (node && node.nodeType === 1 && parts.length < 8) {
      let part = node.tagName.toLowerCase();
      if (node.id) {
        parts.unshift(`#${cssEscape(node.id)}`);
        break;
      }
      const parent: Element | null = node.parentElement;
      if (parent) {
        const siblings = Array.from(parent.children).filter(child => child.tagName === node!.tagName);
        if (siblings.length > 1) part += `:nth-of-type(${siblings.indexOf(node) + 1})`;
      }
      parts.unshift(part);
      node = parent;
    }
    return parts.join(" > ");
  };

  const interactive = (element: Element | null) =>
    element?.closest('button, a, input, select, textarea, label, summary, [role="button"], [role="link"], [role="tab"], [role="checkbox"], [role="radio"], [aria-label]') ?? element;

  const describe = (element: Element | null) => {
    if (!element) return undefined;
    const rect = element.getBoundingClientRect();
    return {
      selector: cssPath(element),
      id: element.id || undefined,
      name: element.getAttribute("name") || undefined,
      testid: element.getAttribute("data-testid") || element.getAttribute("data-test-id") || undefined,
      aria: element.getAttribute("aria-label") || undefined,
      placeholder: element.getAttribute("placeholder") || undefined,
      text: clean((element as HTMLElement).innerText || element.textContent),
      tag: element.tagName.toLowerCase(),
      type: (element.getAttribute("type") || "").toLowerCase(),
      role: element.getAttribute("role") || undefined,
      x: Math.round(rect.x + rect.width / 2),
      y: Math.round(rect.y + rect.height / 2),
      url: location.href,
    };
  };

  const send = (step: unknown) => {
    try { scope.__novidiaLoginStep?.(step); } catch { /* binding indisponível */ }
  };

  type Pending = { target: ReturnType<typeof describe>; value: string; secret: boolean };
  let pending: Pending | undefined;
  const flush = () => {
    if (!pending) return;
    const current = pending;
    pending = undefined;
    if (!current.target) return;
    send({ kind: "fill", target: current.target, value: current.value, secret: current.secret });
  };

  window.addEventListener("click", event => {
    if (!event.isTrusted) return;
    flush();
    const element = interactive(event.target instanceof Element ? event.target : null);
    const target = describe(element);
    if (target) send({ kind: "click", target });
  }, true);

  window.addEventListener("input", event => {
    if (!event.isTrusted) return;
    const element = event.target;
    if (!(element instanceof HTMLInputElement || element instanceof HTMLTextAreaElement || element.isContentEditable)) return;
    const secret = element instanceof HTMLInputElement && element.type === "password";
    pending = { target: describe(element), value: element.value, secret };
  }, true);

  window.addEventListener("change", event => {
    if (!event.isTrusted) return;
    const element = event.target;
    if (element instanceof HTMLSelectElement) {
      flush();
      const target = describe(element);
      if (target) send({ kind: "select", target, value: element.value });
      return;
    }
    flush();
  }, true);

  window.addEventListener("blur", () => flush(), true);

  window.addEventListener("keydown", event => {
    if (!event.isTrusted) return;
    if (event.key !== "Enter") return;
    flush();
    const target = describe(event.target instanceof Element ? event.target : null);
    if (target) send({ kind: "press", target, key: "Enter" });
  }, true);

  window.addEventListener("pagehide", () => flush(), true);
}

export type LoginRecorder = {
  /** Devolve as ações capturadas até agora (sem gravar em disco). */
  steps: () => LoginStep[];
  save: (account: string, startUrl: string) => Promise<LoginFlow | undefined>;
};

/** Anexa o gravador ao contexto. Deve ser chamado antes da primeira navegação. */
export async function attachLoginRecorder(context: BrowserContext, flowPath: string): Promise<LoginRecorder> {
  const steps: LoginStep[] = [];
  await context.exposeBinding("__novidiaLoginStep", (_source, raw: unknown) => {
    if (steps.length >= MAX_STEPS) return;
    const step = normalizeStep(raw);
    if (!step) return;
    // Evita gravar o mesmo clique repetido quando o usuário clica no texto de um botão.
    const previous = steps[steps.length - 1];
    if (step.kind === "click" && previous?.kind === "click"
      && previous.target.selector && previous.target.selector === step.target.selector) return;
    steps.push(step);
  });
  await context.addInitScript(recorderInit);
  for (const page of context.pages()) {
    await page.evaluate(recorderInit).catch(() => {});
  }
  return {
    steps: () => steps,
    async save(account, startUrl) {
      if (!steps.length) return undefined;
      const flow: LoginFlow = {
        version: 1,
        account,
        startUrl,
        recordedAt: new Date().toISOString(),
        steps: [...steps],
      };
      await writeLoginFlow(flowPath, flow);
      return flow;
    },
  };
}

function normalizeTarget(raw: unknown): LoginTarget | null {
  if (!raw || typeof raw !== "object") return null;
  const target = raw as Record<string, unknown>;
  const text = (value: unknown, limit = 200) =>
    typeof value === "string" ? value.slice(0, limit) : undefined;
  const number = (value: unknown) =>
    typeof value === "number" && Number.isFinite(value) ? value : undefined;
  const next: LoginTarget = {
    selector: text(target.selector, 500),
    id: text(target.id, 200),
    name: text(target.name, 200),
    testid: text(target.testid, 200),
    aria: text(target.aria, 300),
    placeholder: text(target.placeholder, 300),
    text: text(target.text, 300),
    tag: text(target.tag, 40),
    type: text(target.type, 40),
    role: text(target.role, 60),
    x: number(target.x),
    y: number(target.y),
    url: text(target.url, 1_000),
  };
  if (!next.selector && !next.testid && !next.name && !next.aria && !next.placeholder && !next.text) return null;
  return next;
}

function normalizeStep(raw: unknown): LoginStep | null {
  if (!raw || typeof raw !== "object") return null;
  const step = raw as Record<string, unknown>;
  if (!["click", "fill", "select", "press"].includes(String(step.kind))) return null;
  const target = normalizeTarget(step.target);
  if (!target) return null;
  const value = typeof step.value === "string" ? step.value.slice(0, MAX_VALUE) : undefined;
  const key = typeof step.key === "string" ? step.key.slice(0, 40) : undefined;
  if (step.kind === "press" && !key) return null;
  if (step.kind === "fill" && value === undefined) return null;
  if (step.kind === "select" && value === undefined) return null;
  return {
    kind: step.kind as LoginStep["kind"],
    target,
    ...(value !== undefined ? { value } : {}),
    ...(step.secret === true ? { secret: true } : {}),
    ...(key !== undefined ? { key } : {}),
  };
}

export async function writeLoginFlow(path: string, flow: LoginFlow): Promise<void> {
  await mkdir(dirname(path), { recursive: true, mode: 0o700 });
  const tmp = `${path}.${process.pid}.${Date.now()}.tmp`;
  try {
    await writeFile(tmp, JSON.stringify(flow, null, 2), { mode: 0o600 });
    await rename(tmp, path);
  } catch (error) {
    await rm(tmp, { force: true }).catch(() => {});
    throw error;
  }
}

export async function readLoginFlow(path: string): Promise<LoginFlow | null> {
  try {
    const parsed = JSON.parse(await readFile(path, "utf8")) as Partial<LoginFlow>;
    if (parsed.version !== 1 || !Array.isArray(parsed.steps) || typeof parsed.startUrl !== "string") return null;
    const steps = parsed.steps.map(step => normalizeStep(step)).filter((step): step is LoginStep => step !== null);
    if (!steps.length) return null;
    return {
      version: 1,
      account: typeof parsed.account === "string" ? parsed.account : "default",
      startUrl: parsed.startUrl,
      recordedAt: typeof parsed.recordedAt === "string" ? parsed.recordedAt : new Date().toISOString(),
      steps,
    };
  } catch {
    return null;
  }
}

const attribute = (name: string, value: string) =>
  `[${name}="${String(value).replace(/\\/g, "\\\\").replace(/"/g, '\\"')}"]`;

function selectorCandidates(target: LoginTarget) {
  const selectors: string[] = [];
  const push = (selector: string | undefined) => {
    if (selector && !selectors.includes(selector)) selectors.push(selector);
  };
  if (target.testid) {
    push(attribute("data-testid", target.testid));
    push(attribute("data-test-id", target.testid));
  }
  if (target.name) {
    push(attribute("name", target.name));
    if (target.type) push(`${attribute("name", target.name)}${attribute("type", target.type)}`);
  }
  if (target.aria) push(attribute("aria-label", target.aria));
  if (target.placeholder) push(attribute("placeholder", target.placeholder));
  if (target.id) push(attribute("id", target.id));
  if (target.selector) push(target.selector);
  return selectors;
}

function frames(page: Page): Frame[] {
  const main = page.mainFrame();
  return [main, ...page.frames().filter(frame => frame !== main)];
}

async function findTarget(page: Page, target: LoginTarget, timeout = 20_000): Promise<Locator> {
  const selectors = selectorCandidates(target);
  const deadline = Date.now() + timeout;
  while (Date.now() < deadline) {
    for (const frame of frames(page)) {
      for (const selector of selectors) {
        const locator = frame.locator(selector).first();
        try {
          if (await locator.count() === 0) continue;
          if (!await locator.isVisible()) continue;
          return locator;
        } catch {
          // Frame navegou durante a busca: tenta de novo.
        }
      }
      if (target.role) {
        try {
          const locator = frame.getByRole(target.role as "button", {
            name: target.aria || target.text || undefined,
          }).first();
          if (await locator.count() && await locator.isVisible()) return locator;
        } catch {
          // Role inválido: segue para o texto.
        }
      }
      if (target.text) {
        try {
          const locator = frame.getByText(target.text, { exact: true }).first();
          if (await locator.count() && await locator.isVisible()) return locator;
        } catch {
          // Texto ambíguo ou frame instável.
        }
      }
    }
    await sleep(100);
  }
  throw new Error(`Elemento do login não encontrado (${describeTarget(target)}).`);
}

function describeTarget(target: LoginTarget) {
  return target.aria || target.text || target.name || target.placeholder || target.id
    || target.testid || target.selector || target.tag || "desconhecido";
}

async function clickVaried(locator: Locator) {
  await locator.scrollIntoViewIfNeeded({ timeout: 5_000 }).catch(() => {});
  const box = await locator.boundingBox().catch(() => null);
  const position = box
    ? { x: box.width * (0.3 + Math.random() * 0.4), y: box.height * (0.3 + Math.random() * 0.4) }
    : undefined;
  await locator.click({ timeout: 10_000, ...(position ? { position } : {}) });
}

async function fillVaried(locator: Locator, value: string) {
  await clickVaried(locator);
  await locator.fill("", { timeout: 5_000 }).catch(() => {});
  // Digitação com atraso aleatório por caractere: mais rápido que um humano,
  // mas sem rajada suficiente para confundir os handlers de hidratação.
  await locator.pressSequentially(value, {
    timeout: Math.min(60_000, 5_000 + value.length * 120),
    delay: 8 + Math.floor(Math.random() * 26),
  });
  await locator.evaluate(element => (element as HTMLElement).blur()).catch(() => {});
}

/**
 * Reproduz as ações gravadas. Falha com erro descritivo para o chamador
 * decidir entre repetir ou cair no login assistido.
 */
export async function replayLogin(page: Page, flow: LoginFlow): Promise<void> {
  for (const step of flow.steps) {
    await pause();
    const locator = await findTarget(page, step.target);
    if (step.kind === "click") {
      await clickVaried(locator);
    } else if (step.kind === "fill") {
      await fillVaried(locator, step.value ?? "");
    } else if (step.kind === "select") {
      await locator.selectOption(step.value ?? "", { timeout: 10_000 });
    } else if (step.kind === "press") {
      await locator.press(step.key ?? "Enter", { timeout: 10_000 });
    }
    // Enter costuma disparar navegação; dá tempo do DOM novo aparecer.
    if (step.kind === "press") await sleep(120 + Math.random() * 180);
  }
}
