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
  "thinkingmachines/inkling-2-small": { page: "https://build.nvidia.com/thinkingmachines/inkling-2-small/playground" },
} satisfies Record<string, Adapter>;
export type Model = keyof typeof adapters;
export const allModels = Object.keys(adapters) as Model[];
export const orchestratorModel = "orchestrator" as const;
export type RequestedModel = Model | typeof orchestratorModel;
export const defaultModel: Model = "moonshotai/kimi-k3.1-pro";

export function isOrchestratorModel(value: unknown): value is typeof orchestratorModel {
  return value === orchestratorModel;
}

export function selectModel(value: unknown = defaultModel): Model {
  if (typeof value === "string" && Object.hasOwn(adapters, value)) return value as Model;
  throw new Error("Modelo inválido. Escolha " + Object.keys(adapters).join(" ou ") + ".");
}

export function selectRequestedModel(value: unknown = defaultModel): RequestedModel {
  if (isOrchestratorModel(value)) return orchestratorModel;
  if (typeof value === "string" && Object.hasOwn(adapters, value)) return value as Model;
  throw new Error("Modelo inválido. Escolha " + [...Object.keys(adapters), orchestratorModel].join(" ou ") + ".");
}
