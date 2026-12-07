export type Adapter = {
  /** Página do Playground que resolve o captcha e monta a requisição. */
  page: string;
  /** Declaração explícita de suporte nativo a visão (fallback/override sobre `inputModalities`). */
  supportsVision?: boolean;
};

/**
 * Registro único de modelos. Cada entrada reusa o mesmo fluxo do proxy:
 * mesma página, mesmo TAP de captura, mesmo SSE e mesmas retentativas.
 */
export const adapters = {
  "moonshotai/kimi-k3.1-pro": { page: "https://build.nvidia.com/moonshotai/kimi-k3_1-pro/playground" },
  "minimaxai/minimax-m3.1-flash": {
    page: "https://build.nvidia.com/minimaxai/minimax-m3.1-flash/playground",
    supportsVision: true,
  },
  "z-ai/glm-5.3-flash": { page: "https://build.nvidia.com/z-ai/glm-5-3-flash/playground" },
  "thinkingmachines/inkling-2-small": { page: "https://build.nvidia.com/thinkingmachines/inkling-2-small/playground" },
  "mistralai/mistral-large-4-1t-a52b": {
    page: "https://build.nvidia.com/mistralai/mistral-large-4-1t-a52b/playground",
    supportsVision: true,
  },
} satisfies Record<string, Adapter>;
export type Model = keyof typeof adapters;
export const allModels = Object.keys(adapters) as Model[];

export const visionAdapters = {
  "google/paligemma": {
    label: "Google PaliGemma",
    transport: "nvidia-api" as const,
    endpoint: "https://ai.api.nvidia.com/v1/vlm/google/paligemma",
    maxBase64Chars: 180_000,
  },
  "nvidia/nemotron-3-nano-omni-30b-a3b-reasoning": {
    label: "NVIDIA Nemotron 3 Nano Omni 30B",
    transport: "both" as const,
    endpoint: "https://integrate.api.nvidia.com/v1/chat/completions",
    page: "https://build.nvidia.com/nvidia/nemotron-3-nano-omni-30b-a3b-reasoning/playground",
  },
  "mistralai/mistral-large-4-1t-a52b": {
    label: "Mistral Large 4 1T",
    transport: "both" as const,
    endpoint: "https://integrate.api.nvidia.com/v1/chat/completions",
    page: "https://build.nvidia.com/mistralai/mistral-large-4-1t-a52b/playground",
  },
} as const;
export type VisionModelId = keyof typeof visionAdapters;
export const allVisionModels = Object.keys(visionAdapters) as VisionModelId[];
export type AnyModel = Model | VisionModelId;

export function resolveSupportsVision(model: Model, metadataSupportsVision?: boolean): boolean | undefined {
  const adapter = adapters[model] as Adapter;
  if (adapter.supportsVision !== undefined) return adapter.supportsVision;
  if (metadataSupportsVision !== undefined) return metadataSupportsVision;
  return undefined;
}

export function isVisionModelId(value: unknown): value is VisionModelId {
  return typeof value === "string" && Object.hasOwn(visionAdapters, value);
}

export function playgroundPageForModel(model: string): string | undefined {
  if (Object.hasOwn(adapters, model)) return adapters[model as Model].page;
  if (model === "nvidia/nemotron-3-nano-omni-30b-a3b-reasoning") return visionAdapters[model].page;
  return undefined;
}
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
