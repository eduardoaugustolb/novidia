import { expect, test } from "bun:test";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { chromium, type BrowserContext } from "playwright";
import { openDashboardState } from "../src/dashboard-state";
import { createHandler, type Dashboard, type NvidiaApiSource, type Step } from "../src/http";
import { parseModelMetadata } from "../src/model-metadata";
import { allModels, allVisionModels, isVisionModelId, type AnyModel, type VisionModelId } from "../src/models";
import { claudeRequest } from "../src/proxy/protocol";
import { createVisionManager, SAMPLE_BENCHMARK_IMAGE_DATA_URL } from "../src/proxy/vision";

const repoRoot = resolve(import.meta.dir, "..");

const origin = "http://localhost";
const smallImageDataUrl = SAMPLE_BENCHMARK_IMAGE_DATA_URL;
const largeImageDataUrl = "data:image/png;base64," + "A".repeat(190_000);

function makeDashboard(directory = ""): { dashboard: Dashboard; state: ReturnType<typeof openDashboardState> } {
  const state = openDashboardState(":memory:");
  const dashboard: Dashboard = {
    directory,
    state,
    list: async () => [],
    source: id => ({ account: id, launch: async () => ({} as BrowserContext) }),
    async perform() { return {}; },
  };
  return { dashboard, state };
}

function sseReply(text: string): Step[] {
  return [
    { kind: "meta", status: 200, headers: { "content-type": "text/event-stream" } },
    { kind: "event", event: { id: "c1", choices: [{ index: 0, delta: { content: text } }] } },
    { kind: "event", event: { id: "c1", choices: [{ index: 0, delta: {}, finish_reason: "stop" }] } },
  ];
}

test("parseModelMetadata extrai contextLength, parameters, inputModalities e supportsVision", () => {
  const rscTextOnly = '<script>self.__next_f.push('
    + JSON.stringify([1, JSON.stringify({
      specifications: {
        contextLength: 131072,
        parameters: "32B",
        inputModalities: ["Text"],
        outputModalities: ["Text"],
      },
    })])
    + ')</script>';
  expect(parseModelMetadata(rscTextOnly)).toEqual({
    contextLength: 131072,
    parameters: "32B",
    inputModalities: ["Text"],
    outputModalities: ["Text"],
    supportsVision: false,
  });

  const multimodal = '{"specifications":{"contextLength":1048576,"parameters":"2.8T","inputModalities":["Text","Image"],"outputModalities":["Text"]}}';
  expect(parseModelMetadata(multimodal)).toEqual({
    contextLength: 1048576,
    parameters: "2.8T",
    inputModalities: ["Text", "Image"],
    outputModalities: ["Text"],
    supportsVision: true,
  });

  const legacyOnlyContext = '<script>self.__next_f.push('
    + JSON.stringify([1, JSON.stringify({ specifications: { contextLength: 262144 } })])
    + ')</script>';
  expect(parseModelMetadata(legacyOnlyContext)).toEqual({
    contextLength: 262144,
  });
});

test("claudeRequest traduz blocos image (base64, url e tool_result) mantendo payloads de texto", () => {
  const plain = claudeRequest({
    model: "z-ai/glm-5.3-flash",
    messages: [{ role: "user", content: [{ type: "text", text: "Olá" }] }],
  });
  expect(plain.messages).toEqual([{ role: "user", content: "Olá" }]);

  const withImage = claudeRequest({
    model: "z-ai/glm-5.3-flash",
    messages: [{
      role: "user",
      content: [
        { type: "text", text: "Leia a tela" },
        { type: "image", source: { type: "base64", media_type: "image/png", data: "iVBORw0KGgo=" } },
        { type: "image", source: { type: "url", url: "https://example.com/a.jpg" } },
      ],
    }],
  });
  expect(withImage.messages).toEqual([{
    role: "user",
    content: [
      { type: "text", text: "Leia a tela" },
      { type: "image_url", image_url: { url: "data:image/png;base64,iVBORw0KGgo=" } },
      { type: "image_url", image_url: { url: "https://example.com/a.jpg" } },
    ],
  }]);

  const withToolImage = claudeRequest({
    model: "z-ai/glm-5.3-flash",
    messages: [
      { role: "user", content: "Capture" },
      { role: "assistant", content: [{ type: "tool_use", id: "t1", name: "shot", input: {} }] },
      {
        role: "user",
        content: [{
          type: "tool_result",
          tool_use_id: "t1",
          content: [
            { type: "text", text: "ok" },
            { type: "image", source: { type: "base64", media_type: "image/jpeg", data: "/9j/" } },
          ],
        }],
      },
    ],
  });
  expect(withToolImage.messages).toEqual([
    { role: "user", content: "Capture" },
    { role: "assistant", content: null, tool_calls: [{ id: "t1", type: "function", function: { name: "shot", arguments: "{}" } }] },
    { role: "tool", tool_call_id: "t1", content: "ok" },
    { role: "user", content: [{ type: "text", text: "Imagens retornadas pela ferramenta:" }, { type: "image_url", image_url: { url: "data:image/jpeg;base64,/9j/" } }] },
  ]);
});

test("rodízio inteligente por latência escolhe o modelo mais rápido, faz failover e ignora PaliGemma >180KB", async () => {
  const { state } = makeDashboard();
  let nowMs = 1_000_000;
  const calls: { model: VisionModelId; payload: any }[] = [];
  let failPaliGemma = false;

  try {
    const manager = createVisionManager({
      state,
      now: () => nowMs,
      initialConfig: { strategy: "fastest", exploreEvery: 0, cacheEnabled: false, circuitBreakerFailures: 2 },
      invoke: async (model, payload) => {
        calls.push({ model, payload });
        if (model === "google/paligemma") {
          if (failPaliGemma) throw new Error("Upstream 503");
          nowMs += 80;
          return { text: "Descrição rápida do PaliGemma", ttftMs: 35, durationMs: 80, account: "NVIDIA_API_KEY", transport: "nvidia-api" };
        }
        if (model === "nvidia/nemotron-3-nano-omni-30b-a3b-reasoning") {
          nowMs += 420;
          return { text: "Descrição detalhada do Nemotron", ttftMs: 180, durationMs: 420, account: "pg1", transport: "playground" };
        }
        nowMs += 600;
        return { text: "Descrição detalhada do Mistral", ttftMs: 240, durationMs: 600, account: "pg1", transport: "playground" };
      },
    });

    // Sonda inicial mede todos os modelos de visão (PaliGemma 80ms, Nemotron 420ms, Mistral 600ms).
    const probed = [];
    for (let i = 0; i < allVisionModels.length; i++) {
      probed.push(await manager.describeSingleImage(smallImageDataUrl, "O que há?", new AbortController().signal, { targetModel: "z-ai/glm-5.3-flash" }));
    }
    expect(new Set(probed.map(item => item.visionModel))).toEqual(new Set(allVisionModels));

    // Com ambos medidos e estratégia "fastest", PaliGemma (80ms) vence as próximas chamadas.
    const third = await manager.describeSingleImage(smallImageDataUrl, "Tela", new AbortController().signal);
    expect(third.visionModel).toBe("google/paligemma");
    expect(calls.at(-1)?.payload.messages[0].content[1].image_url).toBe(smallImageDataUrl);

    // Imagem > 180KB base64 pula PaliGemma diretamente para Nemotron sem desperdiçar requisição.
    const countBeforeLarge = calls.length;
    const large = await manager.describeSingleImage(largeImageDataUrl, "Grande", new AbortController().signal);
    expect(large.visionModel).toBe("nvidia/nemotron-3-nano-omni-30b-a3b-reasoning");
    expect(calls.length).toBe(countBeforeLarge + 1);
    expect(calls.at(-1)?.payload.messages[0].content[1].image_url).toEqual({ url: largeImageDataUrl });

    // Se PaliGemma falhar, faz failover transparente para Nemotron e abre circuito após 2 falhas.
    failPaliGemma = true;
    const failover1 = await manager.describeSingleImage(smallImageDataUrl, "Retry 1", new AbortController().signal);
    expect(failover1.visionModel).toBe("nvidia/nemotron-3-nano-omni-30b-a3b-reasoning");
    const failover2 = await manager.describeSingleImage(smallImageDataUrl, "Retry 2", new AbortController().signal);
    expect(failover2.visionModel).toBe("nvidia/nemotron-3-nano-omni-30b-a3b-reasoning");

    const snap = manager.snapshot();
    const pali = snap.vision_models.find(m => m.model === "google/paligemma")!;
    expect(pali.circuit).toBe("open");
    expect(snap.summary.failovers).toBeGreaterThanOrEqual(2);
  } finally {
    state.close();
  }
});

test("ponte de visão descreve imagens automaticamente para modelos sem visão nos details da NVIDIA (OpenAI e Claude) e usa cache", async () => {
  const originalFetch = globalThis.fetch;
  globalThis.fetch = Object.assign(async (url: string | URL | Request) => {
    const target = String(url);
    const supportsImg = target.includes("kimi");
    return new Response('<script>self.__next_f.push('
      + JSON.stringify([1, JSON.stringify({
        specifications: {
          contextLength: 262144,
          parameters: "320B",
          inputModalities: supportsImg ? ["Text", "Image"] : ["Text"],
          outputModalities: ["Text"],
        },
      })])
      + ')</script>');
  }, { preconnect: originalFetch.preconnect });

  const { dashboard, state } = makeDashboard();
  const chatCalls: { model: AnyModel; payload: any }[] = [];
  const visionCalls: { model: VisionModelId; payload: any }[] = [];

  const apiSource: NvidiaApiSource = {
    kind: "nvidia-api",
    account: "NVIDIA_API_KEY",
    models: [...allModels],
    fingerprint: "k1",
    async *predict(payload) {
      chatCalls.push({ model: payload.model, payload });
      yield* sseReply("Resposta do modelo alvo");
    },
    async *predictVision(visionModel, payload) {
      visionCalls.push({ model: visionModel, payload });
      yield* sseReply("Captura mostra erro HTTP 500 na linha 12");
    },
  };

  try {
    const handler = createHandler(
      [{ account: "pg1", launch: async () => ({} as BrowserContext) }, apiSource],
      async function* (_ctx, model, payload) {
        if (isVisionModelId(model)) {
          visionCalls.push({ model, payload });
          yield* sseReply("Captura via Playground: erro HTTP 500");
          return;
        }
        chatCalls.push({ model, payload });
        yield* sseReply("Resposta Playground");
      },
      { vision: { exploreEvery: 0 } },
      dashboard,
    );

    // 1. Modelo sem visão nos details (glm-5.3-flash -> inputModalities: ["Text"]) via Anthropic /v1/messages (streaming).
    const claudeStreamRes = await handler(new Request(origin + "/v1/messages", {
      method: "POST",
      body: JSON.stringify({
        model: "z-ai/glm-5.3-flash",
        stream: true,
        messages: [{
          role: "user",
          content: [
            { type: "text", text: "Qual erro aparece?" },
            { type: "image", source: { type: "base64", media_type: "image/png", data: smallImageDataUrl.split(",")[1] } },
          ],
        }],
      }),
    }));
    expect(claudeStreamRes.status).toBe(200);
    const wire = await claudeStreamRes.text();
    expect(wire).toContain("Resposta Playground");
    expect(visionCalls).toHaveLength(1);
    expect(typeof chatCalls[0]!.payload.messages[0].content).toBe("string");
    expect(chatCalls[0]!.payload.messages[0].content).toContain("Qual erro aparece?");
    expect(chatCalls[0]!.payload.messages[0].content).toContain("Captura mostra erro HTTP 500 na linha 12");

    // 2. Segunda chamada com a mesma imagem reutiliza o cache em 0ms (sem nova chamada VLM).
    const repeatRes = await handler(new Request(origin + "/v1/chat/completions", {
      method: "POST",
      body: JSON.stringify({
        model: "z-ai/glm-5.3-flash",
        messages: [{
          role: "user",
          content: [
            { type: "text", text: "Qual erro aparece?" },
            { type: "image_url", image_url: { url: smallImageDataUrl } },
          ],
        }],
      }),
    }));
    expect(repeatRes.status).toBe(200);
    expect(visionCalls).toHaveLength(1);
    const visionSnap = await (await handler(new Request(origin + "/dashboard/vision"))).json();
    expect(visionSnap.summary.cache_hits).toBe(1);

    // 3. Modelo com visão nativa nos details (kimi -> ["Text", "Image"]) passa image_url direto em modo "auto".
    const nativeRes = await handler(new Request(origin + "/v1/chat/completions", {
      method: "POST",
      body: JSON.stringify({
        model: "moonshotai/kimi-k3.1-pro",
        messages: [{
          role: "user",
          content: [
            { type: "text", text: "Descreva" },
            { type: "image_url", image_url: { url: smallImageDataUrl } },
          ],
        }],
      }),
    }));
    expect(nativeRes.status).toBe(200);
    expect(visionCalls).toHaveLength(1);
    expect(Array.isArray(chatCalls.at(-1)!.payload.messages[0].content)).toBe(true);
    expect(chatCalls.at(-1)!.payload.messages[0].content[1]).toEqual({
      type: "image_url",
      image_url: { url: smallImageDataUrl },
    });

    // 4. A política bridge respeita o suporte nativo declarado nos metadados.
    const cfgRes = await handler(new Request(origin + "/dashboard/vision", {
      method: "POST",
      headers: { origin, "content-type": "application/json" },
      body: JSON.stringify({
        action: "configure",
        config: { modelOverrides: { "moonshotai/kimi-k3.1-pro": "bridge" }, cacheEnabled: false },
      }),
    }));
    expect(cfgRes.status).toBe(200);
    const forcedRes = await handler(new Request(origin + "/v1/chat/completions", {
      method: "POST",
      body: JSON.stringify({
        model: "moonshotai/kimi-k3.1-pro",
        messages: [{
          role: "user",
          content: [
            { type: "text", text: "Novo contexto" },
            { type: "image_url", image_url: { url: smallImageDataUrl } },
          ],
        }],
      }),
    }));
    expect(forcedRes.status).toBe(200);
    expect(visionCalls).toHaveLength(1);
    expect(Array.isArray(chatCalls.at(-1)!.payload.messages[0].content)).toBe(true);

    // /v1/models expõe metadados extraídos e política efetiva de visão.
    const modelsList = await (await handler(new Request(origin + "/v1/models"))).json();
    expect(modelsList.data).toContainEqual(expect.objectContaining({
      id: "z-ai/glm-5.3-flash",
      parameters: "320B",
      input_modalities: ["Text"],
      supports_vision: false,
      vision_effective: "bridge",
    }));
    expect(modelsList.data).toContainEqual(expect.objectContaining({
      id: "moonshotai/kimi-k3.1-pro",
      supports_vision: true,
      vision_policy: "bridge",
      vision_effective: "native",
    }));

    // 5. Sem API key (somente Playground), Nemotron atende pelo Playground.
    const pgOnlyHandler = createHandler(
      { account: "pg-only", launch: async () => ({} as BrowserContext) },
      async function* (_ctx, model) {
        if (model === "nvidia/nemotron-3-nano-omni-30b-a3b-reasoning") {
          yield* sseReply("Descrição via Playground Nemotron");
          return;
        }
        yield* sseReply("Resposta final Playground");
      },
      { vision: { cacheEnabled: false } },
    );
    const pgOnlyRes = await pgOnlyHandler(new Request(origin + "/v1/chat/completions", {
      method: "POST",
      body: JSON.stringify({
        model: "z-ai/glm-5.3-flash",
        messages: [{
          role: "user",
          content: [
            { type: "text", text: "Descreva" },
            { type: "image_url", image_url: { url: smallImageDataUrl } },
          ],
        }],
      }),
    }));
    expect(pgOnlyRes.status).toBe(200);
    expect((await pgOnlyRes.json()).choices[0].message.content).toBe("Resposta final Playground");
  } finally {
    globalThis.fetch = originalFetch;
    state.close();
  }
});

test("endpoints /dashboard/vision, SSE /dashboard/vision/stream, benchmark, persistência e cancelamento", async () => {
  const { dashboard, state } = makeDashboard();
  const originalFetch = globalThis.fetch;
  globalThis.fetch = Object.assign(async () => new Response(
    '<script>self.__next_f.push('
    + JSON.stringify([1, JSON.stringify({ specifications: { inputModalities: ["Text"] } })])
    + ')</script>',
  ), { preconnect: originalFetch.preconnect });
  let abortedVision = false;
  const visionStarted = Promise.withResolvers<void>();
  const visionHold = Promise.withResolvers<void>();

  const apiSource: NvidiaApiSource = {
    kind: "nvidia-api",
    account: "NVIDIA_API_KEY",
    models: [...allModels],
    fingerprint: "k-sse",
    async *predict(payload) {
      yield* sseReply("ok:" + payload.model);
    },
    async *predictVision(_visionModel, _payload, signal) {
      signal.addEventListener("abort", () => { abortedVision = true; }, { once: true });
      visionStarted.resolve();
      await Promise.race([
        visionHold.promise,
        new Promise<void>(resolve => signal.addEventListener("abort", () => resolve(), { once: true })),
      ]);
      if (signal.aborted) throw new DOMException("Aborted", "AbortError");
      yield* sseReply("imagem analisada");
    },
  };

  try {
    const handler = createHandler(apiSource, undefined, { vision: { cacheEnabled: false } }, dashboard);

    // CSRF em POST /dashboard/vision
    const cross = await handler(new Request(origin + "/dashboard/vision", {
      method: "POST",
      headers: { origin: "https://outro.example", "content-type": "application/json" },
      body: JSON.stringify({ action: "reset_metrics" }),
    }));
    expect(cross.status).toBe(403);

    // Abre stream SSE /dashboard/vision/stream
    const streamController = new AbortController();
    const sseRes = await handler(new Request(origin + "/dashboard/vision/stream", {
      signal: streamController.signal,
    }));
    expect(sseRes.status).toBe(200);
    expect(sseRes.headers.get("content-type")).toContain("text/event-stream");
    const reader = sseRes.body!.getReader();
    const decoder = new TextDecoder();

    const firstChunk = decoder.decode((await reader.read()).value);
    expect(firstChunk).toContain("event: snapshot");
    expect(firstChunk).toContain('"strategy":"fastest"');

    // Alteração via POST reflete imediatamente no stream SSE em tempo real
    const cfgRes = await handler(new Request(origin + "/dashboard/vision", {
      method: "POST",
      headers: { origin, "content-type": "application/json" },
      body: JSON.stringify({
        action: "configure",
        config: {
          strategy: "round_robin",
          nemotronReasoningBudget: 512,
          modelOverrides: { "z-ai/glm-5.3-flash": "bridge" },
        },
      }),
    }));
    expect(cfgRes.status).toBe(200);

    const liveUpdateChunk = decoder.decode((await reader.read()).value);
    expect(liveUpdateChunk).toContain('"strategy":"round_robin"');
    expect(liveUpdateChunk).toContain('"nemotronReasoningBudget":512');

    // Cancela geração streaming enquanto modelo de visão ainda está executando
    const clientAbort = new AbortController();
    const pendingChat = await handler(new Request(origin + "/v1/chat/completions", {
      method: "POST",
      signal: clientAbort.signal,
      body: JSON.stringify({
        model: "z-ai/glm-5.3-flash",
        stream: true,
        messages: [{
          role: "user",
          content: [
            { type: "text", text: "Veja" },
            { type: "image_url", image_url: { url: smallImageDataUrl } },
          ],
        }],
      }),
    }));
    await visionStarted.promise;
    clientAbort.abort();
    await pendingChat.body?.cancel();
    await Bun.sleep(10);
    expect(abortedVision).toBe(true);
    visionHold.resolve();

    // Benchmark e fallback via /dashboard/accounts
    const benchRes = await handler(new Request(origin + "/dashboard/accounts", {
      method: "POST",
      headers: { origin, "content-type": "application/json" },
      body: JSON.stringify({ action: "vision", payload: { action: "benchmark" } }),
    }));
    expect(benchRes.status).toBe(200);
    const benchJson = await benchRes.json();
    expect(benchJson.results.every((r: any) => r.ok)).toBe(true);

    streamController.abort();
    await reader.cancel();

    // Persistência SQLite: nova instância restaura config e outcomes.
    const restored = createVisionManager({ state });
    expect(restored.getConfig().strategy).toBe("round_robin");
    expect(restored.getConfig().nemotronReasoningBudget).toBe(512);
    expect(restored.snapshot().summary.total_calls).toBeGreaterThanOrEqual(1);
  } finally {
    globalThis.fetch = originalFetch;
    state.close();
  }
});

test("dashboard Visão atualiza em tempo real via SSE e permite editar política e estratégia no Chromium", async () => {
  const build = Bun.spawnSync(["bun", "run", "dashboard:build"], { cwd: repoRoot, stderr: "pipe" });
  expect(build.exitCode).toBe(0);

  const distDir = join(repoRoot, "dashboard", "dist");
  const { dashboard, state } = makeDashboard(distDir);
  const originalFetch = globalThis.fetch;
  globalThis.fetch = Object.assign(async (url: string | URL | Request, init?: RequestInit) => {
    const target = String(url);
    if (target.startsWith("https://build.nvidia.com/")) {
      return new Response('<script>self.__next_f.push('
        + JSON.stringify([1, JSON.stringify({
          specifications: {
            contextLength: 262144,
            parameters: "320B",
            inputModalities: target.includes("glm") ? ["Text"] : ["Text", "Image"],
            outputModalities: ["Text"],
          },
        })])
        + ')</script>');
    }
    return originalFetch(url, init);
  }, { preconnect: originalFetch.preconnect });

  const apiSource: NvidiaApiSource = {
    kind: "nvidia-api",
    account: "NVIDIA_API_KEY",
    models: [...allModels],
    fingerprint: "k-ui",
    async *predict() {
      yield* sseReply("Resposta com contexto visual");
    },
    async *predictVision() {
      yield* sseReply("Descrição gerada no teste");
    },
  };

  const handler = createHandler(apiSource, undefined, { vision: { exploreEvery: 0, cacheEnabled: false } }, dashboard);
  const server = Bun.serve({ hostname: "127.0.0.1", port: 0, fetch: handler });
  const browser = await chromium.launch({ executablePath: process.env.CHROMIUM_PATH || Bun.which("chromium") || undefined });
  try {
    const page = await browser.newPage();
    await page.goto(server.url.href + "#vision", { waitUntil: "domcontentloaded" });
    await page.locator("#vision-live-badge").waitFor({ state: "visible" });
    await page.waitForFunction(() => {
      const badge = document.getElementById("vision-live-badge");
      return badge?.textContent?.includes("Tempo real");
    }, undefined, { timeout: 5_000 });

    // Alterna estratégia via botão primitivo e confere persistência em tempo real
    await page.getByRole("button", { name: "Rodízio alternado" }).click();
    await page.waitForFunction(() =>
      document.querySelector('[data-vision-strategy="round_robin"]')?.getAttribute("aria-pressed") === "true",
    );

    // Envia requisição externa com imagem para modelo sem visão e valida reflexão em tempo real no dashboard sem reload
    const apiRes = await originalFetch(server.url.href + "v1/chat/completions", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({
        model: "z-ai/glm-5.3-flash",
        messages: [{
          role: "user",
          content: [
            { type: "text", text: "Analise" },
            { type: "image_url", image_url: { url: smallImageDataUrl } },
          ],
        }],
      }),
    });
    expect(apiRes.status).toBe(200);

    await page.waitForFunction(() => {
      const rows = document.querySelectorAll("#vision-recent-table tbody tr");
      return rows.length >= 1 && rows[0]?.textContent?.includes("z-ai/glm-5.3-flash");
    }, undefined, { timeout: 5_000 });
  } finally {
    await browser.close();
    await server.stop(true);
    globalThis.fetch = originalFetch;
    state.close();
  }
}, 25_000);

test("MiniMax mantém as oito imagens mais recentes sem acionar a ponte", async () => {
  const originalFetch = globalThis.fetch;
  globalThis.fetch = Object.assign(async () => new Response(
    '<script>self.__next_f.push('
    + JSON.stringify([1, JSON.stringify({
      specifications: {
        contextLength: 262144,
        parameters: "320B",
        inputModalities: ["Text", "Image"],
        outputModalities: ["Text"],
      },
    })])
    + ')</script>',
  ), { preconnect: originalFetch.preconnect });

  const { dashboard, state } = makeDashboard();
  const visionCalls: number[] = [];
  const chatCalls: Array<{ model: string; messages: any[] }> = [];
  try {
    const handler = createHandler(
      [{ account: "dinomar", launch: async () => ({} as BrowserContext) }],
      async function* (_ctx, reqModel, payload) {
        if (isVisionModelId(reqModel)) {
          visionCalls.push(visionCalls.length + 1);
          yield* sseReply(`Descrição ${visionCalls.length}`);
          return;
        }
        chatCalls.push({ model: reqModel, messages: payload.messages });
        yield* sseReply("OK minimax");
      },
      { vision: { exploreEvery: 0, cacheEnabled: false } },
      dashboard,
    );

    const images = Array.from({ length: 15 }, (_, idx) => ({
      type: "image_url",
      image_url: { url: `https://example.com/img-${idx + 1}.png` },
    }));
    const res = await handler(new Request(origin + "/v1/chat/completions", {
      method: "POST",
      body: JSON.stringify({
        model: "minimaxai/minimax-m3.1-flash",
        messages: [
          { role: "user", content: [{ type: "text", text: "Histórico" }, ...images.slice(0, 10)] },
          { role: "assistant", tool_calls: ["read", "list"].map(id => ({
            id, type: "function", function: { name: id, arguments: "{}" },
          })) },
          { role: "tool", tool_call_id: "read", content: [{ type: "text", text: "Capturas" }, ...images.slice(10)] },
          { role: "tool", tool_call_id: "list", content: "Arquivos listados." },
        ],
      }),
    }));

    expect(res.status).toBe(200);
    expect(visionCalls).toHaveLength(0);
    expect(chatCalls).toHaveLength(1);
    const messages = chatCalls[0]!.messages;
    expect(messages[0].content[0]).toEqual({ type: "text", text: "Histórico" });
    expect(messages[0].content.slice(1, 8)).toEqual(Array(7).fill({
      type: "text", text: "[Imagem anterior omitida pelo limite de imagens do MiniMax]",
    }));
    expect(messages[0].content.slice(8)).toEqual(images.slice(7, 10));
    expect(messages[1].tool_calls.map((call: { id: string }) => call.id)).toEqual(["read", "list"]);
    expect(messages.slice(2)).toEqual([
      { role: "tool", tool_call_id: "read", content: "Capturas" },
      { role: "tool", tool_call_id: "list", content: "Arquivos listados." },
      { role: "user", content: [{ type: "text", text: "Imagens retornadas pelas ferramentas:" }, ...images.slice(10)] },
    ]);
  } finally {
    globalThis.fetch = originalFetch;
    state.close();
  }
});

test("devolve o erro de limite de imagens de um modelo com visão nativa", async () => {
  const originalFetch = globalThis.fetch;
  globalThis.fetch = Object.assign(async () => new Response(
    '<script>self.__next_f.push('
    + JSON.stringify([1, JSON.stringify({
      specifications: {
        contextLength: 262144,
        parameters: "320B",
        inputModalities: ["Text", "Image"],
        outputModalities: ["Text"],
      },
    })])
    + ')</script>',
  ), { preconnect: originalFetch.preconnect });

  const { dashboard, state } = makeDashboard();
  const attemptsByAccount: string[] = [];
  const visionCalls: string[] = [];
  try {
    const handler = createHandler(
      [
        { account: "dinomar", launch: async () => ({ account: "dinomar" } as unknown as BrowserContext) },
        { account: "dudx", launch: async () => ({ account: "dudx" } as unknown as BrowserContext) },
      ],
      async function* (ctx, reqModel, payload) {
        if (isVisionModelId(reqModel)) {
          visionCalls.push(reqModel);
          yield* sseReply("Descrição automática");
          return;
        }
        attemptsByAccount.push((ctx as unknown as { account: string }).account);
        const imageCount = (payload.messages as any[]).reduce((acc, m) => (
          acc + (Array.isArray(m.content) ? m.content.filter((p: any) => p.type === "image_url").length : 0)
        ), 0);
        if (imageCount > 3) {
          yield { kind: "meta", status: 200, headers: { "content-type": "text/event-stream" } };
          yield { kind: "event", event: { error: { message: "At most 3 image(s) may be provided in one prompt" } } };
          return;
        }
        yield* sseReply("OK após ajuste");
      },
      { vision: { exploreEvery: 0, cacheEnabled: false } },
      dashboard,
    );

    const makeBody = (label: string) => JSON.stringify({
      model: "moonshotai/kimi-k3.1-pro",
      messages: [{
        role: "user",
        content: [
          { type: "text", text: label },
          ...Array.from({ length: 5 }, (_, idx) => ({
            type: "image_url",
            image_url: { url: `https://example.com/k-${idx + 1}.png` },
          })),
        ],
      }],
    });

    const firstRes = await handler(new Request(origin + "/v1/chat/completions", {
      method: "POST",
      body: makeBody("Primeira"),
    }));
    expect(firstRes.status).toBe(400);
    expect(await firstRes.text()).toContain("At most 3 image(s)");
    expect(attemptsByAccount).toHaveLength(1);

    const streamRes = await handler(new Request(origin + "/v1/chat/completions", {
      method: "POST",
      body: JSON.stringify({ ...JSON.parse(makeBody("Streaming")), stream: true }),
    }));
    const wire = await streamRes.text();
    expect(wire).toContain("At most 3 image(s)");
    expect(wire).toContain("[DONE]");
    expect(attemptsByAccount).toHaveLength(2);
    expect(visionCalls).toHaveLength(0);
  } finally {
    globalThis.fetch = originalFetch;
    state.close();
  }
});

test("minimaxai/minimax-m3.1-flash e mistralai/mistral-large-4-1t-a52b mantêm imagens nativas mesmo sem inputModalities Image no HTML", async () => {
  const originalFetch = globalThis.fetch;
  globalThis.fetch = Object.assign(async () => new Response(
    '<script>self.__next_f.push('
    + JSON.stringify([1, JSON.stringify({
      specifications: {
        contextLength: 262144,
        parameters: "320B",
        inputModalities: ["Text"],
        outputModalities: ["Text"],
      },
    })])
    + ')</script>',
  ), { preconnect: originalFetch.preconnect });

  const { dashboard, state } = makeDashboard();
  let visionCalls = 0;
  const chatCalls: Array<{ model: string; messages: any[] }> = [];
  try {
    const handler = createHandler(
      [{ account: "dinomar", launch: async () => ({} as BrowserContext) }],
      async function* (_ctx, reqModel, payload) {
        if (reqModel === "google/paligemma" || reqModel === "nvidia/nemotron-3-nano-omni-30b-a3b-reasoning") {
          visionCalls += 1;
          yield* sseReply("Descrição");
          return;
        }
        chatCalls.push({ model: reqModel, messages: payload.messages });
        yield* sseReply("OK nativo");
      },
      { vision: { exploreEvery: 0, cacheEnabled: false } },
      dashboard,
    );

    for (const targetModel of ["minimaxai/minimax-m3.1-flash", "mistralai/mistral-large-4-1t-a52b"] as const) {
      const res = await handler(new Request(origin + "/v1/chat/completions", {
        method: "POST",
        body: JSON.stringify({
          model: targetModel,
          messages: [{
            role: "user",
            content: [
              { type: "text", text: "Descreva" },
              { type: "image_url", image_url: { url: "https://example.com/foto.png" } },
            ],
          }],
        }),
      }));
      expect(res.status).toBe(200);
    }

    expect(visionCalls).toBe(0);
    expect(chatCalls).toHaveLength(2);
    for (const call of chatCalls) {
      expect(call.messages[0].content.some((part: any) => part.type === "image_url")).toBe(true);
    }
  } finally {
    globalThis.fetch = originalFetch;
    state.close();
  }
});
