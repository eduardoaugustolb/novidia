import { mkdir, readFile, rename, rm, writeFile } from "node:fs/promises";
import { dirname, join } from "node:path";
import type { BrowserContext } from "playwright";

export type StoredStorageState = Awaited<ReturnType<BrowserContext["storageState"]>>;

export type AccountIdentity = {
  /** Email exibido na aba Perfis. Nunca é usado como credencial. */
  email?: string;
  /** Organização/ID NGC retornado pelo Playground, útil para desambiguar contas. */
  org?: string;
  source: "cookie" | "storage" | "manual";
  updatedAt: string;
};

export type AccountIdentityFile = AccountIdentity & { version: 1 };

const EMAIL_PATTERN = /[\w.+-]+@[\w-]+(?:\.[\w-]+)+/i;

/** `__ngc_ui` é um JSON em base64 com `{ name: "email", orgName: "..." }`. */
function decodeNgcUi(value: string) {
  try {
    const parsed = JSON.parse(Buffer.from(value, "base64").toString("utf8")) as {
      name?: unknown; orgName?: unknown;
    };
    const name = typeof parsed.name === "string" ? parsed.name.trim() : "";
    const org = typeof parsed.orgName === "string" ? parsed.orgName.trim() : "";
    return { name, org };
  } catch {
    return null;
  }
}

function emailFrom(value: string | undefined) {
  if (!value) return undefined;
  const match = value.match(EMAIL_PATTERN);
  return match?.[0];
}

/**
 * Deriva a identidade visível da conta a partir do estado persistido.
 *
 * Fontes, em ordem de confiança:
 * 1. cookie `__ngc_ui` (nome = email, orgName = organização);
 * 2. chaves do localStorage `build.nvidia.com` no formato `<org>:<email>:...`;
 * 3. qualquer cookie/localStorage que contenha um email.
 */
export function extractAccountIdentity(state: StoredStorageState | null | undefined): AccountIdentity | null {
  if (!state) return null;
  const cookies = state.cookies ?? [];
  const ui = cookies.find(cookie => cookie.name === "__ngc_ui");
  if (ui) {
    const decoded = decodeNgcUi(ui.value);
    const email = emailFrom(decoded?.name) ?? (decoded?.name.includes("@") ? decoded.name : undefined);
    if (email) {
      return {
        email,
        ...(decoded?.org ? { org: decoded.org } : {}),
        source: "cookie",
        updatedAt: new Date().toISOString(),
      };
    }
  }

  const origins = state.origins ?? [];
  const nvidia = origins.filter(origin => /(^|\.)nvidia\.com$/.test(new URL(origin.origin).hostname));
  for (const origin of nvidia) {
    for (const entry of origin.localStorage ?? []) {
      const fromName = emailFrom(entry.name);
      if (fromName) {
        return { email: fromName, source: "storage", updatedAt: new Date().toISOString() };
      }
      const fromValue = emailFrom(entry.value);
      if (fromValue) {
        return { email: fromValue, source: "storage", updatedAt: new Date().toISOString() };
      }
    }
  }

  for (const cookie of cookies) {
    const email = emailFrom(cookie.value);
    if (email) return { email, source: "storage", updatedAt: new Date().toISOString() };
  }
  return null;
}

export function accountIdentityPath(stateDir: string) {
  return join(stateDir, "account.json");
}

export function accountLoginFlowPath(stateDir: string) {
  return join(stateDir, "login-flow.json");
}

/** Lê a identidade persistida; se ainda não existir, deriva de `storage-state.json`. */
export async function readAccountIdentity(stateDir: string): Promise<AccountIdentity | null> {
  try {
    const raw = JSON.parse(await readFile(accountIdentityPath(stateDir), "utf8")) as Partial<AccountIdentityFile>;
    if (typeof raw.email === "string" && EMAIL_PATTERN.test(raw.email)) {
      return {
        email: raw.email,
        ...(typeof raw.org === "string" && raw.org ? { org: raw.org } : {}),
        source: "manual",
        updatedAt: typeof raw.updatedAt === "string" ? raw.updatedAt : new Date().toISOString(),
      };
    }
  } catch {
    // Sem metadados ainda: cai para o storage-state.
  }
  return extractStoredIdentity(stateDir);
}

async function extractStoredIdentity(stateDir: string) {
  try {
    const state = JSON.parse(await readFile(join(stateDir, "storage-state.json"), "utf8")) as StoredStorageState;
    return extractAccountIdentity(state);
  } catch {
    return null;
  }
}

/** Persiste a identidade de forma atômica em `account.json` (modo 0600). */
export async function writeAccountIdentity(stateDir: string, identity: AccountIdentity): Promise<void> {
  await mkdir(stateDir, { recursive: true, mode: 0o700 });
  const target = accountIdentityPath(stateDir);
  const payload: AccountIdentityFile = {
    version: 1,
    source: identity.source,
    updatedAt: identity.updatedAt,
    ...(identity.email ? { email: identity.email } : {}),
    ...(identity.org ? { org: identity.org } : {}),
  };
  const tmp = `${target}.${process.pid}.${Date.now()}.tmp`;
  try {
    await writeFile(tmp, JSON.stringify(payload, null, 2), { mode: 0o600 });
    await rename(tmp, target);
  } catch (error) {
    await rm(tmp, { force: true }).catch(() => {});
    throw error;
  }
}

/** Captura a identidade do estado salvo e persiste. Devolve `null` se não houver email. */
export async function captureAccountIdentity(stateDir: string): Promise<AccountIdentity | null> {
  const identity = await extractStoredIdentity(stateDir);
  if (!identity?.email) return null;
  await writeAccountIdentity(stateDir, identity);
  return identity;
}

export function accountStateDirFor(root: string, account: string) {
  return account === "default" ? root : join(root, "accounts", account);
}

export function parentAccountDir(storageStatePath: string) {
  return dirname(storageStatePath);
}
