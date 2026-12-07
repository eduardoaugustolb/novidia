import type { Model } from "../models";
import type { Json } from "./types";

export type LiveChatTransport = "playground" | "nvidia-api";
export type LiveChatStatus = "running" | "completed" | "failed" | "cancelled";

export type LiveChatToolCall = {
  index: number;
  id?: string;
  name: string;
  arguments: string;
};

export type LiveChatMessage = {
  role: string;
  content: string;
  tool_calls?: LiveChatToolCall[];
  tool_call_id?: string;
  truncated?: boolean;
  original_length?: number;
};

export type LiveChatAssistantState = {
  content: string;
  reasoning: string;
  refusal: string;
  tool_calls: LiveChatToolCall[];
  truncated: boolean;
};

export type LiveChatSnapshot = {
  id: string;
  account: string;
  transport: LiveChatTransport;
  model: Model;
  status: LiveChatStatus;
  started_at: string;
  finished_at: string | null;
  duration_ms: number;
  finish_reason: string | null;
  error: string | null;
  usage: Json | null;
  messages: LiveChatMessage[];
  assistant: LiveChatAssistantState;
};

export type LiveChatStreamEvent =
  | {
    type: "delta";
    account: string;
    transport: LiveChatTransport;
    content_delta?: string;
    reasoning_delta?: string;
    refusal_delta?: string;
    tool_call_deltas?: Array<{ index: number; id?: string; name_delta?: string; arguments_delta?: string }>;
    finish_reason?: string | null;
    usage?: Json | null;
    truncated?: boolean;
  }
  | { type: "reset"; account: string; transport: LiveChatTransport }
  | { type: "done"; snapshot: LiveChatSnapshot };

export type AccountActivity = {
  current_model: Model | null;
  active_models: Model[];
  active_chat_id: string | null;
  active_chat_has_output: boolean;
  latest_chat_id: string | null;
  latest_model: Model | null;
};

const MAX_COMPLETED_CHATS = 30;
const CHAT_TTL_MS = 15 * 60_000;
const MAX_MESSAGE_CHARS = 24_000;
const MAX_TOTAL_INPUT_CHARS = 256_000;
const MAX_ASSISTANT_CHARS = 256_000;

function extractText(content: unknown): string {
  if (typeof content === "string") return content;
  if (!Array.isArray(content)) return content == null ? "" : JSON.stringify(content);
  return content
    .map(part => {
      if (typeof part === "string") return part;
      if (part && typeof part === "object") {
        if (typeof (part as Json).text === "string") return (part as Json).text;
        if (typeof (part as Json).content === "string") return (part as Json).content;
      }
      return "";
    })
    .filter(Boolean)
    .join("\n");
}

function sanitizeMessages(rawMessages: unknown): LiveChatMessage[] {
  if (!Array.isArray(rawMessages)) return [];
  let remaining = MAX_TOTAL_INPUT_CHARS;
  const result: LiveChatMessage[] = [];
  for (const item of rawMessages) {
    if (!item || typeof item !== "object") continue;
    const msg = item as Json;
    const role = typeof msg.role === "string" ? msg.role : "user";
    const fullText = extractText(msg.content);
    const originalLength = fullText.length;
    const cap = Math.min(MAX_MESSAGE_CHARS, Math.max(0, remaining));
    let text = fullText;
    let truncated = false;
    if (fullText.length > cap) {
      text = fullText.slice(0, cap);
      truncated = true;
    }
    remaining = Math.max(0, remaining - text.length);

    const toolCalls = Array.isArray(msg.tool_calls)
      ? msg.tool_calls.map((call: Json, idx: number): LiveChatToolCall => {
        const rawArgs = typeof call?.function?.arguments === "string"
          ? call.function.arguments
          : typeof call?.arguments === "string"
            ? call.arguments
            : "";
        return {
          index: Number.isInteger(call?.index) ? call.index : idx,
          ...(typeof call?.id === "string" ? { id: call.id } : {}),
          name: String(call?.function?.name ?? call?.name ?? ""),
          arguments: rawArgs.length > 8_000 ? rawArgs.slice(0, 8_000) + "…" : rawArgs,
        };
      })
      : undefined;

    result.push({
      role,
      content: text,
      ...(toolCalls?.length ? { tool_calls: toolCalls } : {}),
      ...(typeof msg.tool_call_id === "string" ? { tool_call_id: msg.tool_call_id } : {}),
      ...(truncated ? { truncated: true, original_length: originalLength } : {}),
    });
  }
  return result;
}

function emptyAssistant(): LiveChatAssistantState {
  return { content: "", reasoning: "", refusal: "", tool_calls: [], truncated: false };
}

type ChatRecord = {
  id: string;
  account: string;
  transport: LiveChatTransport;
  model: Model;
  status: LiveChatStatus;
  startedAtMs: number;
  started_at: string;
  finishedAtMs: number | null;
  finished_at: string | null;
  finish_reason: string | null;
  error: string | null;
  usage: Json | null;
  messages: LiveChatMessage[];
  assistant: LiveChatAssistantState;
  subscribers: Set<(event: LiveChatStreamEvent) => void>;
};

export function createLiveChatStore(options: { now?: () => number; maxCompleted?: number } = {}) {
  const nowFn = options.now ?? (() => Date.now());
  const maxCompleted = options.maxCompleted ?? MAX_COMPLETED_CHATS;

  let sequence = 0;
  const chats = new Map<string, ChatRecord>();
  const activeByAccount = new Map<string, Set<string>>();
  const latestByAccount = new Map<string, { id: string; model: Model; updatedAt: number }>();

  const toSnapshot = (chat: ChatRecord): LiveChatSnapshot => ({
    id: chat.id,
    account: chat.account,
    transport: chat.transport,
    model: chat.model,
    status: chat.status,
    started_at: chat.started_at,
    finished_at: chat.finished_at,
    duration_ms: Math.max(0, (chat.finishedAtMs ?? nowFn()) - chat.startedAtMs),
    finish_reason: chat.finish_reason,
    error: chat.error,
    usage: chat.usage,
    messages: chat.messages,
    assistant: {
      ...chat.assistant,
      tool_calls: chat.assistant.tool_calls.map(tc => ({ ...tc })),
    },
  });

  const addActive = (account: string, chatId: string) => {
    let set = activeByAccount.get(account);
    if (!set) {
      set = new Set();
      activeByAccount.set(account, set);
    }
    set.add(chatId);
  };

  const removeActive = (account: string, chatId: string) => {
    const set = activeByAccount.get(account);
    if (!set) return;
    set.delete(chatId);
    if (!set.size) activeByAccount.delete(account);
  };

  const prune = () => {
    const now = nowFn();
    const completed: ChatRecord[] = [];
    for (const chat of chats.values()) {
      if (chat.status === "running") continue;
      if (chat.subscribers.size === 0 && chat.finishedAtMs !== null && now - chat.finishedAtMs > CHAT_TTL_MS) {
        chats.delete(chat.id);
        continue;
      }
      completed.push(chat);
    }
    if (completed.length > maxCompleted) {
      completed.sort((a, b) => (a.finishedAtMs ?? a.startedAtMs) - (b.finishedAtMs ?? b.startedAtMs));
      const excess = completed.length - maxCompleted;
      for (let i = 0; i < excess; i++) {
        const old = completed[i];
        if (old.subscribers.size === 0) chats.delete(old.id);
      }
    }
  };

  const emit = (chat: ChatRecord, event: LiveChatStreamEvent) => {
    if (!chat.subscribers.size) return;
    for (const listener of [...chat.subscribers]) {
      try { listener(event); } catch { /* assinante fechado */ }
    }
  };

  function start(input: {
    account: string;
    transport: LiveChatTransport;
    model: Model;
    messages: unknown;
  }): string {
    prune();
    const now = nowFn();
    const id = `chat_${++sequence}_${crypto.randomUUID().slice(0, 8)}`;
    const chat: ChatRecord = {
      id,
      account: input.account,
      transport: input.transport,
      model: input.model,
      status: "running",
      startedAtMs: now,
      started_at: new Date(now).toISOString(),
      finishedAtMs: null,
      finished_at: null,
      finish_reason: null,
      error: null,
      usage: null,
      messages: sanitizeMessages(input.messages),
      assistant: emptyAssistant(),
      subscribers: new Set(),
    };
    chats.set(id, chat);
    addActive(input.account, id);
    latestByAccount.set(input.account, { id, model: input.model, updatedAt: now });
    return id;
  }

  function switchAccount(chatId: string, nextAccount: string, nextTransport: LiveChatTransport) {
    const chat = chats.get(chatId);
    if (!chat || chat.status !== "running") return;
    if (chat.account !== nextAccount) {
      removeActive(chat.account, chatId);
      chat.account = nextAccount;
      addActive(nextAccount, chatId);
    }
    chat.transport = nextTransport;
    chat.assistant = emptyAssistant();
    chat.finish_reason = null;
    chat.usage = null;
    latestByAccount.set(nextAccount, { id: chatId, model: chat.model, updatedAt: nowFn() });
    emit(chat, { type: "reset", account: chat.account, transport: chat.transport });
  }

  function resetAssistant(chatId: string) {
    const chat = chats.get(chatId);
    if (!chat || chat.status !== "running") return;
    chat.assistant = emptyAssistant();
    chat.finish_reason = null;
    chat.usage = null;
    emit(chat, { type: "reset", account: chat.account, transport: chat.transport });
  }

  function appendCapped(current: string, delta: string, usedTotal: number): { next: string; appended: string; hitCap: boolean } {
    const remaining = Math.max(0, MAX_ASSISTANT_CHARS - usedTotal);
    if (!delta || remaining <= 0) return { next: current, appended: "", hitCap: Boolean(delta) };
    const piece = delta.length > remaining ? delta.slice(0, remaining) : delta;
    return { next: current + piece, appended: piece, hitCap: delta.length > remaining };
  }

  function pushEvent(chatId: string, chunk: Json) {
    const chat = chats.get(chatId);
    if (!chat || chat.status !== "running" || !chunk || typeof chunk !== "object") return;

    const choice = chunk.choices?.[0];
    const delta = choice?.delta;
    let changed = false;
    const streamEvent: Extract<LiveChatStreamEvent, { type: "delta" }> = {
      type: "delta",
      account: chat.account,
      transport: chat.transport,
    };

    const usedChars = () =>
      chat.assistant.content.length + chat.assistant.reasoning.length + chat.assistant.refusal.length;

    if (typeof delta?.reasoning_content === "string" && delta.reasoning_content) {
      const res = appendCapped(chat.assistant.reasoning, delta.reasoning_content, usedChars());
      chat.assistant.reasoning = res.next;
      if (res.appended) { streamEvent.reasoning_delta = res.appended; changed = true; }
      if (res.hitCap) { chat.assistant.truncated = true; streamEvent.truncated = true; changed = true; }
    }
    if (typeof delta?.content === "string" && delta.content) {
      const res = appendCapped(chat.assistant.content, delta.content, usedChars());
      chat.assistant.content = res.next;
      if (res.appended) { streamEvent.content_delta = res.appended; changed = true; }
      if (res.hitCap) { chat.assistant.truncated = true; streamEvent.truncated = true; changed = true; }
    }
    if (typeof delta?.refusal === "string" && delta.refusal) {
      const res = appendCapped(chat.assistant.refusal, delta.refusal, usedChars());
      chat.assistant.refusal = res.next;
      if (res.appended) { streamEvent.refusal_delta = res.appended; changed = true; }
      if (res.hitCap) { chat.assistant.truncated = true; streamEvent.truncated = true; changed = true; }
    }
    if (Array.isArray(delta?.tool_calls) && delta.tool_calls.length) {
      const deltas: NonNullable<typeof streamEvent.tool_call_deltas> = [];
      for (const item of delta.tool_calls) {
        const idx = Number.isInteger(item?.index) ? item.index : 0;
        let target = chat.assistant.tool_calls.find(tc => tc.index === idx);
        if (!target) {
          target = { index: idx, name: "", arguments: "" };
          chat.assistant.tool_calls.push(target);
          chat.assistant.tool_calls.sort((a, b) => a.index - b.index);
        }
        const id = typeof item?.id === "string" ? item.id : undefined;
        if (id && !target.id) target.id = id;
        const nameDelta = typeof item?.function?.name === "string" ? item.function.name : "";
        const argsDelta = typeof item?.function?.arguments === "string" ? item.function.arguments : "";
        target.name += nameDelta;
        if (target.arguments.length < 16_000 && argsDelta) {
          target.arguments += argsDelta.slice(0, 16_000 - target.arguments.length);
        }
        if (id || nameDelta || argsDelta) {
          deltas.push({
            index: idx,
            ...(id ? { id } : {}),
            ...(nameDelta ? { name_delta: nameDelta } : {}),
            ...(argsDelta ? { arguments_delta: argsDelta } : {}),
          });
        }
      }
      if (deltas.length) {
        streamEvent.tool_call_deltas = deltas;
        changed = true;
      }
    }
    if (choice?.finish_reason) {
      chat.finish_reason = String(choice.finish_reason);
      streamEvent.finish_reason = chat.finish_reason;
      changed = true;
    }
    if (chunk.usage) {
      chat.usage = chunk.usage;
      streamEvent.usage = chunk.usage;
      changed = true;
    }

    if (changed) emit(chat, streamEvent);
  }

  function finish(
    chatId: string,
    status: Exclude<LiveChatStatus, "running">,
    details: { error?: string; finish_reason?: string | null; usage?: Json } = {},
  ) {
    const chat = chats.get(chatId);
    if (!chat || chat.status !== "running") return;
    const now = nowFn();
    chat.status = status;
    chat.finishedAtMs = now;
    chat.finished_at = new Date(now).toISOString();
    if (details.error) chat.error = details.error;
    if (details.finish_reason !== undefined) chat.finish_reason = details.finish_reason;
    if (details.usage !== undefined) chat.usage = details.usage;
    removeActive(chat.account, chatId);
    latestByAccount.set(chat.account, { id: chatId, model: chat.model, updatedAt: now });
    emit(chat, { type: "done", snapshot: toSnapshot(chat) });
    chat.subscribers.clear();
    prune();
  }

  function accountActivity(account: string): AccountActivity {
    const activeSet = activeByAccount.get(account);
    const activeIds = activeSet ? [...activeSet] : [];
    const activeChats = activeIds
      .map(id => chats.get(id))
      .filter((chat): chat is ChatRecord => Boolean(chat && chat.status === "running"));
    const latestActive = activeChats.at(-1) ?? null;
    const assistant = latestActive?.assistant;
    const activeModels = [...new Set(activeChats.map(chat => chat.model))];
    const latest = latestByAccount.get(account);
    const latestValid = latest && chats.has(latest.id) ? latest : null;
    return {
      current_model: latestActive?.model ?? null,
      active_models: activeModels,
      active_chat_id: latestActive?.id ?? null,
      active_chat_has_output: Boolean(assistant && (
        assistant.content || assistant.reasoning || assistant.refusal
        || assistant.tool_calls.some(call => call.name || call.arguments)
      )),
      latest_chat_id: latestValid?.id ?? null,
      latest_model: latestValid?.model ?? null,
    };
  }

  function get(chatId: string): LiveChatSnapshot | undefined {
    const chat = chats.get(chatId);
    return chat ? toSnapshot(chat) : undefined;
  }

  function subscribe(
    chatId: string,
    listener: (event: LiveChatStreamEvent) => void,
  ): { snapshot: LiveChatSnapshot; unsubscribe: () => void } | undefined {
    const chat = chats.get(chatId);
    if (!chat) return undefined;
    if (chat.status === "running") {
      chat.subscribers.add(listener);
    }
    return {
      snapshot: toSnapshot(chat),
      unsubscribe: () => {
        chat.subscribers.delete(listener);
        prune();
      },
    };
  }

  return {
    start,
    switchAccount,
    resetAssistant,
    pushEvent,
    finish,
    accountActivity,
    get,
    subscribe,
  };
}

export type LiveChatStore = ReturnType<typeof createLiveChatStore>;
