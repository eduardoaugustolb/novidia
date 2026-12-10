import { homedir } from "node:os";
import { join } from "node:path";
import { playgroundStateDir } from "./config";
import { loadNvidiaApiSources } from "./transports/nvidia-api";
import { isNvidiaApi, type ContextSource, type NvidiaApiSource } from "./types";

/* ------------------------------------------------------------------ *
 * Chaves em tempo de execução
 *
 * O processo não relê o ambiente do shell onde foi iniciado, então uma
 * variável exportada depois do boot é invisível para ele. `PLAYGROUND_KEYS_FILE`
 * cobre esse caso: o arquivo é lido a cada sincronização e tem precedência
 * sobre `process.env`. As duas origens aparecem no botão "Sincronizar API keys".
 * ------------------------------------------------------------------ */

/** Lê `NOME=valor` (com `export` opcional e aspas) de um arquivo de chaves. */
export function parseKeysFile(text: string): Record<string, string> {
  const result: Record<string, string> = {};
  for (const line of text.split(/\r?\n/)) {
    const trimmed = line.trim();
    if (!trimmed || trimmed.startsWith("#")) continue;
    const match = /^(?:export\s+)?([A-Za-z_][A-Za-z0-9_]*)\s*=\s*(.*)$/.exec(trimmed);
    if (!match || ["__proto__", "constructor", "prototype"].includes(match[1])) continue;
    let value = match[2].trim();
    if (value.length >= 2 && (value[0] === '"' || value[0] === "'") && value.at(-1) === value[0]) {
      value = value.slice(1, -1);
    } else {
      value = value.replace(/\s+#.*$/, "").trim();
    }
    result[match[1]] = value;
  }
  return result;
}

async function readKeysFile(): Promise<Record<string, string>> {
  const configured = process.env.PLAYGROUND_KEYS_FILE?.trim();
  const path = configured || join(playgroundStateDir(), "keys.env");
  try {
    const file = Bun.file(path.replace(/^~(?=$|\/)/, homedir()));
    if (!await file.exists()) return {};
    return parseKeysFile(await file.text());
  } catch (error) {
    console.error("API NVIDIA: falha ao ler " + path + ": " + (error as Error).message);
    return {};
  }
}

/** Chaves visíveis ao processo agora: ambiente e, se configurado, o arquivo. */
export type KeyInventory = {
  /** Chaves válidas, prontas para entrar no rodízio. */
  sources: NvidiaApiSource[];
  /** Nomes configurados, mesmo os que falharam na validação. */
  names: Set<string>;
};

export async function loadKeyInventory(env = process.env): Promise<KeyInventory> {
  const merged = { ...env, ...await readKeysFile() };
  const names = new Set(Object.keys(merged).filter(name =>
    /^NVIDIA_API_KEY(?:_[1-9]\d*)?$/.test(name) && merged[name]?.trim()));
  return { sources: await loadNvidiaApiSources(merged), names };
}

export async function loadKeySources(env = process.env): Promise<NvidiaApiSource[]> {
  return (await loadKeyInventory(env)).sources;
}

export type KeySyncPlan = {
  /** Chaves novas no ambiente, sem índice reservado. */
  add: NvidiaApiSource[];
  /** Chaves que voltaram ao ambiente e ocupam um índice já removido. */
  resurrect: { index: number; source: NvidiaApiSource }[];
  /** Mesmo nome, valor diferente: a chave foi rotacionada. */
  update: { index: number; source: NvidiaApiSource }[];
  /** Índices que saíram do ambiente e param de receber trabalho. */
  retire: number[];
  unchanged: number;
};

/** Compara as chaves do processo com as do ambiente, sem tocar em nada. */
export function planKeySync(
  sources: ContextSource[], removed: Set<number>, fresh: NvidiaApiSource[], configured: Set<string>,
): KeySyncPlan {
  const active = new Map<string, number>();
  const retired = new Map<string, number>();
  sources.forEach((source, index) => {
    if (!isNvidiaApi(source)) return;
    (removed.has(index) ? retired : active).set(source.account, index);
  });
  const plan: KeySyncPlan = { add: [], resurrect: [], update: [], retire: [], unchanged: 0 };
  for (const source of fresh) {
    const index = active.get(source.account);
    if (index !== undefined) {
      const current = sources[index] as NvidiaApiSource;
      if (current.fingerprint && source.fingerprint && current.fingerprint !== source.fingerprint) {
        plan.update.push({ index, source });
      } else plan.unchanged++;
      continue;
    }
    const returned = retired.get(source.account);
    if (returned !== undefined) plan.resurrect.push({ index: returned, source });
    else plan.add.push(source);
  }
  // Só sai do rodízio quem desapareceu do ambiente: uma falha de rede na
  // validação não derruba uma chave que continua configurada.
  for (const [name, index] of active) if (!configured.has(name)) plan.retire.push(index);
  return plan;
}
