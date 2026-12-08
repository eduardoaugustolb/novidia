import type { BrowserContext } from "playwright";
import type { AnyModel, Model, VisionModelId } from "../models";
import type { SettingsReader } from "./config";

export type Json = Record<string, any>;

export type TimingPageMode = "warm" | "recycled" | "cold" | "api";

export type TimingBreakdown = {
  page_mode?: TimingPageMode;
  queue_ms?: number | null;
  page_prep_ms?: number | null;
  submit_ms?: number | null;
  dispatch_ms?: number | null;
  upstream_wait_ms?: number | null;
  stream_ms?: number | null;
  first_byte_ms?: number | null;
  total_ms?: number;
  http_status?: number | null;
};

export type Step =
  | { kind: "meta"; status: number; headers: Record<string, string> }
  | { kind: "event"; event: Json }
  | { kind: "timing"; timing: Partial<TimingBreakdown> };

export type Predict = (
  context: BrowserContext, model: AnyModel, input: Json, signal: AbortSignal, settings?: SettingsReader,
) => AsyncGenerator<Step, void, void>;

export type BrowserSource = {
  account?: string;
  launch: (signal?: AbortSignal) => Promise<BrowserContext>;
  persist?: (context: BrowserContext) => Promise<void>;
};
export type NvidiaApiSource = {
  kind: "nvidia-api";
  account: string;
  models: readonly Model[];
  /** Impressão da chave, para detectar rotação sem expor o segredo. */
  fingerprint?: string;
  predict: (input: Json, signal: AbortSignal, settings?: SettingsReader) => AsyncGenerator<Step, void, void>;
  predictVision?: (model: VisionModelId, input: Json, signal: AbortSignal, settings?: SettingsReader) => AsyncGenerator<Step, void, void>;
};
export type ContextSource = BrowserContext | BrowserSource | NvidiaApiSource;

export function isNvidiaApi(source: ContextSource): source is NvidiaApiSource {
  return (source as NvidiaApiSource).kind === "nvidia-api";
}
