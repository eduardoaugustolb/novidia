import { expect, test } from "bun:test";
import { mkdtemp, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";

type Rpc = {
  id?: number | string;
  method?: string;
  result?: any;
  error?: unknown;
  params?: any;
};

async function* messages(stdout: ReadableStream<Uint8Array>): AsyncGenerator<Rpc> {
  let buffer = "";
  for await (const chunk of stdout.pipeThrough(new TextDecoderStream())) {
    buffer += chunk;
    let newline: number;
    while ((newline = buffer.indexOf("\n")) !== -1) {
      yield JSON.parse(buffer.slice(0, newline));
      buffer = buffer.slice(newline + 1);
    }
  }
}

test("ACP launcher routes model selection, approvals, forms and cancellation through stdio", async () => {
  const home = await mkdtemp(join(tmpdir(), "ivvo-acp-"));
  const selectedModels: string[] = [];
  const nvidia = Bun.serve({
    hostname: "127.0.0.1",
    port: 0,
    async fetch(request) {
      const path = new URL(request.url).pathname;
      if (path === "/v1/models") {
        return Response.json({ data: [{ id: "fixture" }, { id: "alternate" }] });
      }
      if (path !== "/v1/chat/completions") return new Response(null, { status: 404 });

      const body = await request.json();
      if (!body.stream) {
        return Response.json({ choices: [{ message: { role: "assistant", content: "Fixture" } }] });
      }
      selectedModels.push(body.model);
      const user = body.messages.findLast((message: { role: string; content: string }) =>
        message.role === "user" && ["Request approval", "Hold this turn", "Cancel approval", "Ask choice"].includes(message.content));
      const slow = user?.content === "Hold this turn";
      const askChoice = user?.content === "Ask choice";
      const toolId = askChoice ? "fixture-question"
        : user?.content === "Cancel approval" ? "cancel-command" : "fixture-command";
      const tool = askChoice
        ? { name: "ask_user", arguments: JSON.stringify({ questions: [
            { id: "color", question: "Which color?", options: [{ label: "Blue" }, { label: "Red" }] },
            { id: "reason", question: "Why?" },
          ] }) }
        : { name: "run_command", arguments: '{"command":"printf fixture"}' };
      const wantsTool = !slow && user !== undefined && !body.messages.some(
        (message: { tool_call_id?: string }) => message.tool_call_id === toolId,
      );
      const delta = wantsTool
        ? { tool_calls: [{
          index: 0,
          id: toolId,
          type: "function",
          function: tool,
        }] }
        : { content: slow ? "Waiting…" : "Resposta concluída" };
      const headers = { "content-type": "text/event-stream" };
      const frame = (item: unknown) => "data: " + JSON.stringify({ choices: [item] }) + "\n\n";
      const first = frame({ index: 0, delta, finish_reason: null });
      if (slow) {
        return new Response(new ReadableStream({
          start(controller) { controller.enqueue(new TextEncoder().encode(first)); },
        }), { headers });
      }
      const finish = frame({ index: 0, delta: {}, finish_reason: wantsTool ? "tool_calls" : "stop" });
      return new Response(first + finish + "data: [DONE]\n\n", { headers });
    },
  });
  const binary = join(import.meta.dir, "../desktop/target/debug/ivvo");
  const child = Bun.spawn([binary, "acp", "--base-url", nvidia.url.origin], {
    cwd: home,
    env: { ...process.env, IVVO_HOME: home },
    stdin: "pipe",
    stdout: "pipe",
    stderr: "inherit",
  });
  const read = messages(child.stdout);
  const send = (message: Rpc) => {
    child.stdin.write(JSON.stringify({ jsonrpc: "2.0", ...message }) + "\n");
    child.stdin.flush();
  };
  const receive = async (predicate: (message: Rpc) => boolean): Promise<Rpc> => {
    for await (const message of { [Symbol.asyncIterator]: () => ({ next: () => read.next() }) }) {
      if (message.error) throw new Error(JSON.stringify(message.error));
      if (predicate(message)) return message;
    }
    throw new Error("ACP closed before the expected response");
  };
  const response = (id: number) => receive((message) => message.id === id);
  const prompt = (id: number, sessionId: string, text: string) =>
    send({ id, method: "session/prompt", params: { sessionId, prompt: [{ type: "text", text }] } });

  try {
    send({ id: 1, method: "initialize", params: { protocolVersion: 1, clientCapabilities: { elicitation: { form: {} } } } });
    expect((await response(1)).result.protocolVersion).toBe(1);

    send({ id: 2, method: "session/new", params: { cwd: home, mcpServers: [] } });
    const { sessionId } = (await response(2)).result;
    send({ id: 3, method: "session/set_config_option", params: {
      sessionId, configId: "model", value: "alternate",
    } });
    expect((await response(3)).result.configOptions[0].currentValue).toBe("alternate");

    prompt(4, sessionId, "Request approval");
    const permission = await receive((message) => message.method === "session/request_permission");
    expect(permission.params.toolCall.toolCallId).toBe("fixture-command");
    send({ id: permission.id, result: { outcome: { outcome: "selected", optionId: "deny" } } });
    expect((await receive((message) => message.params?.update?.sessionUpdate === "tool_call_update"))
      .params.update.status).toBe("failed");
    expect((await response(4)).result.stopReason).toBe("end_turn");
    expect(selectedModels).toContain("alternate");

    prompt(5, sessionId, "Hold this turn");
    const chunk = await receive((message) => message.params?.update?.sessionUpdate === "agent_message_chunk");
    expect(chunk.params.update.content.text).toBe("Waiting…");
    send({ method: "session/cancel", params: { sessionId } });
    expect((await response(5)).result.stopReason).toBe("cancelled");

    prompt(8, sessionId, "Cancel approval");
    await receive((message) => message.method === "session/request_permission");
    send({ method: "session/cancel", params: { sessionId } });
    expect((await response(8)).result.stopReason).toBe("cancelled");

    send({ id: 6, method: "session/list", params: { cwd: home } });
    expect((await response(6)).result.sessions[0].sessionId).toBe(sessionId);
    prompt(9, sessionId, "Ask choice");
    const form = await receive((message) => message.method === "elicitation/create");
    expect(form.params.requestedSchema.properties.color.enum).toEqual(["Blue", "Red"]);
    send({ id: form.id, result: { action: "accept", content: { color: "Blue", reason: "Fixture" } } });
    const answer = await receive((message) => message.params?.update?.sessionUpdate === "tool_call_update");
    expect(answer.params.update.rawOutput).toContain("Blue");
    expect((await response(9)).result.stopReason).toBe("end_turn");

    send({ id: 7, method: "session/load", params: { sessionId, cwd: home, mcpServers: [] } });
    const replay = await receive((message) => message.params?.update?.sessionUpdate === "user_message_chunk");
    expect(replay.params.update.content.text).toBe("Request approval");
    await response(7);
  } finally {
    child.stdin.end();
    child.kill();
    await child.exited;
    nvidia.stop(true);
    await rm(home, { recursive: true, force: true });
  }
}, 15_000);
