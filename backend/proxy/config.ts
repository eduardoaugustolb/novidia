import { resolve } from "node:path";

export function playgroundStateDir() {
  return resolve(import.meta.dir, "..", "..", process.env.PLAYGROUND_STATE_DIR?.trim() || ".playground");
}

export const GLM_DEFAULT_MIN_OUTPUT_TOKENS = 16_384;

export type Configuration = [label: string, value: string][];

export function printConfiguration(command: string, configuration: Configuration = []) {
  console.error([`Configuração · ${command}`, ...configuration.map(([label, value]) => `  ${label}: ${value}`)].join("\n"));
}

export function integer(value: string | undefined, fallback: number) {
  const parsed = Number(value);
  return Number.isInteger(parsed) && parsed > 0 ? parsed : fallback;
}

export const transportOrders = {
  api: "API NVIDIA primeiro",
  playground: "Playground primeiro",
  balanced: "Mesma prioridade",
} as const;

export type TransportOrder = keyof typeof transportOrders;
export const defaultTransportOrder: TransportOrder = "playground";
export const transportModes = {
  both: "Chaves da API e perfis do Playground",
  api: "Somente chaves da API",
  playground: "Somente perfis do Playground",
} as const;
export type TransportMode = keyof typeof transportModes;

// Apenas configurações públicas e consultadas durante a execução.
export const liveSettings = {
  PLAYGROUND_FIRST_BYTE_TIMEOUT: ["Prazo para iniciar a resposta (ms)", 300_000, 1],
  PLAYGROUND_STALL_TIMEOUT: ["Prazo entre eventos da resposta (ms)", 300_000, 1],
  PLAYGROUND_FLIGHT_ABANDON: ["Espera após desconexão do cliente (ms)", 120_000, 1],
  PLAYGROUND_FLIGHT_REUSE: ["Reuso de respostas concluídas (ms)", 30_000, 0],
  PLAYGROUND_WARM_PAGES: ["Abas aquecidas por conta", 1, 0, 6],
  PLAYGROUND_WARM_POOL: ["Teto global de abas aquecidas", -1, -1, 16],
  PLAYGROUND_WARM_TTL: ["Validade de aba aquecida (ms)", 120_000, 0],
  PLAYGROUND_CONTEXT_IDLE_TTL: ["Prazo de contexto ocioso (ms)", 300_000, 0],
} as const;

export type SettingsReader = (id: keyof typeof liveSettings) => string | undefined;
export const readEnvironmentSetting: SettingsReader = id => process.env[id];
