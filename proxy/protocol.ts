import type { Model } from "../models";
import { UpstreamError } from "./failures";
import type { Gate } from "./gate";
import type { Json } from "./types";

export function object(value: unknown, field: string): Json {
  if (!value || typeof value !== "object" || Array.isArray(value)) {
    throw new Error(field + " deve ser um objeto.");
  }
  return value as Json;
}

function blocks(value: unknown): Json[] {
  if (typeof value === "string") return [{ type: "text", text: value }];
  if (!Array.isArray(value)) throw new Error("content deve ser texto ou uma lista de blocos.");
  return value.map(block => object(block, "content block"));
}

function textBlock(block: Json): string {
  if (block.type !== "text" || typeof block.text !== "string") {
    throw new Error("Bloco de texto inválido ou não suportado.");
  }
  return block.text;
}

function claudeImageBlock(block: Json): Json {
  const source = object(block.source, "image.source");
  if (source.type === "base64") {
    if (typeof source.media_type !== "string" || !source.media_type.trim() || typeof source.data !== "string" || !source.data.trim()) {
      throw new Error("Bloco de imagem base64 inválido.");
    }
    return {
      type: "image_url",
      image_url: { url: `data:${source.media_type.trim()};base64,${source.data.trim()}` },
    };
  }
  if (source.type === "url") {
    if (typeof source.url !== "string" || !source.url.trim()) {
      throw new Error("URL de imagem inválida.");
    }
    return {
      type: "image_url",
      image_url: { url: source.url.trim() },
    };
  }
  throw new Error("Fonte de imagem não suportada.");
}

export function openAIRequest(input: Json): Json {
  const { reasoning, include, prompt_cache_key, ...result } = input;
  if (reasoning === undefined) return result;
  const options = object(reasoning, "reasoning");
  if (options.effort !== undefined) {
    if (!["none", "low", "medium", "high"].includes(options.effort)
      && !(result.model === "z-ai/glm-5.3-flash" && options.effort === "max")) {
      throw new Error("reasoning.effort deve ser none, low, medium ou high.");
    }
    result.reasoning_effort ??= options.effort;
  } else if (options.enabled === false) {
    result.reasoning_effort ??= "none";
  }
  return result;
}

export function claudeRequest(input: Json): Json {
  const { messages, system, tools, tool_choice, stop_sequences, ...options } = input;
  const result: Json = {
    model: options.model,
    max_tokens: options.max_tokens,
    temperature: options.temperature,
    top_p: options.top_p,
    stream: options.stream,
    stop: stop_sequences,
    messages: [],
  };
  if (system !== undefined) {
    result.messages.push({ role: "system", content: blocks(system).map(textBlock).join("\n") });
  }
  for (const item of messages) {
    const { role, content } = object(item, "message");
    if (role !== "assistant" && role !== "user") throw new Error("role inválido.");
    const parts = blocks(content);
    const text: string[] = [];
    const contentParts: Json[] = [];
    let hasImage = false;
    const calls: Json[] = [];
    const toolImages: Json[] = [];
    for (const part of parts) {
      if (part.type === "tool_use" && role === "assistant") {
        calls.push({
          id: part.id, type: "function",
          function: { name: part.name, arguments: JSON.stringify(object(part.input, "tool input")) },
        });
      } else if (part.type === "tool_result" && role === "user") {
        if (typeof part.tool_use_id !== "string") throw new Error("tool_use_id inválido.");
        const toolBlocks = part.content === undefined ? [] : blocks(part.content);
        const toolText: string[] = [];
        for (const sub of toolBlocks) {
          if (sub.type === "image") toolImages.push(claudeImageBlock(sub));
          else toolText.push(textBlock(sub));
        }
        const output = toolText.join("\n");
        result.messages.push({
          role: "tool", tool_call_id: part.tool_use_id,
          content: part.is_error ? "Error: " + output : output,
        });
      } else if (part.type === "image") {
        hasImage = true;
        contentParts.push(claudeImageBlock(part));
      } else {
        const line = textBlock(part);
        text.push(line);
        contentParts.push({ type: "text", text: line });
      }
    }
    if (text.length || hasImage || calls.length) {
      result.messages.push({
        role,
        content: hasImage ? contentParts : (text.length ? text.join("\n") : null),
        ...(calls.length ? { tool_calls: calls } : {}),
      });
    }
    if (toolImages.length) {
      result.messages.push({
        role: "user",
        content: [{ type: "text", text: "Imagens retornadas pela ferramenta:" }, ...toolImages],
      });
    }
  }
  if (tools !== undefined) {
    if (!Array.isArray(tools)) throw new Error("tools deve ser uma lista.");
    result.tools = tools.map(item => {
      const tool = object(item, "tool");
      if ((tool.type && tool.type !== "custom") || typeof tool.name !== "string" || !tool.name) {
        throw new Error("Use ferramentas personalizadas com nome e input_schema.");
      }
      return {
        type: "function",
        function: { name: tool.name, description: tool.description, parameters: object(tool.input_schema, "input_schema") },
      };
    });
  }
  if (tool_choice !== undefined) {
    const choice = object(tool_choice, "tool_choice");
    if (choice.type === "tool" && typeof choice.name === "string") {
      result.tool_choice = { type: "function", function: { name: choice.name } };
    } else if (["auto", "any", "none"].includes(choice.type)) {
      result.tool_choice = choice.type === "any" ? "required" : choice.type;
    } else {
      throw new Error("tool_choice inválido.");
    }
    if (choice.disable_parallel_tool_use) result.parallel_tool_calls = false;
  }
  return result;
}

export class Completion {
  id?: string;
  created?: number;
  model?: string;
  usage?: Json;
  choices: Json[] = [];

  apply(chunk: Json) {
    if (!chunk || typeof chunk !== "object") return;
    this.id ??= chunk.id;
    this.created ??= chunk.created;
    this.model ??= chunk.model;
    if (chunk.usage) this.usage = chunk.usage;
    for (const part of chunk.choices ?? []) {
      const index = part.index ?? 0;
      const choice = this.choices[index] ??= {
        index, finish_reason: null, message: { role: "assistant", content: null },
      };
      if (part.finish_reason) choice.finish_reason = part.finish_reason;
      if (part.stop_reason != null) choice.stop_reason = part.stop_reason;
      const message = choice.message;
      if (part.delta?.content) message.content = (message.content ?? "") + part.delta.content;
      if (part.delta?.refusal) message.refusal = (message.refusal ?? "") + part.delta.refusal;
      if (part.delta?.reasoning_content) {
        message.reasoning_content = (message.reasoning_content ?? "") + part.delta.reasoning_content;
      }
      for (const delta of part.delta?.tool_calls ?? []) {
        message.tool_calls ??= [];
        const tool = message.tool_calls[delta.index ?? 0] ??= {
          type: "function", function: { name: "", arguments: "" },
        };
        tool.id ??= delta.id;
        tool.function.name += delta.function?.name ?? "";
        tool.function.arguments += delta.function?.arguments ?? "";
      }
    }
  }

  complete() {
    return this.choices.length > 0 && Array.from(this.choices).every(choice => choice?.finish_reason);
  }

  truncatedWithoutAnswer() {
    return this.choices.length > 0 && this.choices.every(({ message, finish_reason }) =>
      finish_reason === "length" && !message.content?.trim() && !message.tool_calls?.length && !message.refusal,
    );
  }

  result(): Json {
    return {
      object: "chat.completion",
      id: this.id, created: this.created, model: this.model,
      choices: this.choices,
      ...(this.usage ? { usage: this.usage } : {}),
    };
  }
}

/**
 * Traduz o `usage` do upstream (formato OpenAI) para o formato da Anthropic.
 *
 * O Playground/NVIDIA já faz cache automático de prefixo e informa os tokens
 * reaproveitados em `prompt_tokens_details.cached_tokens`. A Anthropic conta
 * esses tokens à parte (`cache_read_input_tokens`) e não os inclui em
 * `input_tokens`, então é preciso separar os dois para o cliente enxergar o
 * ganho real de cache.
 */
export function claudeUsage(usage: Json | undefined) {
  const prompt = Number(usage?.prompt_tokens ?? 0);
  const details = usage?.prompt_tokens_details;
  const cached = Number(details && typeof details === "object" ? (details as Json).cached_tokens ?? 0 : 0);
  const read = Number.isSafeInteger(cached) && cached > 0 ? cached : 0;
  return {
    input_tokens: Math.max(0, Number.isSafeInteger(prompt) ? prompt - read : 0),
    cache_read_input_tokens: read,
    cache_creation_input_tokens: 0,
    output_tokens: Number(usage?.completion_tokens ?? 0),
  };
}

export function claudeMessage(result: Json, model: Model): Json {
  const choice = result.choices?.[0];
  if (!choice?.message || !choice.finish_reason) throw new Error("Resposta de geração incompleta.");
  const message = choice.message;
  const content: Json[] = [];
  if (message.content) content.push({ type: "text", text: message.content });
  for (const tool of message.tool_calls ?? []) {
    const args = tool.function.arguments;
    let input: Json = {};
    try {
      input = object(JSON.parse(args || "{}"), "tool input");
    } catch (error) {
      if (choice.finish_reason !== "length") throw error;
    }
    content.push({ type: "tool_use", id: tool.id, name: tool.function.name, input });
  }
  const sequence = choice.finish_reason === "stop" && typeof choice.stop_reason === "string"
    ? choice.stop_reason : null;
  const reasons: Record<string, string> = {
    stop: "end_turn", length: "max_tokens", tool_calls: "tool_use", content_filter: "refusal",
  };
  return {
    id: result.id ?? "msg_" + crypto.randomUUID(),
    type: "message", role: "assistant", model, content,
    stop_reason: sequence ? "stop_sequence" : reasons[choice.finish_reason] ?? "end_turn",
    stop_sequence: sequence,
    usage: claudeUsage(result.usage),
  };
}

/** Emite eventos do protocolo Claude conforme os chunks chegam. */
export class ClaudeStream {
  private started = false;
  private index = 0;
  private textOpen = false;

  constructor(private model: Model, private send: (type: string, data: Json) => void) {}

  private start(message: Json) {
    if (this.started) return;
    this.started = true;
    this.send("message_start", {
      message: {
        ...message, content: [], stop_reason: null, stop_sequence: null,
        usage: { ...message.usage, output_tokens: 0 },
      },
    });
  }

  chunk(event: Json) {
    const delta = event?.choices?.[0]?.delta;
    if (!delta?.content) return;
    this.start({
      id: event.id, type: "message", role: "assistant", model: this.model, content: [],
      stop_reason: null, stop_sequence: null, usage: { input_tokens: 0, output_tokens: 0 },
    });
    if (!this.textOpen) {
      this.send("content_block_start", { index: this.index, content_block: { type: "text", text: "" } });
      this.textOpen = true;
    }
    this.send("content_block_delta", {
      index: this.index, delta: { type: "text_delta", text: delta.content },
    });
  }

  finish(message: Json) {
    if (this.textOpen) {
      this.send("content_block_stop", { index: this.index });
      this.textOpen = false;
      this.index++;
    }
    const already = this.index > 0;
    this.start(message);
    for (const block of message.content ?? []) {
      if (already && block.type === "text") continue;
      const isTool = block.type === "tool_use";
      this.send("content_block_start", {
        index: this.index, content_block: isTool ? { ...block, input: {} } : { ...block, text: "" },
      });
      this.send("content_block_delta", {
        index: this.index,
        delta: isTool
          ? { type: "input_json_delta", partial_json: JSON.stringify(block.input) }
          : { type: "text_delta", text: block.text },
      });
      this.send("content_block_stop", { index: this.index });
      this.index++;
    }
    this.send("message_delta", {
      delta: { stop_reason: message.stop_reason, stop_sequence: message.stop_sequence },
      // `claudeMessage` já devolve o `usage` no formato da Anthropic (com cache).
      usage: message.usage,
    });
    this.send("message_stop", {});
  }
}

function normalizeStatus(status: number) {
  if (status === 529) return 503;
  if (status === 499) return 499;
  if (status < 400 || status > 599) return 502;
  return status;
}

export function errorResponse(claude: boolean, status: number, message: string, headers?: HeadersInit) {
  const code = normalizeStatus(status);
  const type = ({
    400: "invalid_request_error", 401: "authentication_error", 403: "permission_error",
    404: "not_found_error", 413: "request_too_large", 422: "invalid_request_error",
    429: "rate_limit_error", 503: "overloaded_error", 504: "timeout_error",
  } as Record<number, string>)[code] ?? "api_error";
  const error = { type, message };
  return Response.json(claude ? { type: "error", error } : { error }, { status: code, headers });
}

export function failureHeaders(error: unknown, gate: Pick<Gate, "retryAfter">): HeadersInit | undefined {
  if (!(error instanceof UpstreamError)) return undefined;
  if (![429, 503, 529].includes(error.status)) return undefined;
  return { "retry-after": error.headers["retry-after"] || String(gate.retryAfter()) };
}

export function errorFrame(claude: boolean, error: unknown) {
  const status = error instanceof UpstreamError ? normalizeStatus(error.status) : 502;
  const type = ({
    400: "invalid_request_error", 401: "authentication_error", 403: "permission_error",
    404: "not_found_error", 413: "request_too_large", 422: "invalid_request_error",
    429: "rate_limit_error", 503: "overloaded_error", 504: "timeout_error",
  } as Record<number, string>)[status] ?? "api_error";
  const message = (error instanceof Error ? error.message : String(error)).split("\n")[0];
  if (claude) {
    return "event: error\ndata: " + JSON.stringify({ type: "error", error: { type, message } }) + "\n\n";
  }
  return "data: " + JSON.stringify({ error: { type, message } }) + "\n\ndata: [DONE]\n\n";
}

export const streamHeaders = {
  "content-type": "text/event-stream",
  "cache-control": "no-cache",
  "x-accel-buffering": "no",
};

export function streamFailure(claude: boolean, status: number, message: string, headers?: HeadersInit) {
  const responseHeaders = new Headers(headers);
  for (const [name, value] of Object.entries(streamHeaders)) responseHeaders.set(name, value);
  return new Response(errorFrame(claude, new UpstreamError(status, message)), { headers: responseHeaders });
}
