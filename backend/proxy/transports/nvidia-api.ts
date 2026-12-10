import { apiHeaders, apiProxy } from "../../identity";
import { adapters, visionAdapters, type Model, type VisionModelId } from "../../models";
import { integer, readEnvironmentSetting, type SettingsReader } from "../config";
import { abortError, isClientValidationMessage, UpstreamError } from "../failures";
import { SseParser } from "../sse";
import type { Json, NvidiaApiSource, Step } from "../types";

const nvidiaApi = "https://integrate.api.nvidia.com/v1";
const requestsPerMinute = 40;
const minuteMs = 60_000;
const requestsByKey = new Map<bigint, number[]>();

async function* invokeNvidiaEndpoint(
  endpoint: string, includeUsage: boolean,
  name: string, key: string, fingerprint: bigint, payload: Json, signal: AbortSignal,
  settings: SettingsReader = readEnvironmentSetting,
): AsyncGenerator<Step, void, void> {
  const identityHeaders = apiHeaders(name);
  const proxy = apiProxy(name);
  const timeout = new AbortController();
  const controller = AbortSignal.any([signal, timeout.signal]);
  const stallMs = integer(settings("PLAYGROUND_STALL_TIMEOUT"), 300_000);
  let timer: ReturnType<typeof setTimeout> | undefined;
  const arm = (ms: number) => {
    clearTimeout(timer);
    timer = setTimeout(() => timeout.abort(), ms);
  };
  let reader: ReadableStreamDefaultReader<Uint8Array> | undefined;
  let response: Response | undefined;
  const tStart = Date.now();
  try {
    if (signal.aborted) throw abortError(signal);
    for (const [id, requests] of requestsByKey) {
      if (requests[requests.length - 1] <= tStart - minuteMs) requestsByKey.delete(id);
    }
    const requests = requestsByKey.get(fingerprint) ?? [];
    while (requests.length && requests[0] <= tStart - minuteMs) requests.shift();
    if (requests.length >= requestsPerMinute) {
      throw new UpstreamError(429, "A chave da API NVIDIA atingiu o limite local de 40 gerações por minuto.", {
        "retry-after": String(Math.ceil((requests[0] + minuteMs - tStart) / 1000)),
      });
    }
    arm(integer(settings("PLAYGROUND_FIRST_BYTE_TIMEOUT"), 300_000));
    const bodyPayload = includeUsage && !payload.stream_options
      ? { ...payload, stream_options: { include_usage: true } }
      : payload;
    const streaming = payload.stream !== false;
    const init: RequestInit & { proxy?: string } = {
      method: "POST",
      headers: {
        authorization: "Bearer " + key,
        "content-type": "application/json",
        accept: streaming ? "text/event-stream" : "application/json",
        ...identityHeaders,
      },
      body: JSON.stringify(bodyPayload),
      redirect: "error",
      signal: controller,
    };
    if (proxy) init.proxy = proxy;
    requests.push(Date.now());
    requestsByKey.set(fingerprint, requests);
    response = await fetch(endpoint, init);
    const upstreamWaitMs = Date.now() - tStart;
    yield {
      kind: "timing",
      timing: {
        page_mode: "api",
        upstream_wait_ms: upstreamWaitMs,
        http_status: response.status,
      },
    };
    const retryAfter = response.headers.get("retry-after");
    const headers: Record<string, string> = retryAfter === null ? {} : { "retry-after": retryAfter };
    if (!response.ok) throw new UpstreamError(response.status, "A API da NVIDIA recusou a requisição (HTTP " + response.status + ").", headers);
    const contentType = response.headers.get("content-type") ?? "";
    if (contentType.includes("application/json")) {
      const data = await response.json();
      if (data?.error) {
        const msg = String(data.error?.message ?? "A API da NVIDIA retornou erro.");
        throw new UpstreamError(isClientValidationMessage(msg) ? 400 : 502, msg);
      }
      yield { kind: "meta", status: response.status, headers };
      const choice = data?.choices?.[0];
      const text = choice?.message?.content ?? choice?.text ?? "";
      yield {
        kind: "event",
        event: {
          id: data?.id,
          created: data?.created,
          model: data?.model,
          choices: [{ index: 0, delta: { content: text }, finish_reason: choice?.finish_reason ?? "stop" }],
          ...(data?.usage ? { usage: data.usage } : {}),
        },
      };
      return;
    }
    if (!response.body || !contentType.includes("text/event-stream")) {
      throw new UpstreamError(502, "A API da NVIDIA retornou uma resposta fora do formato SSE.");
    }
    const parser = new SseParser();
    const decoder = new TextDecoder();
    reader = response.body.getReader();
    arm(stallMs);
    yield { kind: "meta", status: response.status, headers };
    while (!parser.done) {
      const chunk = await reader.read();
      if (chunk.done) break;
      arm(stallMs);
      for (const event of parser.push(decoder.decode(chunk.value, { stream: true }))) {
        if (event?.error) {
          const msg = typeof event.error?.message === "string" && event.error.message.trim()
            ? event.error.message.trim()
            : "A API da NVIDIA interrompeu o stream com erro.";
          throw new UpstreamError(isClientValidationMessage(msg) ? 400 : 502, msg);
        }
        yield { kind: "event", event };
      }
    }
  } catch (error) {
    if (signal.aborted) throw abortError(signal);
    if (timeout.signal.aborted) throw new UpstreamError(504, "A API da NVIDIA parou de enviar dados.");
    if (error instanceof UpstreamError) throw error;
    throw new UpstreamError(502, "Não foi possível conectar à API da NVIDIA.");
  } finally {
    clearTimeout(timer);
    void (reader ? reader.cancel() : response?.body?.cancel())?.catch(() => {});
  }
}

export async function loadNvidiaApiSources(env = process.env): Promise<NvidiaApiSource[]> {
  const keys = new Set<string>();
  const candidates = Object.keys(env).filter(name => /^NVIDIA_API_KEY(?:_[1-9]\d*)?$/.test(name)).sort();
  const results = await Promise.all(candidates.map(async (name): Promise<NvidiaApiSource | undefined> => {
    const key = env[name]?.trim();
    if (!key || keys.has(key)) return;
    keys.add(key);
    try {
      const headers = apiHeaders(name);
      const proxy = apiProxy(name);
      const init: RequestInit & { proxy?: string } = {
        headers: { authorization: "Bearer " + key, ...headers },
        redirect: "error",
        signal: AbortSignal.timeout(12_000),
      };
      if (proxy) init.proxy = proxy;
      const response = await fetch(nvidiaApi + "/models", init);
      if (!response.ok) {
        void response.body?.cancel().catch(() => {});
        console.error("API NVIDIA: " + name + " não carregada (HTTP " + response.status + ").");
        return;
      }
      const catalog = await response.json();
      const models = (Object.keys(adapters) as Model[]).filter(id => catalog.data?.some((model: Json) => model.id === id));
      if (!models.length) {
        console.error("API NVIDIA: " + name + " não oferece modelos do proxy no catálogo.");
        return;
      }
      const fingerprint = Bun.hash(key);
      return {
        kind: "nvidia-api" as const, account: name, models, fingerprint: fingerprint.toString(36),
        predict: (payload: Json, signal: AbortSignal, settings?: SettingsReader) =>
          invokeNvidiaEndpoint(nvidiaApi + "/chat/completions", true, name, key, fingerprint, payload, signal, settings),
        predictVision: (visionModel: VisionModelId, payload: Json, signal: AbortSignal, settings?: SettingsReader) => {
          const spec = visionAdapters[visionModel];
          const isChat = spec.endpoint === nvidiaApi + "/chat/completions";
          return invokeNvidiaEndpoint(spec.endpoint, isChat, name, key, fingerprint, payload, signal, settings);
        },
      };
    } catch {
      console.error("API NVIDIA: falha ao consultar catálogo para " + name + ".");
    }
  }));
  return results.filter((source): source is NvidiaApiSource => source !== undefined);
}
