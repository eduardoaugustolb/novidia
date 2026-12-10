import { estimateTokens } from "../telemetry";
import type { Json } from "./types";

export type ContextOptimizationStage =
  | "none"
  | "observation_masking"
  | "tool_pruning"
  | "sliding_window";

export type ContextPolicy = {
  /** Acima deste limite (em tokens aproximados), aplica observation masking em resultados antigos. */
  softBudgetTokens: number;
  /** Teto alvo após poda/mascaramento; acima dele, aplica poda de recentes e janela deslizante. */
  hardBudgetTokens: number;
  /** Quantidade de resultados de ferramentas mais recentes preservados na íntegra. */
  keepRecentToolResults: number;
  /** Quantidade de mensagens finais preservadas na janela deslizante. */
  keepRecentMessages: number;
  /** Limite mínimo de caracteres para mascarar uma observação antiga de ferramenta. */
  minMaskChars: number;
  /** Limite máximo de caracteres para resultados de ferramenta recentes quando acima do teto. */
  recentToolMaxChars: number;
  /** Quantidade máxima de imagens preservadas nos turnos mais recentes. */
  maxRecentImages: number;
};

export type ContextOptimizationReport = {
  messages: Json[];
  compacted: boolean;
  stage: ContextOptimizationStage;
  tokensBefore: number;
  tokensAfter: number;
  maskedObservations: number;
  prunedObservations: number;
  droppedMessages: number;
  omittedImages: number;
};

export const DEFAULT_CONTEXT_POLICY: ContextPolicy = {
  softBudgetTokens: 32_000,
  hardBudgetTokens: 84_000,
  keepRecentToolResults: 6,
  keepRecentMessages: 8,
  minMaskChars: 320,
  recentToolMaxChars: 8_000,
  maxRecentImages: 2,
};

/**
 * Deriva o orçamento de contexto adaptado à janela do modelo alvo, mantendo
 * um teto de eficiência para preservar TTFT baixo e evitar context rot.
 */
export function policyForModel(modelContextLength?: number | null, requestedOutput?: number): ContextPolicy {
  if (!modelContextLength || modelContextLength <= 0) {
    return DEFAULT_CONTEXT_POLICY;
  }
  const reserve = requestedOutput !== undefined && Number.isSafeInteger(requestedOutput) && requestedOutput > 0
    ? requestedOutput
    : Math.min(4_096, Math.ceil(modelContextLength * 0.1));
  const hard = Math.max(1, modelContextLength - reserve);
  const soft = Math.min(DEFAULT_CONTEXT_POLICY.softBudgetTokens, hard);
  return {
    ...DEFAULT_CONTEXT_POLICY,
    softBudgetTokens: soft,
    hardBudgetTokens: hard,
  };
}

export function estimateMessagesTokens(messages: Json[], tools?: unknown): number {
  let total = 0;
  for (const msg of messages) {
    total += 4 + estimateMessageTokens(msg);
  }
  if (Array.isArray(tools) && tools.length > 0) {
    total += estimateTokens(tools);
  }
  return total;
}

function estimateMessageTokens(message: Json): number {
  if (!message || typeof message !== "object") return 0;
  let total = 0;
  if (typeof message.content === "string") {
    total += estimateTokens(message.content);
  } else if (Array.isArray(message.content)) {
    for (const part of message.content) {
      if (!part || typeof part !== "object") continue;
      if (typeof part.text === "string") {
        total += estimateTokens(part.text);
      } else if (part.type === "image_url" || part.type === "image") {
        // Imagens custam ~1k tokens equivalentes no contexto/latência.
        total += 1_000;
      } else {
        total += estimateTokens(part);
      }
    }
  }
  if (Array.isArray(message.tool_calls)) {
    total += estimateTokens(message.tool_calls);
  }
  return total;
}

function contentCharLength(content: unknown): number {
  if (typeof content === "string") return content.length;
  if (!Array.isArray(content)) return 0;
  let total = 0;
  for (const part of content) {
    if (part && typeof part === "object" && typeof part.text === "string") {
      total += part.text.length;
    }
  }
  return total;
}

function contentToText(content: unknown): string {
  if (typeof content === "string") return content;
  if (!Array.isArray(content)) return "";
  return content
    .map(part => (part && typeof part === "object" && typeof part.text === "string" ? part.text : ""))
    .filter(Boolean)
    .join("\n");
}

function hasImagePart(part: unknown): boolean {
  if (!part || typeof part !== "object") return false;
  const p = part as Json;
  return Boolean(p.type === "image_url" || p.type === "image" || p.image_url);
}

/**
 * Otimiza `messages` para velocidade e estabilidade de contexto:
 * 1. Abaixo do `softBudgetTokens`: não altera nada (preserva KV/prefix cache).
 * 2. Acima do `softBudgetTokens`: aplica Observation Masking nos `tool` antigos
 *    e remove imagens antigas fora dos turnos recentes.
 * 3. Ainda acima do `hardBudgetTokens`: poda resultados gigantes recentes e,
 *    se necessário, aplica janela deslizante preservando pares `tool_calls`/`tool`.
 */
function toolResultAsUserMessage(message: Json): Json {
  const content = message.content;
  if (Array.isArray(content)) {
    const parts: Json[] = [{ type: "text", text: "[Resultado de ferramenta]" }];
    for (const part of content) {
      if (!part || typeof part !== "object") continue;
      const block = part as Json;
      if (typeof block.text === "string") parts.push({ type: "text", text: block.text });
      else if (block.type === "image_url" || block.type === "image" || block.image_url) parts.push(block);
    }
    return parts.length > 1
      ? { role: "user", content: parts }
      : { role: "user", content: "[Resultado de ferramenta vazio]" };
  }
  const text = typeof content === "string" ? content : "";
  return { role: "user", content: text ? `[Resultado de ferramenta]\n${text}` : "[Resultado de ferramenta vazio]" };
}

function canonicalCallId(value: unknown, fallback: string): string {
  if (typeof value === "string" && value.length > 0) return value;
  if (typeof value === "number" || typeof value === "bigint") return String(value);
  return fallback;
}

/**
 * O serviço de inferência da NVIDIA recusa (`400`) uma mensagem `tool` sem
 * `tool_call_id` de texto ou sem um `assistant` com `tool_calls` antes dela.
 * Históricos compactados produzem esse formato facilmente. Ids numéricos são
 * convertidos para texto e a mensagem órfã vira texto de usuário, preservando
 * a observação sem quebrar o turno.
 */
export function sanitizeToolMessages(messages: Json[]): Json[] {
  let sawToolCalls = false;
  const sanitized: Json[] = [];
  for (const message of messages) {
    if (message?.role === "assistant" && Array.isArray(message.tool_calls) && message.tool_calls.length > 0) {
      sawToolCalls = true;
      const toolCalls = (message.tool_calls as unknown[]).map((call, index) => {
        if (!call || typeof call !== "object") return call;
        const id = canonicalCallId((call as Json).id, `call_${sanitized.length}_${index}`);
        return { ...(call as Json), id };
      });
      sanitized.push({ ...message, tool_calls: toolCalls });
      continue;
    }
    if (message?.role === "tool") {
      const id = canonicalCallId((message as Json).tool_call_id, "");
      if (sawToolCalls && id) {
        sanitized.push({ ...message, tool_call_id: id });
        continue;
      }
      sanitized.push(toolResultAsUserMessage(message as Json));
      continue;
    }
    sanitized.push(message);
  }
  return sanitized;
}

export function optimizeContextMessages(
  messages: Json[],
  options?: {
    tools?: unknown;
    policy?: Partial<ContextPolicy>;
    modelContextLength?: number | null;
    requestedOutput?: number;
  },
): ContextOptimizationReport {
  const basePolicy = policyForModel(options?.modelContextLength, options?.requestedOutput);
  const policy: ContextPolicy = { ...basePolicy, ...options?.policy };
  const toolsTokens = Array.isArray(options?.tools) && options.tools.length > 0
    ? estimateTokens(options.tools)
    : 0;
  const tokensBefore = estimateMessagesTokens(messages) + toolsTokens;

  if (tokensBefore <= policy.softBudgetTokens) {
    return {
      messages,
      compacted: false,
      stage: "none",
      tokensBefore,
      tokensAfter: tokensBefore,
      maskedObservations: 0,
      prunedObservations: 0,
      droppedMessages: 0,
      omittedImages: 0,
    };
  }

  let working = messages.map(msg => ({ ...msg }));
  let stage: ContextOptimizationStage = "observation_masking";
  let maskedObservations = 0;
  let prunedObservations = 0;
  let droppedMessages = 0;
  let omittedImages = 0;

  // Estágio 1a: limita imagens antigas mantendo apenas as `maxRecentImages` mais recentes.
  let imageIndices: Array<{ msgIdx: number; partIdx: number }> = [];
  for (let i = 0; i < working.length; i++) {
    const content = working[i]?.content;
    if (!Array.isArray(content)) continue;
    for (let j = 0; j < content.length; j++) {
      if (hasImagePart(content[j])) {
        imageIndices.push({ msgIdx: i, partIdx: j });
      }
    }
  }
  if (imageIndices.length > policy.maxRecentImages) {
    const omitCount = imageIndices.length - policy.maxRecentImages;
    const toOmitByMsg = new Map<number, Set<number>>();
    for (const item of imageIndices.slice(0, omitCount)) {
      if (!toOmitByMsg.has(item.msgIdx)) toOmitByMsg.set(item.msgIdx, new Set());
      toOmitByMsg.get(item.msgIdx)!.add(item.partIdx);
    }
    for (const [msgIdx, partSet] of toOmitByMsg.entries()) {
      const content = working[msgIdx].content as unknown[];
      working[msgIdx] = {
        ...working[msgIdx],
        content: content.map((part, idx) =>
          partSet.has(idx)
            ? { type: "text", text: "[Imagem de turno anterior omitida para acelerar o contexto]" }
            : part,
        ),
      };
      omittedImages += partSet.size;
    }
  }

  // Estágio 1b: Observation Masking (JetBrains "The Complexity Trap") em `role === "tool"` antigos.
  const toolMessageIndices: number[] = [];
  for (let i = 0; i < working.length; i++) {
    if (working[i]?.role === "tool") {
      toolMessageIndices.push(i);
    }
  }
  const protectedTools = Math.min(policy.keepRecentToolResults, toolMessageIndices.length);
  const maskUntil = toolMessageIndices.length - protectedTools;
  let tokensAfter = estimateMessagesTokens(working) + toolsTokens;
  for (let k = 0; k < maskUntil && tokensAfter > policy.softBudgetTokens; k++) {
    const idx = toolMessageIndices[k];
    const chars = contentCharLength(working[idx].content);
    const text = contentToText(working[idx].content);
    if (chars > policy.minMaskChars && !text.startsWith("<skill_content ") && !/\berro\b|\bfailed\b|exit code: [1-9]/i.test(text.slice(-300))) {
      const spillReference = text.match(/^\.\.\. \[output spilled: [^\n]+$/m)?.[0];
      if (spillReference === text) continue;
      const before = estimateMessageTokens(working[idx]);
      working[idx] = {
        ...working[idx],
        content: spillReference ?? `[Observação anterior omitida para acelerar o contexto (~${chars} chars). Releia se necessário.]`,
      };
      tokensAfter -= before - estimateMessageTokens(working[idx]);
      maskedObservations++;
    }
  }

  if (tokensAfter <= policy.hardBudgetTokens) {
    return {
      messages: working,
      compacted: maskedObservations > 0 || omittedImages > 0,
      stage: maskedObservations > 0 || omittedImages > 0 ? stage : "none",
      tokensBefore,
      tokensAfter,
      maskedObservations,
      prunedObservations,
      droppedMessages,
      omittedImages,
    };
  }

  // Estágio 2: Poda head+tail dos resultados de ferramenta recentes ainda gigantes.
  stage = "tool_pruning";
  for (let k = maskUntil; k < toolMessageIndices.length; k++) {
    const idx = toolMessageIndices[k];
    const text = contentToText(working[idx].content);
    if (text.length > policy.recentToolMaxChars) {
      const headChars = Math.floor(policy.recentToolMaxChars * 0.55);
      const tailChars = Math.floor(policy.recentToolMaxChars * 0.25);
      const pruned = `${text.slice(0, headChars)}\n\n[... ${text.length - headChars - tailChars} chars podados pelo orçamento de contexto ...]\n\n${text.slice(text.length - tailChars)}`;
      working[idx] = {
        ...working[idx],
        content: pruned,
      };
      prunedObservations++;
    }
  }

  tokensAfter = estimateMessagesTokens(working) + toolsTokens;
  if (tokensAfter <= policy.hardBudgetTokens) {
    return {
      messages: working,
      compacted: true,
      stage,
      tokensBefore,
      tokensAfter,
      maskedObservations,
      prunedObservations,
      droppedMessages,
      omittedImages,
    };
  }

  // Estágio 3: Janela deslizante segura por pares `assistant(tool_calls)` -> `tool`.
  stage = "sliding_window";
  const prefixEnd = (() => {
    let end = 0;
    while (end < working.length && (working[end]?.role === "system" || working[end]?.role === "developer")) {
      end++;
    }
    if (end < working.length && working[end]?.role === "user") {
      end++;
    }
    return end;
  })();

  let tailStart = Math.max(prefixEnd, working.length - policy.keepRecentMessages);
  // Nunca começa a cauda em uma mensagem `tool` órfã.
  while (tailStart > prefixEnd && working[tailStart]?.role === "tool") {
    tailStart--;
  }

  // Se ainda estiver acima do hardBudgetTokens, avança `tailStart` em blocos atômicos até caber (mantendo pelo menos 2 mensagens na cauda).
  const minTail = Math.min(2, working.length - prefixEnd);
  const maxTailStart = Math.max(prefixEnd, working.length - minTail);
  const keepMiddleMessage = (msg: Json) => ["system", "developer", "user"].includes(msg.role);
  while (tailStart < maxTailStart) {
    const candidate = [
      ...working.slice(0, prefixEnd),
      ...working.slice(prefixEnd, tailStart).filter(keepMiddleMessage),
      { role: "system", content: `[... ${tailStart - prefixEnd} mensagens intermediárias omitidas pelo orçamento de contexto ...]` },
      ...working.slice(tailStart),
    ];
    if (estimateMessagesTokens(candidate) + toolsTokens <= policy.hardBudgetTokens) {
      break;
    }
    let next = tailStart + 1;
    while (working[next]?.role === "tool") {
      next++;
    }
    if (next > maxTailStart) break;
    tailStart = next;
  }

  if (tailStart > prefixEnd) {
    const middle = working.slice(prefixEnd, tailStart);
    const kept = middle.filter(keepMiddleMessage);
    droppedMessages = middle.length - kept.length;
    if (droppedMessages > 0) {
      working = [
        ...working.slice(0, prefixEnd),
        ...kept,
        {
          role: "system",
          content: `[... ${droppedMessages} mensagens intermediárias omitidas pelo orçamento de contexto ...]`,
        },
        ...working.slice(tailStart),
      ];
    }
  }

  tokensAfter = estimateMessagesTokens(working) + toolsTokens;
  return {
    messages: working,
    compacted: maskedObservations + prunedObservations + droppedMessages + omittedImages > 0,
    stage,
    tokensBefore,
    tokensAfter,
    maskedObservations,
    prunedObservations,
    droppedMessages,
    omittedImages,
  };
}
