import { expect, test } from "bun:test";
import { chromium } from "playwright";
import { adapters, defaultModel } from "./cli";
import { createHandler } from "./http";

test("entrega tool calls após uma pausa e termina pelo marcador SSE", async () => {
  const browser = await chromium.launch({ executablePath: process.env.CHROMIUM_PATH || Bun.which("chromium") || undefined });
  const previousStallTimeout = process.env.PLAYGROUND_STALL_TIMEOUT;
  process.env.PLAYGROUND_STALL_TIMEOUT = "500";
  const origin = Bun.serve({
    hostname: "127.0.0.1",
    port: 0,
    async fetch(request) {
      if (request.method !== "POST") {
        return new Response(`
          <textarea aria-label="chat prompt"></textarea>
          <button aria-label="Send">Send</button>
          <button aria-controls="tools-side-panel">Tools</button>
          <script>
            document.querySelector('button[aria-label="Send"]').onclick = async () => {
              const response = await fetch("/v2/predict/test", { method: "POST", body: "{}" });
              await response.text();
            };
          </script>
        `, { headers: { "content-type": "text/html" } });
      }
      const payload = await request.json();
      const shouldStall = payload.messages[0].content === "stall";
      return new Response(new ReadableStream({
        async start(controller) {
          const encode = (value: string) => new TextEncoder().encode(value);
          controller.enqueue(encode('data: {"choices":[{"delta":{"reasoning_content":"pensando"}}]}\n\n'));
          if (shouldStall) return;
          await Bun.sleep(100);
          controller.enqueue(encode('data: {"choices":[{"finish_reason":"tool_calls","delta":{"tool_calls":[{"index":0,"id":"call_1","function":{"name":"lookup","arguments":"{}"}}]}}]}\n\n'));
          controller.enqueue(encode("data: [DONE]\n\n"));
          // O upstream deixa a conexão aberta após o marcador final.
        },
      }), { headers: { "content-type": "text/event-stream" } });
    },
  });
  try {
    const context = await browser.newContext();
    await context.route(adapters[defaultModel].page, route =>
      route.fulfill({ status: 302, headers: { location: origin.url.href } }),
    );
    const handler = createHandler(context, undefined, { retry: { stall: { tries: 1, base: 0 } } });
    const request = (content: string, stream: boolean) => handler(new Request("http://localhost/v1/chat/completions", {
      method: "POST",
      body: JSON.stringify({ model: defaultModel, messages: [{ role: "user", content }], stream }),
    }));
    const stream = await (await request("tool", true)).text();
    expect(stream).toContain('"reasoning_content":"pensando"');
    expect(stream).toContain('"finish_reason":"tool_calls"');
    expect(stream).toEndWith("data: [DONE]\n\n");
    expect(stream).not.toContain('"error"');
    expect((await request("stall", false)).status).toBe(504);
  } finally {
    if (previousStallTimeout === undefined) delete process.env.PLAYGROUND_STALL_TIMEOUT;
    else process.env.PLAYGROUND_STALL_TIMEOUT = previousStallTimeout;
    await browser.close();
    await origin.stop(true);
  }
}, 15_000);
