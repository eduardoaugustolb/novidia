export class UpstreamError extends Error {
  constructor(public status: number, message: string, public headers: Record<string, string> = {}) {
    super(message);
  }
}

export class ModelCircuitError extends UpstreamError {
  constructor(retryAfter: number) {
    super(503, "O modelo está temporariamente indisponível.", { "retry-after": String(retryAfter) });
  }
}

export function abortError(signal?: AbortSignal): UpstreamError {
  if (signal?.reason instanceof OrchestratorTimeoutError) return signal.reason;
  if (signal?.reason instanceof UpstreamError && signal.reason.status !== 499) return signal.reason;
  return new UpstreamError(499, "O cliente cancelou a requisição.");
}

export class OutputBudgetError extends UpstreamError {
  constructor() {
    super(502, "O GLM atingiu o limite de saída sem gerar texto nem ferramentas. Aumente --glm-min-output-tokens ou compacte a conversa.");
  }
}

export class OrchestratorTimeoutError extends UpstreamError {
  constructor(public timeoutMs: number, public phase: "first_byte" | "stall" = "first_byte") {
    super(
      504,
      phase === "first_byte"
        ? `O modelo excedeu a janela de resposta do orquestrador (${timeoutMs} ms).`
        : `O modelo parou de responder dentro do prazo do orquestrador (${timeoutMs} ms).`,
    );
  }
}

export class BusyError extends Error {
  constructor(public retryAfter: number, message = "O Playground está ocupado.") {
    super(message);
  }
}

export type Failure = "captcha" | "rate_limit" | "consent" | "auth" | "client" | "browser" | "stall" | "server";

/** Cada tentativa cunha um token de captcha novo, logo o custo não é zero. */
export const defaults: Record<Failure, { tries: number; base: number; cooldown429?: number }> = {
  captcha: { tries: 3, base: 0 },        // token inválido/expirado: página nova, sem espera
  // O 529 é a plataforma congestionada; esperar 8 s e depois 16 s castiga o cliente.
  rate_limit: { tries: 4, base: 2_000, cooldown429: 60_000 },
  stall: { tries: 2, base: 1_000 },
  browser: { tries: 4, base: 2_000 },
  server: { tries: 3, base: 1_500 },
  consent: { tries: 2, base: 1_000 },
  auth: { tries: 0, base: 0 },
  client: { tries: 1, base: 0 },         // 4xx que não é captcha/rate limit: repetir não ajuda
};

export function extractMaxImagesLimit(message: string): number | undefined {
  const match = /\bAt most (\d+) image(?:\(s\)|s)? may be provided in one prompt\b/i.exec(message);
  if (!match) return undefined;
  const limit = Number(match[1]);
  return Number.isSafeInteger(limit) && limit >= 0 ? limit : undefined;
}

export function isClientValidationMessage(message: string): boolean {
  return extractMaxImagesLimit(message) !== undefined;
}

export function classify(error: unknown): Failure {
  if (error instanceof OrchestratorTimeoutError) return "stall";
  const status = error instanceof UpstreamError ? error.status : 0;
  const message = error instanceof Error ? error.message : String(error);
  if (/captcha|token is invalid/i.test(message)) return "captcha";
  if (status === 429 || status === 529 || /rate.?limit|too many|queue/i.test(message)) return "rate_limit";
  if (status === 401 || status === 403) return "auth";
  if (/Aviso de uso pendente|aviso de privacidade|Acknowledge/i.test(message)) return "consent";
  if (/parou de enviar|não iniciou a geração|Timeout/i.test(message)) return "stall";
  if (/interrompeu|Target closed|has been closed|crash|browser|Navegador indisponível/i.test(message)) return "browser";
  if ((status >= 400 && status < 500) || isClientValidationMessage(message)) return "client";
  return "server";
}

export function sleep(ms: number, signal?: AbortSignal) {
  return new Promise<void>((resolve, reject) => {
    if (signal?.aborted) {
      reject(abortError(signal));
      return;
    }
    const done = () => {
      if (timer) clearTimeout(timer);
      signal?.removeEventListener("abort", onAbort);
      resolve();
    };
    const onAbort = () => {
      if (timer) clearTimeout(timer);
      signal?.removeEventListener("abort", onAbort);
      reject(abortError(signal));
    };
    const timer = ms > 0 ? setTimeout(done, ms) : undefined;
    signal?.addEventListener("abort", onAbort, { once: true });
    if (ms <= 0) done();
  });
}

export function retryDelay(attempt: number, base: number, error: unknown, fallback = 0) {
  const header = error instanceof UpstreamError ? error.headers["retry-after"]?.trim() : undefined;
  const suggested = header
    ? (/^\d+$/.test(header) ? Number(header) * 1_000 : new Date(header).getTime() - Date.now())
    : NaN;
  if (error instanceof UpstreamError && error.status === 429 && Number.isFinite(suggested)) {
    return Math.max(0, suggested, base);
  }
  if (!base) return 0;
  if (fallback) return fallback;
  const exponential = base * 2 ** (attempt - 1);
  return Math.min(60_000, Math.max(Number.isFinite(suggested) ? suggested : 0, exponential)) * (1 + Math.random() * 0.25);
}
