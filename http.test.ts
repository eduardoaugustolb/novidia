import { expect, test } from "bun:test";
import type { BrowserContext } from "playwright";
import { createHandler, type Step } from "./http";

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
  expect(calls[2].payload.messages.slice(1)).toEqual([
    { role: "assistant", content: null, tool_calls: [call] },
    { role: "tool", tool_call_id: "call_1", content: "42" },
  ]);
  expect(streamed.headers.get("content-type")).toBe("text/event-stream");
  const wire = await streamed.text();
  expect(wire).toContain('"type":"input_json_delta"');
  expect(wire).toContain("event: message_stop");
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
  const responses = await Promise.all([1, 2, 3].map(() =>
    post(handler, "chat/completions", { messages: [{ role: "user", content: "oi" }] }),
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

test("lista o GLM-5.3-Flash em /v1/models", async () => {
  const handler = createHandler({} as BrowserContext, stub([[]]).predict);
  const response = await handler(new Request("http://localhost/v1/models"));
  const body = await response.json();
  expect(body.data.map((entry: { id: string }) => entry.id)).toContain("z-ai/glm-5.3-flash");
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
  await Promise.all(Array.from({ length: 4 }, () =>
    post(handler, "chat/completions", { messages: [{ role: "user", content: "oi" }] }),
  ));
  expect(peak).toBe(1);
});
