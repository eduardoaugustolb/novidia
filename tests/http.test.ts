import { expect, test } from "bun:test";
import type { BrowserContext } from "playwright";
import { createHandler, parseKeysFile, planKeySync, warmPage, type Dashboard, type KeyInventory, type NvidiaApiSource, type Step } from "../backend/http";
import { adapters } from "../backend/models";
import { UpstreamError } from "../backend/proxy/failures";
import { identityVariant, resetIdentityVariant } from "../backend/identity";

const model = "minimaxai/minimax-m3.1-flash";

/** Constrói um `predict` falso a partir de uma lista de tentativas. */
function stub(attempts: Step[][]): { predict: any; calls: any[] } {
  const calls: any[] = [];
  let index = 0;
  return {
    calls,
    predict: async function* (_context: BrowserContext, selected: string, payload: any) {
      calls.push({ selected, payload });
      const steps = attempts[Math.min(index++, attempts.length - 1)] ?? [];
      for (const step of steps) yield step;
    },
  };
}

function sse(chunks: any[]): Step[] {
  return [
    { kind: "meta", status: 200, headers: { "content-type": "text/event-stream" } },
    ...chunks.map(event => ({ kind: "event", event }) as Step),
  ];
}

const post = (handler: (request: Request) => Promise<Response>, path: string, payload: object) =>
  handler(new Request("http://localhost/v1/" + path, { method: "POST", body: JSON.stringify({ model, ...payload }) }));

test("aplica a janela em cache ao payload NVIDIA sem buscar metadados durante a geração", async () => {
  const originalFetch = globalThis.fetch;
  let fetches = 0;
  globalThis.fetch = Object.assign(async () => {
    fetches++;
    return new Response('{"specifications":{"contextLength":16000}}');
  }, originalFetch);
  try {
    const { predict, calls } = stub([sse([
      { choices: [{ index: 0, delta: { content: "OK" }, finish_reason: "stop" }] },
    ])]);
    const handler = createHandler({} as BrowserContext, predict);
    const catalog = await handler(new Request("http://localhost/v1/models"));
    expect(catalog.status).toBe(200);
    const warmedFetches = fetches;
    expect(warmedFetches).toBeGreaterThan(0);
    const messages = [
      { role: "user", content: "Objetivo" },
      { role: "assistant", content: "x".repeat(50_000) },
      ...Array.from({ length: 8 }, (_, i) => ({ role: "assistant", content: `Passo ${i}` })),
      { role: "user", content: "Valide o resultado." },
    ];
    const response = await post(handler, "chat/completions", { messages, max_tokens: 2_000 });
    expect(response.status).toBe(200);
    expect(fetches).toBe(warmedFetches);
    expect(calls[0].payload.messages.at(-1)).toEqual(messages.at(-1));
    expect(calls[0].payload.messages).not.toContainEqual(messages[1]);
  } finally {
    globalThis.fetch = originalFetch;
  }
});

test("preserva ferramentas e traduz a ida e volta de tool use", async () => {
  const schema = { type: "object", properties: { label: { type: "string" } } };
  const definition = { name: "lookup_number", input_schema: schema };
  const customTool = { type: "function", function: { name: "lookup_number", parameters: schema } };
  const conversation = [{ role: "user", content: "Look up azul." }];
  const { predict, calls } = stub([sse([
    { choices: [{ index: 0, delta: { tool_calls: [{ index: 0, id: "call_1", function: { name: "lookup_number", arguments: '{"label":' } }] } }] },
    { choices: [{ index: 0, finish_reason: "tool_calls", delta: { tool_calls: [{ index: 0, function: { arguments: '"azul"}' } }] } }] },
  ])]);
  const handler = createHandler({} as BrowserContext, predict);

  const openAI = await post(handler, "chat/completions", { messages: conversation, tools: [customTool] });
  const call = (await openAI.json()).choices[0].message.tool_calls[0];
  expect(calls[0].selected).toBe(model);
  expect(calls[0].payload.tools).toEqual([customTool]);
  expect(calls[0].payload.stream).toBe(true);
  expect(call.function.arguments).toBe('{"label":"azul"}');

  const claude = await post(handler, "messages", { messages: conversation, tools: [definition] });
  const message = await claude.json();
  expect(message.stop_reason).toBe("tool_use");
  expect(message.content).toEqual([{ type: "tool_use", id: "call_1", name: "lookup_number", input: { label: "azul" } }]);

  const streamed = await post(handler, "messages", {
    stream: true, tools: [definition],
    messages: [
      ...conversation,
      { role: "assistant", content: message.content },
      { role: "user", content: [{ type: "tool_result", tool_use_id: "call_1", content: "42" }] },
    ],
  });
  const wire = await streamed.text();
  expect(calls[2].payload.messages.slice(1)).toEqual([
    { role: "assistant", content: null, tool_calls: [call] },
    { role: "tool", tool_call_id: "call_1", content: "42" },
  ]);
  expect(streamed.headers.get("content-type")).toBe("text/event-stream");
  expect(wire).toContain('"type":"input_json_delta"');
  expect(wire).toContain("event: message_stop");
});

test("repassa ao cliente Anthropic os tokens de cache do prefixo", async () => {
  const usage = {
    prompt_tokens: 20986, completion_tokens: 16, total_tokens: 21002,
    prompt_tokens_details: { cached_tokens: 20985 },
  };
  const { predict } = stub([sse([
    { choices: [{ index: 0, delta: { content: "OK" } }] },
    { choices: [{ index: 0, delta: {}, finish_reason: "stop" }], usage },
  ])]);
  const handler = createHandler({} as BrowserContext, predict);

  const plain = await post(handler, "messages", { messages: [{ role: "user", content: "oi" }] });
  expect((await plain.json()).usage).toEqual({
    input_tokens: 1,
    cache_read_input_tokens: 20985,
    cache_creation_input_tokens: 0,
    output_tokens: 16,
  });

  const streamed = await post(handler, "messages", { stream: true, messages: [{ role: "user", content: "oi" }] });
  const wire = await streamed.text();
  expect(wire).toContain('"cache_read_input_tokens":20985');
  expect(wire).toContain('"input_tokens":1');
});

test("traduz as opções de raciocínio do cliente OpenAI", async () => {
  const { predict, calls } = stub([sse([
    { choices: [{ index: 0, delta: { content: "ok" } }] },
    { choices: [{ index: 0, delta: {}, finish_reason: "stop" }] },
  ])]);
  const handler = createHandler({} as BrowserContext, predict);
  const response = await post(handler, "chat/completions", {
    max_tokens: 64,
    reasoning: { effort: "high", exclude: true },
    messages: [{ role: "user", content: "oi" }],
  });
  expect(response.status).toBe(200);
  expect(calls[0].payload.reasoning_effort).toBe("high");
  expect(calls[0].payload.reasoning).toBeUndefined();
  expect(calls[0].payload.exclude).toBeUndefined();
});

test("remove dicas de cache e recursos extras não suportados pelo Playground", async () => {
  const { predict, calls } = stub([sse([
    { choices: [{ index: 0, delta: { content: "ok" } }] },
    { choices: [{ index: 0, delta: {}, finish_reason: "stop" }] },
  ])]);
  const handler = createHandler({} as BrowserContext, predict);
  const response = await post(handler, "chat/completions", {
    include: ["reasoning.encrypted_content"],
    prompt_cache_key: "conversation-1",
    messages: [{ role: "user", content: "oi" }],
  });
  expect(response.status).toBe(200);
  expect(calls[0].payload.include).toBeUndefined();
  expect(calls[0].payload.prompt_cache_key).toBeUndefined();
});

test("desativa o raciocínio no formato aceito pelo Playground", async () => {
  const { predict, calls } = stub([sse([
    { choices: [{ index: 0, delta: { content: "ok" } }] },
    { choices: [{ index: 0, delta: {}, finish_reason: "stop" }] },
  ])]);
  const handler = createHandler({} as BrowserContext, predict);
  const response = await post(handler, "chat/completions", {
    reasoning: { enabled: false },
    messages: [{ role: "user", content: "oi" }],
  });
  expect(response.status).toBe(200);
  expect(calls[0].payload.reasoning_effort).toBe("none");
  expect(calls[0].payload.reasoning).toBeUndefined();
});

test("repete a geração quando o token de captcha é recusado", async () => {
  const { predict, calls } = stub([
    [
      { kind: "meta", status: 400, headers: {} },
      { kind: "event", event: { type: "urn:kaizen:problem-details:bad-request", detail: "Captcha required" } },
    ],
    sse([
      { id: "cmpl-1", choices: [{ index: 0, delta: { content: "ok" } }] },
      { choices: [{ index: 0, delta: {}, finish_reason: "stop" }] },
    ]),
  ]);
  const handler = createHandler({} as BrowserContext, predict);
  const response = await post(handler, "chat/completions", { messages: [{ role: "user", content: "oi" }] });
  expect(response.status).toBe(200);
  expect((await response.json()).choices[0].message.content).toBe("ok");
  expect(calls.length).toBe(2);
});

test("repete com backoff quando o Playground responde 529", async () => {
  const { predict, calls } = stub([
    [
      { kind: "meta", status: 529, headers: { "retry-after": "0" } },
      { kind: "event", event: { detail: "Unknown status code [529]" } },
    ],
    sse([
      { id: "cmpl-2", choices: [{ index: 0, delta: { content: "voltei" } }] },
      { choices: [{ index: 0, delta: {}, finish_reason: "stop" }] },
    ]),
  ]);
  const handler = createHandler({} as BrowserContext, predict, { retry: { rate_limit: { tries: 2, base: 0 } } });
  const response = await post(handler, "messages", { messages: [{ role: "user", content: "oi" }] });
  expect(response.status).toBe(200);
  expect((await response.json()).content[0].text).toBe("voltei");
  expect(calls.length).toBe(2);
});

test("desiste com erro retentável quando todas as tentativas falham", async () => {
  const { predict } = stub([[
    { kind: "meta", status: 529, headers: {} },
    { kind: "event", event: { detail: "Unknown status code [529]" } },
  ]]);
  const handler = createHandler({} as BrowserContext, predict, { retry: { rate_limit: { tries: 1, base: 0 } } });
  const response = await post(handler, "messages", { messages: [{ role: "user", content: "oi" }] });
  expect(response.status).toBe(503);
  expect((await response.json()).error.type).toBe("overloaded_error");
});

test.each(["", "120", new Date(Date.now() + 180_000).toUTCString()])(
  "devolve 429 com Retry-After quando não há alternativa e a espera é longa (%s)",
  async retryAfter => {
    const { predict, calls } = stub([[
      { kind: "meta", status: 429, headers: { "retry-after": retryAfter } },
    ]]);
    const handler = createHandler({} as BrowserContext, predict);
    const response = await post(handler, "chat/completions", { messages: [{ role: "user", content: "oi" }] });
    expect(response.status).toBe(429);
    expect(Number(response.headers.get("retry-after"))).toBeGreaterThanOrEqual(retryAfter ? 120 : 60);
    expect(calls.length).toBe(1);
  },
);

test("503 da API não gira a máscara nem repete pela mesma chave", async () => {
  resetIdentityVariant("conta-rotacao");
  let calls = 0;
  const source: NvidiaApiSource = {
    kind: "nvidia-api",
    account: "conta-rotacao",
    models: [model],
    fingerprint: "v1",
    async *predict() {
      calls++;
      yield { kind: "meta", status: 503, headers: {} } as Step;
    },
  };
  const handler = createHandler(source, undefined, { retry: { server: { tries: 2, base: 0 } } });
  const response = await post(handler, "chat/completions", { messages: [{ role: "user", content: "oi" }] });
  expect(response.status).toBe(503);
  expect(identityVariant("conta-rotacao")).toBe(0);
  expect(calls).toBe(1);
});

test.each([true, false])("Kimi faz até cinco retries de 503 (recupera: %s)", async recovers => {
  const kimi = "moonshotai/kimi-k3.1-pro";
  let calls = 0;
  const source: NvidiaApiSource = {
    kind: "nvidia-api",
    account: "fixture-kimi",
    models: [kimi],
    fingerprint: "v1",
    async *predict() {
      calls++;
      if (calls < 6 || !recovers) throw new UpstreamError(503, "Indisponível");
      yield* sse([{ choices: [{ index: 0, delta: { content: "voltei" }, finish_reason: "stop" }] }]);
    },
  };
  const handler = createHandler(source, undefined, { retry: { server: { tries: 1, base: 0 } } });
  const response = await post(handler, "chat/completions", { model: kimi, messages: [{ role: "user", content: "oi" }] });
  expect(response.status).toBe(recovers ? 200 : 503);
  if (recovers) expect((await response.json()).choices[0].message.content).toBe("voltei");
  expect(calls).toBe(6);
});

test("Kimi não repete 503 depois de enviar conteúdo", async () => {
  let calls = 0;
  const handler = createHandler({} as BrowserContext, async function* () {
    calls++;
    yield* sse([{ choices: [{ index: 0, delta: { content: "parcial" } }] }]);
    throw new UpstreamError(503, "Indisponível");
  });
  const response = await post(handler, "chat/completions", {
    model: "moonshotai/kimi-k3.1-pro", stream: true, messages: [{ role: "user", content: "oi" }],
  });
  const body = await response.text();
  expect(body).toContain("parcial");
  expect(body).toContain("overloaded_error");
  expect(calls).toBe(1);
});

test("Kimi interrompe o cooldown quando o cliente cancela", async () => {
  let calls = 0;
  const controller = new AbortController();
  const handler = createHandler({} as BrowserContext, async function* () {
    calls++;
    setTimeout(() => controller.abort(), 10);
    yield { kind: "meta", status: 503, headers: {} };
  });
  const response = await handler(new Request("http://localhost/v1/chat/completions", {
    method: "POST",
    signal: controller.signal,
    body: JSON.stringify({
      model: "moonshotai/kimi-k3.1-pro", messages: [{ role: "user", content: "oi" }],
    }),
  }));
  expect(response.status).toBe(499);
  expect(calls).toBe(1);
});

test("transmite os deltas de texto em vez de bufferizar", async () => {
  const { predict } = stub([sse([
    { id: "cmpl-3", choices: [{ index: 0, delta: { role: "assistant" } }] },
    { choices: [{ index: 0, delta: { content: "Olá" } }] },
    { choices: [{ index: 0, delta: { content: ", mundo" } }] },
    { choices: [{ index: 0, delta: {}, finish_reason: "stop" }] },
  ])]);
  const handler = createHandler({} as BrowserContext, predict);
  const response = await post(handler, "messages", {
    stream: true, max_tokens: 64, messages: [{ role: "user", content: "oi" }],
  });
  const wire = await response.text();
  const frames = wire.split("\n\n").filter(Boolean);
  expect(frames[0]).toBe(": connected");
  expect(frames.filter(frame => frame.includes('"type":"text_delta"')).length).toBe(2);
  expect(wire).toContain("event: content_block_stop");
  expect(wire).toContain("event: message_stop");
  // O texto não pode aparecer duas vezes: uma no delta, outra no bloco final.
  expect(wire.match(/"text":"Olá"/g)?.length).toBe(1);
});

test("não repete erros 4xx permanentes", async () => {
  const { predict, calls } = stub([[
    { kind: "meta", status: 400, headers: {} },
    { kind: "event", event: { detail: "messages must contain a user message" } },
  ]]);
  const handler = createHandler({} as BrowserContext, predict);
  const response = await post(handler, "messages", { messages: [{ role: "user", content: "oi" }] });
  expect(response.status).toBe(400);
  expect(calls.length).toBe(1);
});

test("enfileira uma rajada durante o cooldown sem duplicar a geração", async () => {
  const { predict, calls } = stub([
    [
      { kind: "meta", status: 529, headers: {} },
      { kind: "event", event: { detail: "Unknown status code [529]" } },
    ],
    sse([
      { choices: [{ index: 0, delta: { content: "ok" } }] },
      { choices: [{ index: 0, delta: {}, finish_reason: "stop" }] },
    ]),
    sse([
      { choices: [{ index: 0, delta: { content: "ok 2" } }] },
      { choices: [{ index: 0, delta: {}, finish_reason: "stop" }] },
    ]),
  ]);
  const handler = createHandler({} as BrowserContext, predict, {
    retry: { rate_limit: { tries: 2, base: 30 } },
  });
  const responses = await Promise.all([
    post(handler, "chat/completions", { messages: [{ role: "user", content: "1" }] }),
    post(handler, "chat/completions", { messages: [{ role: "user", content: "2" }] }),
  ]);
  expect(responses.map(response => response.status)).toEqual([200, 200]);
  // Uma tentativa com 529, uma repetição e uma geração para o pedido da fila.
  expect(calls.length).toBe(3);
});

test("limita a espera na fila em vez de segurar o agente para sempre", async () => {
  const predict = async function* () {
    await new Promise(resolve => { setTimeout(resolve, 80); });
    yield { kind: "meta", status: 200, headers: {} } as Step;
    yield { kind: "event", event: { choices: [{ index: 0, delta: { content: "ok" } }] } } as Step;
    yield { kind: "event", event: { choices: [{ index: 0, delta: {}, finish_reason: "stop" }] } } as Step;
  };
  const handler = createHandler({} as BrowserContext, predict, { queueTimeout: 20 });
  const [first, second] = await Promise.all([
    post(handler, "chat/completions", { messages: [{ role: "user", content: "1" }] }),
    post(handler, "chat/completions", { messages: [{ role: "user", content: "2" }] }),
  ]);
  expect(first.status).toBe(200);
  expect(second.status).toBe(429);
  expect(Number(second.headers.get("retry-after"))).toBeGreaterThan(0);
});

test("não reinicia o prazo da fila a cada vaga liberada", async () => {
  const predict = async function* () {
    await new Promise(resolve => { setTimeout(resolve, 30); });
    yield { kind: "meta", status: 200, headers: {} } as Step;
    yield { kind: "event", event: { choices: [{ index: 0, delta: { content: "ok" } }] } } as Step;
    yield { kind: "event", event: { choices: [{ index: 0, delta: {}, finish_reason: "stop" }] } } as Step;
  };
  const handler = createHandler({} as BrowserContext, predict, { queueTimeout: 50 });
  const responses = await Promise.all([1, 2, 3].map(turn =>
    post(handler, "chat/completions", { messages: [{ role: "user", content: "oi " + turn }] }),
  ));
  expect(responses.map(response => response.status)).toEqual([200, 200, 429]);
});

test("cancela um pedido que ainda está esperando na fila", async () => {
  const predict = async function* () {
    await new Promise(resolve => { setTimeout(resolve, 60); });
    yield { kind: "meta", status: 200, headers: {} } as Step;
    yield { kind: "event", event: { choices: [{ index: 0, delta: { content: "ok" } }] } } as Step;
    yield { kind: "event", event: { choices: [{ index: 0, delta: {}, finish_reason: "stop" }] } } as Step;
  };
  const handler = createHandler({} as BrowserContext, predict);
  const abort = new AbortController();
  const first = post(handler, "chat/completions", { messages: [{ role: "user", content: "1" }] });
  const waiting = handler(new Request("http://localhost/v1/chat/completions", {
    method: "POST",
    signal: abort.signal,
    body: JSON.stringify({ model, messages: [{ role: "user", content: "2" }] }),
  }));
  abort.abort();
  expect((await waiting).status).toBe(499);
  expect((await first).status).toBe(200);
});

test("atende o GLM-5.3-Flash pelo mesmo fluxo dos demais modelos", async () => {
  const glm = "z-ai/glm-5.3-flash";
  const { predict, calls } = stub([sse([
    { id: "cmpl-glm", choices: [{ index: 0, delta: { role: "assistant" } }] },
    { choices: [{ index: 0, delta: { content: "OK" } }] },
    { choices: [{ index: 0, delta: {}, finish_reason: "stop" }] },
  ])]);
  const handler = createHandler({} as BrowserContext, predict);
  const response = await handler(new Request("http://localhost/v1/chat/completions", {
    method: "POST",
    body: JSON.stringify({ model: glm, messages: [{ role: "user", content: "Responda apenas: OK" }] }),
  }));
  expect(response.status).toBe(200);
  expect(calls[0].selected).toBe(glm);
  expect(calls[0].payload.model).toBe(glm);
  expect(calls[0].payload.stream).toBe(true);
  const body = await response.json();
  expect(body.model).toBe(glm);
  expect(body.choices[0].message.content).toBe("OK");
});

test("lista em /v1/models a janela exata das especificações da NVIDIA e reutiliza o cache", async () => {
  const originalFetch = globalThis.fetch;
  const urls: string[] = [];
  const glm = "https://build.nvidia.com/z-ai/glm-5-3-flash";
  globalThis.fetch = Object.assign(async (url: string | URL | Request) => {
    urls.push(String(url));
    const size = String(url) === glm ? 1048576 : 262144;
    return new Response('<dt>Context Length</dt><dd>1M</dd><script>self.__next_f.push('
      + JSON.stringify([1, JSON.stringify({ specifications: { contextLength: size } })])
      + ')</script>');
  }, { preconnect: originalFetch.preconnect });
  try {
    const handler = createHandler({} as BrowserContext, stub([[]]).predict);
    const list = async () => (await handler(new Request("http://localhost/v1/models"))).json();
    const first = await list();
    expect(first.data).toContainEqual(expect.objectContaining({ id: "z-ai/glm-5.3-flash", context_length: 1048576 }));
    expect(await list()).toEqual(first);
    const registry = await (await handler(new Request("http://127.0.0.1:9000/api.json"))).json();
    expect(registry["nvidia-playground"]).toMatchObject({
      id: "nvidia-playground", type: "openai", api: "http://127.0.0.1:9000/v1",
      models: {
        "z-ai/glm-5.3-flash": { id: "z-ai/glm-5.3-flash", limit: { context: 1048576 } },
        "minimaxai/minimax-m3.1-flash": { limit: { context: 262144 } },
      },
    });
    expect(first.data).toContainEqual(expect.objectContaining({ id: "orchestrator", orchestrator: true, context_length: 262144 }));
    expect(urls).toHaveLength(Object.keys(adapters).length);
    expect(urls).toContain(glm);
  } finally {
    globalThis.fetch = originalFetch;
  }
});

test("respeita o limite de concorrência por modelo", async () => {
  let running = 0;
  let peak = 0;
  const predict = async function* () {
    running++;
    peak = Math.max(peak, running);
    await new Promise(resolve => { setTimeout(resolve, 10); });
    yield { kind: "meta", status: 200, headers: {} } as Step;
    yield { kind: "event", event: { choices: [{ index: 0, delta: { content: "x" } }] } } as Step;
    yield { kind: "event", event: { choices: [{ index: 0, delta: {}, finish_reason: "stop" }] } } as Step;
    running--;
  };
  const handler = createHandler({} as BrowserContext, predict);
  await Promise.all(Array.from({ length: 4 }, (_, index) =>
    post(handler, "chat/completions", { messages: [{ role: "user", content: "oi " + index }] }),
  ));
  expect(peak).toBe(1);
});

test("limita o GLM a low desde a primeira tentativa e preserva none", async () => {
  const glm = "z-ai/glm-5.3-flash";
  const { predict, calls } = stub([
    sse([
      { id: "recuperada", choices: [{ delta: { reasoning_content: "raciocínio breve" } }] },
      { id: "recuperada", choices: [{ delta: { tool_calls: [{ id: "tool_1", function: { name: "lookup", arguments: "{}" } }] }, finish_reason: "tool_calls" }] },
    ]),
  ]);
  const handler = createHandler({} as BrowserContext, predict);
  const response = await post(handler, "chat/completions", {
    model: glm, reasoning_effort: "high", max_tokens: 512, stream: true,
    messages: [{ role: "user", content: "Consultar." }],
  });
  const wire = await response.text();
  expect(calls.map(call => call.payload.reasoning_effort)).toEqual(["low"]);
  expect(calls[0].payload.max_tokens).toBe(16_384);
  expect(wire).toContain('"finish_reason":"tool_calls"');
  expect(wire).toEndWith("data: [DONE]\n\n");
  const messages = [{ role: "user", content: "Oi" }];
  expect((await post(handler, "chat/completions", { model: glm, messages, reasoning: { effort: "max" } })).status).toBe(200);
  expect((await post(handler, "chat/completions", { model: glm, messages, reasoning: { enabled: false } })).status).toBe(200);
  expect(calls.map(call => call.payload.reasoning_effort)).toEqual(["low", "low", "none"]);
});

test("preserva texto parcial quando o GLM termina por limite de saída", async () => {
  const { predict, calls } = stub([sse([{ choices: [{ delta: {
    content: "texto parcial", reasoning_content: "raciocínio",
  }, finish_reason: "length" }] }])]);
  const handler = createHandler({} as BrowserContext, predict);
  const result = await post(handler, "chat/completions", {
    model: "z-ai/glm-5.3-flash", messages: [{ role: "user", content: "Oi" }],
  });
  expect((await result.json()).choices[0]).toMatchObject({
    finish_reason: "length", message: { content: "texto parcial" },
  });
  expect(calls).toHaveLength(1);
});

test("reporta esgotamento do GLM após aumentar o orçamento uma única vez", async () => {
  const { predict, calls } = stub([sse([{ choices: [{ delta: { reasoning_content: "só raciocínio" }, finish_reason: "length" }] }])]);
  const handler = createHandler({} as BrowserContext, predict);
  const result = await post(handler, "chat/completions", {
    model: "z-ai/glm-5.3-flash", messages: [{ role: "user", content: "Oi" }],
  });
  expect(result.status).toBe(502);
  expect((await result.json()).error.message).toContain("limite de saída");
  expect(calls.map(call => call.payload.reasoning_effort)).toEqual(["low", "low"]);
  expect(calls[1].payload.max_tokens).toBe(32_768);
});

test("recupera stream do GLM truncado sem texto, ferramenta ou raciocínio", async () => {
  const { predict, calls } = stub([
    sse([{ id: "vazio", choices: [{ delta: {}, finish_reason: "length" }] }]),
    sse([{ id: "ok", choices: [{ delta: { content: "Retomado" }, finish_reason: "stop" }] }]),
  ]);
  const handler = createHandler({} as BrowserContext, predict);
  const response = await post(handler, "chat/completions", {
    model: "z-ai/glm-5.3-flash", stream: true, messages: [{ role: "user", content: "Oi" }],
  });
  const wire = await response.text();
  expect(calls.map(call => call.payload.max_tokens)).toEqual([16_384, 32_768]);
  expect(wire).not.toContain("vazio");
  expect(wire).toContain("Retomado");
  expect(wire).toEndWith("data: [DONE]\n\n");
});

test("eleva apenas a saída do GLM e mantém orçamentos maiores", async () => {
  const glm = "z-ai/glm-5.3-flash";
  const { predict, calls } = stub([sse([{ choices: [{ delta: { content: "ok" }, finish_reason: "stop" }] }])]);
  const handler = createHandler({} as BrowserContext, predict, { glmMinOutputTokens: 12_288 });
  const messages = [{ role: "user", content: "Oi" }];
  for (const [turn, payload] of [
    { model: glm },
    { model: glm, max_completion_tokens: 512 },
    { model: glm, max_tokens: 24_576 },
    { model, max_tokens: 512 },
  ].entries()) {
    const unique = [{ role: "user", content: "Oi #" + turn }];
    expect((await post(handler, "chat/completions", { messages: unique, ...payload })).status).toBe(200);
  }
  expect(calls.map(call => call.payload.max_tokens)).toEqual([12_288, 12_288, 24_576, 512]);
  expect(calls[1].payload).not.toHaveProperty("max_completion_tokens");
  expect((await post(handler, "messages", { model: glm, messages, max_tokens: 1024 })).status).toBe(200);
  expect(calls[4].payload.max_tokens).toBe(12_288);
});

test("um 429 do Playground não congela as chaves de API", async () => {
  const api: NvidiaApiSource = {
    kind: "nvidia-api", account: "NVIDIA_API_KEY_9", models: [model],
    predict: async function* () {
      yield* sse([{ choices: [{ index: 0, delta: { content: "pela chave" }, finish_reason: "stop" }] }]);
    },
  };
  const predict = async function* () {
    yield { kind: "meta", status: 429, headers: {} } as Step;
    yield { kind: "event", event: { detail: "Too many requests" } } as Step;
  };
  const handler = createHandler([{} as BrowserContext, api], predict, {
    retry: { rate_limit: { tries: 1, base: 5_000 } }, queueTimeout: 40,
  });
  expect((await post(handler, "chat/completions", {
    model: "z-ai/glm-5.3-flash", messages: [{ role: "user", content: "1" }],
  })).status).toBe(429);
  const second = await post(handler, "chat/completions", { messages: [{ role: "user", content: "2" }] });
  expect(second.status).toBe(200);
  expect((await second.json()).choices[0].message.content).toBe("pela chave");
});

test("permite mais de uma geração por conexão quando configurado", async () => {
  let running = 0;
  let peak = 0;
  const predict = async function* () {
    running++;
    peak = Math.max(peak, running);
    await new Promise(resolve => { setTimeout(resolve, 10); });
    yield* sse([{ choices: [{ index: 0, delta: { content: "x" }, finish_reason: "stop" }] }]);
    running--;
  };
  const handler = createHandler([{} as BrowserContext, {} as BrowserContext], predict, {
    concurrency: 4, perModel: 2, accountConcurrency: 2, queueTimeout: 2_000,
  });
  const responses = await Promise.all(Array.from({ length: 4 }, (_, index) =>
    post(handler, "chat/completions", { messages: [{ role: "user", content: "oi " + index }] }),
  ));
  expect(responses.map(response => response.status)).toEqual([200, 200, 200, 200]);
  expect(peak).toBe(4);
});

test("duas conexões com o mesmo pedido compartilham uma geração", async () => {
  const { predict, calls } = stub([sse([
    { id: "unica", choices: [{ index: 0, delta: { content: "unica" }, finish_reason: "stop" }] },
  ])]);
  const handler = createHandler({} as BrowserContext, predict);
  const body = { stream: true, messages: [{ role: "user", content: "repetido" }] };
  const [first, second] = await Promise.all([
    post(handler, "chat/completions", body),
    post(handler, "chat/completions", body),
  ]);
  const wires = await Promise.all([first.text(), second.text()]);
  expect(calls).toHaveLength(1);
  for (const wire of wires) {
    expect(wire).toContain('"content":"unica"');
    expect(wire).toEndWith("data: [DONE]\n\n");
  }
});

test("reaproveita um pedido idêntico já concluído dentro da janela", async () => {
  const { predict, calls } = stub([sse([
    { id: "reuso", choices: [{ index: 0, delta: { content: "reuso" }, finish_reason: "stop" }] },
  ])]);
  const handler = createHandler({} as BrowserContext, predict);
  const body = { messages: [{ role: "user", content: "igual" }] };
  const first = await (await post(handler, "chat/completions", body)).json();
  const second = await (await post(handler, "chat/completions", body)).json();
  expect(calls).toHaveLength(1);
  expect(second.choices[0].message.content).toBe("reuso");
  expect(second.id).toBe(first.id);
});

test("desliga o reuso de gerações concluídas com PLAYGROUND_FLIGHT_REUSE=0", async () => {
  const previous = process.env.PLAYGROUND_FLIGHT_REUSE;
  process.env.PLAYGROUND_FLIGHT_REUSE = "0";
  try {
    const { predict, calls } = stub([sse([
      { choices: [{ index: 0, delta: { content: "ok" }, finish_reason: "stop" }] },
    ])]);
    const handler = createHandler({} as BrowserContext, predict);
    const body = { messages: [{ role: "user", content: "sempre novo" }] };
    expect((await post(handler, "chat/completions", body)).status).toBe(200);
    expect((await post(handler, "chat/completions", body)).status).toBe(200);
    expect(calls).toHaveLength(2);
  } finally {
    if (previous === undefined) delete process.env.PLAYGROUND_FLIGHT_REUSE;
    else process.env.PLAYGROUND_FLIGHT_REUSE = previous;
  }
});

test("retentativa depois do timeout do cliente se pendura na geração em voo", async () => {
  const started = Promise.withResolvers<void>();
  const hold = Promise.withResolvers<void>();
  let calls = 0;
  const predict = async function* () {
    calls++;
    yield { kind: "meta", status: 200, headers: {} } as Step;
    started.resolve();
    await hold.promise;
    yield { kind: "event", event: { choices: [{ index: 0, delta: { content: "tarde" } }] } } as Step;
    yield { kind: "event", event: { choices: [{ index: 0, delta: {}, finish_reason: "stop" }] } } as Step;
  };
  const handler = createHandler({} as BrowserContext, predict);
  const body = JSON.stringify({ model, stream: true, messages: [{ role: "user", content: "timeout" }] });
  const abort = new AbortController();
  const first = await handler(new Request("http://localhost/v1/chat/completions", {
    method: "POST", body, signal: abort.signal,
  }));
  const reader = first.body!.getReader();
  await reader.read();
  abort.abort();
  await started.promise;
  // O cliente desistiu, mas a geração sobrevive: o pedido repetido entra nela.
  const second = await handler(new Request("http://localhost/v1/chat/completions", { method: "POST", body }));
  const reading = second.text();
  hold.resolve();
  const wire = await reading;
  expect(calls).toBe(1);
  expect(wire).toContain('"content":"tarde"');
  expect(wire).toEndWith("data: [DONE]\n\n");
});

const admin = (handler: (request: Request) => Promise<Response>, payload: object) =>
  handler(new Request("http://localhost/dashboard/accounts", {
    method: "POST",
    headers: { "content-type": "application/json", origin: "http://localhost" },
    body: JSON.stringify(payload),
  }));

const apiKey = (name: string, fingerprint = "v1"): NvidiaApiSource => ({
  kind: "nvidia-api", account: name, models: [model], fingerprint,
  async *predict() {
    yield { kind: "meta", status: 200, headers: {} } as Step;
    yield { kind: "event", event: { choices: [{ index: 0, delta: { content: name }, finish_reason: "stop" }] } } as Step;
  },
});

test("planeja adição, rotação e remoção de chaves", () => {
  const sources = [apiKey("NVIDIA_API_KEY", "a"), apiKey("NVIDIA_API_KEY_2", "b")];
  const plan = planKeySync(
    sources, new Set(),
    [apiKey("NVIDIA_API_KEY", "rotacionada"), apiKey("NVIDIA_API_KEY_3", "c")],
    new Set(["NVIDIA_API_KEY", "NVIDIA_API_KEY_3"]),
  );
  expect(plan.update.map(entry => entry.index)).toEqual([0]);
  expect(plan.add.map(source => source.account)).toEqual(["NVIDIA_API_KEY_3"]);
  expect(plan.retire).toEqual([1]);
  expect(plan.unchanged).toBe(0);
});

test("falha de validação não retira uma chave que continua configurada", () => {
  const sources = [apiKey("NVIDIA_API_KEY"), apiKey("NVIDIA_API_KEY_2")];
  const plan = planKeySync(sources, new Set(), [], new Set(["NVIDIA_API_KEY", "NVIDIA_API_KEY_2"]));
  expect(plan.retire).toEqual([]);
  expect(plan.unchanged).toBe(0);
});

test("uma chave que volta ao ambiente reaproveita o índice removido", () => {
  const sources = [apiKey("NVIDIA_API_KEY"), apiKey("NVIDIA_API_KEY_2", "b")];
  const plan = planKeySync(sources, new Set([1]), [apiKey("NVIDIA_API_KEY_2", "b")],
    new Set(["NVIDIA_API_KEY", "NVIDIA_API_KEY_2"]));
  expect(plan.resurrect.map(entry => entry.index)).toEqual([1]);
  expect(plan.add).toEqual([]);
});

test("lê o arquivo de chaves aceitando export, aspas e comentários", () => {
  expect(parseKeysFile([
    "# chaves locais",
    'export NVIDIA_API_KEY_3="nvapi-3"',
    "NVIDIA_API_KEY_4=nvapi-4 # rotacionada",
    "IGNORADA",
    "",
  ].join("\n"))).toEqual({ NVIDIA_API_KEY_3: "nvapi-3", NVIDIA_API_KEY_4: "nvapi-4" });
});

test("sincroniza uma chave nova sem reiniciar o proxy", async () => {
  const { predict } = stub([sse([{ choices: [{ index: 0, delta: { content: "x" }, finish_reason: "stop" }] }])]);
  let inventory: KeyInventory = { sources: [apiKey("NVIDIA_API_KEY")], names: new Set(["NVIDIA_API_KEY"]) };
  const handler = createHandler([{} as BrowserContext, apiKey("NVIDIA_API_KEY")], predict,
    { keySources: async () => inventory }, {} as Dashboard);

  const first = await (await admin(handler, { action: "sync" })).json();
  expect(first.unchanged).toBe(1);

  inventory = {
    sources: [apiKey("NVIDIA_API_KEY"), apiKey("NVIDIA_API_KEY_2")],
    names: new Set(["NVIDIA_API_KEY", "NVIDIA_API_KEY_2"]),
  };
  const second = await (await admin(handler, { action: "sync" })).json();
  expect(second.added).toEqual(["NVIDIA_API_KEY_2"]);
  const pool = await (await handler(new Request("http://localhost/v1/accounts"))).json();
  const added = pool.accounts.find((account: any) => account.id === "NVIDIA_API_KEY_2");
  expect(added.transport).toBe("nvidia-api");
  expect(pool.accounts.map((account: any) => account.id)).toContain("NVIDIA_API_KEY");
});

test("chave que saiu do ambiente só deixa o rodízio depois da geração atual", async () => {
  const started = Promise.withResolvers<void>();
  const hold = Promise.withResolvers<void>();
  const api: NvidiaApiSource = {
    kind: "nvidia-api", account: "NVIDIA_API_KEY", models: [model], fingerprint: "v1",
    async *predict() {
      yield { kind: "meta", status: 200, headers: {} } as Step;
      started.resolve();
      await hold.promise;
      yield { kind: "event", event: { choices: [{ index: 0, delta: { content: "ok" }, finish_reason: "stop" }] } } as Step;
    },
  };
  let inventory: KeyInventory = { sources: [api], names: new Set(["NVIDIA_API_KEY"]) };
  const handler = createHandler(api, stub([]).predict, { keySources: async () => inventory }, {} as Dashboard);
  const running = post(handler, "chat/completions", { messages: [{ role: "user", content: "em voo" }] });
  await started.promise;

  inventory = { sources: [], names: new Set() };
  const sync = await (await admin(handler, { action: "sync" })).json();
  expect(sync.retiring).toEqual(["NVIDIA_API_KEY"]);
  expect(sync.removed).toEqual([]);

  hold.resolve();
  expect((await running).status).toBe(200);
  await Bun.sleep(5);
  const pool = await (await handler(new Request("http://localhost/v1/accounts"))).json();
  expect(pool.accounts.map((account: any) => account.id)).not.toContain("NVIDIA_API_KEY");
});

test("um 429 de uma chave rotacionada não bloqueia a credencial nova", async () => {
  const started = Promise.withResolvers<void>();
  const hold = Promise.withResolvers<void>();
  const name = "NVIDIA_API_KEY";
  const oldKey: NvidiaApiSource = {
    ...apiKey(name),
    async *predict() {
      started.resolve();
      await hold.promise;
      yield { kind: "meta", status: 429, headers: { "retry-after": "60" } };
    },
  };
  const handler = createHandler(oldKey, stub([]).predict, {
    queueTimeout: 100,
    retry: { rate_limit: { tries: 1, base: 0 } },
    keySources: async () => ({ sources: [apiKey(name, "v2")], names: new Set([name]) }),
  }, {} as Dashboard);
  const running = post(handler, "chat/completions", { messages: [{ role: "user", content: "em voo" }] });
  try {
    await started.promise;
    const sync = await (await admin(handler, { action: "sync" })).json();
    expect(sync.updated).toEqual([name]);
  } finally {
    hold.resolve();
    expect((await running).status).toBe(429);
  }
  const next = await post(handler, "chat/completions", { messages: [{ role: "user", content: "nova chave" }] });
  expect(next.status).toBe(200);
});


test("mantém uma única página quente por perfil e reutiliza o renderer", async () => {
  const previousPages = process.env.PLAYGROUND_WARM_PAGES;
  const previousTtl = process.env.PLAYGROUND_WARM_TTL;
  process.env.PLAYGROUND_WARM_PAGES = "1";
  process.env.PLAYGROUND_WARM_TTL = "60000";
  const created: any[] = [];
  const context = {
    async newPage() {
      const page = {
        closed: false,
        async addInitScript() {},
        async goto() {},
        getByRole() { return { async waitFor() {} }; },
        async close() { page.closed = true; },
        isClosed() { return page.closed; },
      };
      created.push(page);
      return page;
    },
  } as unknown as BrowserContext;

  try {
    warmPage(context, model);
    await Bun.sleep(0);
    warmPage(context, "z-ai/glm-5.3-flash");
    await Bun.sleep(0);

    expect(created).toHaveLength(2);
    expect(created[0].closed).toBe(true);
    expect(created[1].closed).toBe(false);
  } finally {
    if (previousPages === undefined) delete process.env.PLAYGROUND_WARM_PAGES;
    else process.env.PLAYGROUND_WARM_PAGES = previousPages;
    if (previousTtl === undefined) delete process.env.PLAYGROUND_WARM_TTL;
    else process.env.PLAYGROUND_WARM_TTL = previousTtl;
  }
});

test("erro de limite de imagens em SSE 200 é classificado como cliente e não alterna de conta", async () => {
  const attempts: string[] = [];
  const handler = createHandler(
    [
      { account: "dinomar", launch: async () => ({ account: "dinomar" } as unknown as BrowserContext) },
      { account: "dudx", launch: async () => ({ account: "dudx" } as unknown as BrowserContext) },
    ],
    async function* (context) {
      attempts.push((context as unknown as { account: string }).account);
      yield { kind: "meta", status: 200, headers: { "content-type": "text/event-stream" } };
      yield { kind: "event", event: { error: { message: "At most 8 image(s) may be provided in one prompt" } } };
    },
    { vision: { enabled: false } },
  );

  const response = await post(handler, "chat/completions", {
    model,
    messages: [{ role: "user", content: "Olá" }],
  });

  expect(response.status).toBe(400);
  const body = await response.json();
  expect(body.error.message).toContain("At most 8 image(s) may be provided in one prompt");
  expect(attempts).toEqual(["dinomar"]);
});

test("converte tool órfã em resultado de usuário antes de enviar ao modelo", async () => {
  const { predict, calls } = stub([sse([{ choices: [{ index: 0, delta: { content: "ok" }, finish_reason: "stop" }] }])]);
  const handler = createHandler({} as BrowserContext, predict);

  const response = await post(handler, "chat/completions", {
    messages: [
      { role: "user", content: "leia o arquivo" },
      { role: "tool", tool_call_id: "compactada", content: "conteúdo do arquivo" },
    ],
  });

  expect(response.status).toBe(200);
  expect(calls[0].payload.messages).toEqual([
    { role: "user", content: "leia o arquivo" },
    { role: "user", content: "[Resultado de ferramenta]\nconteúdo do arquivo" },
  ]);
});
