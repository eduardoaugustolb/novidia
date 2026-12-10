/* ------------------------------------------------------------------ *
 * Telemetria local
 *
 * O proxy enxerga apenas o tráfego do LLM. Para recuperar o máximo de
 * informação possível sem inventar números, o classificador usa três fontes:
 *
 *  1. Definições de ferramentas (`tools[]`) — nomes, tipo e tamanho.
 *  2. Mensagens — prompts, blocos de skill e resultados de ferramentas.
 *  3. Relato do cliente — POST /dashboard/telemetry, com tempos reais.
 *
 * Tokens do provedor (`usage`) têm prioridade. Quando o provedor não informa
 * o consumo, as categorias usam uma estimativa explícita e o evento fica
 * marcado como não medido.
 * ------------------------------------------------------------------ */

export type Json = Record<string, any>;

export type ItemKind = "tool" | "mcp" | "skill";

export type NamedItem = {
  kind: ItemKind | "prompt";
  name: string;
  tokens: number;
};

export type RequestAnalysis = {
  /** Definições declaradas na requisição (tools, mcp e skills). */
  declared: NamedItem[];
  /** Blocos de prompt por papel do sistema. */
  prompts: { role: string; name: string; tokens: number }[];
  /** Resultados de ferramentas presentes no histórico da conversa. */
  results: NamedItem[];
  /** Chamadas de ferramenta declaradas pelo modelo em turnos anteriores. */
  calls: { id: string; kind: ItemKind; name: string; tokens: number }[];
  /** Soma estimada de tudo que entrou no contexto. */
  estimatedInput: number;
  /** Skills detectadas em prompts de sistema. */
  skills: NamedItem[];
};

/** Estimativa de tokens: palavras ascii + caracteres densos. */
export function estimateTokens(value: unknown): number {
  const text = typeof value === "string" ? value : JSON.stringify(value ?? "");
  if (!text) return 0;
  let ascii = 0;
  let dense = 0;
  for (const char of text) {
    const code = char.codePointAt(0) ?? 0;
    if (code < 128) ascii++;
    else dense++;
  }
  const words = (text.match(/[A-Za-z0-9_'-]+/g) ?? []).length;
  const punctuation = Math.max(0, ascii - words);
  return Math.max(1, Math.ceil(words * 1.3 + punctuation * 0.35 + dense * 0.9));
}

/** `mcp__servidor__ferramenta` vira servidor MCP; `skill__x` vira skill. */
export function classifyName(name: string): { kind: ItemKind; name: string } {
  const clean = String(name ?? "").trim();
  if (/^mcp__/i.test(clean)) {
    const parts = clean.split("__");
    const server = parts[1] || clean;
    return { kind: "mcp", name: server };
  }
  if (/^skills?(__|[-_:.]|$)/i.test(clean)) {
    const parts = clean.split(/__|[-_:.]/);
    return { kind: "skill", name: parts[1] || clean };
  }
  return { kind: "tool", name: clean };
}

const skillPatterns = [
  /<skill(?:-loaded)?\s+name=["']([^"']+)["'][^>]*>/gi,
  /^#{1,4}\s*skill\s*:\s*(.+)$/gim,
  /^skill\s+tool\s+loaded\s*:\s*(.+)$/gim,
  /^\s*skill:\s*(.+)$/gim,
];

/** Nomes de skills injetados no prompt de sistema. */
export function detectSkills(text: string): string[] {
  const names = new Set<string>();
  for (const pattern of skillPatterns) {
    pattern.lastIndex = 0;
    for (const match of text.matchAll(pattern)) {
      const name = String(match[1] ?? "").trim();
      if (name) names.add(name.split("\n")[0].slice(0, 80));
    }
  }
  return [...names];
}

function messageText(content: unknown): string {
  if (typeof content === "string") return content;
  if (!Array.isArray(content)) return "";
  return content.map(part => {
    if (typeof part === "string") return part;
    if (part && typeof part === "object" && typeof part.text === "string") return part.text;
    return "";
  }).join("\n");
}

function toolName(tool: Json): string {
  const raw = tool?.function?.name ?? tool?.name ?? "";
  return typeof raw === "string" ? raw : "";
}

function toolResultName(message: Json): string {
  const direct = message?.name ?? message?.tool_name;
  if (typeof direct === "string" && direct) return direct;
  const id = message?.tool_call_id ?? message?.tool_use_id;
  return typeof id === "string" ? id : "";
}

/**
 * Lê a requisição normalizada (formato OpenAI) e devolve tudo que dá para
 * atribuir sem depender do provedor.
 */
export function analyzeRequest(input: Json): RequestAnalysis {
  const declared: NamedItem[] = [];
  const prompts: RequestAnalysis["prompts"] = [];
  const results: NamedItem[] = [];
  const calls: RequestAnalysis["calls"] = [];
  const skills = new Map<string, number>();

  for (const tool of Array.isArray(input?.tools) ? input.tools : []) {
    const raw = toolName(tool);
    if (!raw) continue;
    const classified = classifyName(raw);
    declared.push({ kind: classified.kind, name: classified.name, tokens: estimateTokens(tool) });
  }

  const messages = Array.isArray(input?.messages) ? input.messages : [];
  /* O resultado costuma trazer só o id da chamada; o nome real vem da chamada. */
  const namesById = new Map<string, string>();
  for (const message of messages) {
    for (const call of message?.tool_calls ?? []) {
      if (call?.id && call?.function?.name) namesById.set(String(call.id), String(call.function.name));
    }
  }
  for (const message of messages) {
    const role = String(message?.role ?? "");
    if (role === "tool") {
      const id = message?.tool_call_id ?? message?.tool_use_id;
      const raw = (typeof id === "string" ? namesById.get(id) : undefined) || toolResultName(message);
      const classified = classifyName(raw);
      results.push({ kind: classified.kind, name: classified.name, tokens: estimateTokens(messageText(message.content)) });
      continue;
    }
    if (role === "assistant" && Array.isArray(message?.tool_calls)) {
      for (const call of message.tool_calls) {
        const raw = call?.function?.name ?? call?.name ?? "";
        if (!raw) continue;
        const classified = classifyName(raw);
        calls.push({
          id: String(call?.id ?? ""), kind: classified.kind, name: classified.name,
          tokens: estimateTokens(call?.function?.arguments ?? call?.input ?? ""),
        });
      }
      continue;
    }
    if (!["system", "developer", "user"].includes(role)) continue;
    const text = messageText(message.content);
    const tokens = estimateTokens(text);
    const found = role === "user" ? [] : detectSkills(text);
    if (found.length) {
      const share = Math.ceil(tokens / found.length);
      for (const name of found) skills.set(name, (skills.get(name) ?? 0) + share);
      continue;
    }
    prompts.push({ role, name: role === "system" ? "system" : role === "developer" ? "developer" : "user", tokens });
  }

  const skillItems: NamedItem[] = [...skills].map(([name, tokens]) => ({ kind: "skill", name, tokens }));
  const estimatedInput = declared.reduce((total, item) => total + item.tokens, 0)
    + prompts.reduce((total, item) => total + item.tokens, 0)
    + results.reduce((total, item) => total + item.tokens, 0)
    + skillItems.reduce((total, item) => total + item.tokens, 0);

  return { declared, prompts, results, calls, estimatedInput, skills: skillItems };
}

/** Escala as categorias estimadas para bater com o total informado pelo provedor. */
export function scaleToMeasured(categories: NamedItem[], measured: number, estimated: number) {
  const total = categories.reduce((sum, item) => sum + item.tokens, 0);
  if (!measured || !total || !estimated) return categories.map(item => ({ ...item }));
  const factor = measured / total;
  const scaled = categories.map(item => ({ ...item, tokens: Math.round(item.tokens * factor) }));
  const drift = measured - scaled.reduce((sum, item) => sum + item.tokens, 0);
  if (drift && scaled.length) scaled[0].tokens = Math.max(0, scaled[0].tokens + drift);
  return scaled;
}

export type TelemetryEvent = {
  at?: string;
  model: string;
  account: string;
  transport: string;
  duration_ms: number;
  measured: boolean;
  input_tokens: number;
  output_tokens: number;
  total_tokens: number;
  prompt_tokens: number;
  tool_tokens: number;
  skill_tokens: number;
  mcp_tokens: number;
  declared_tools: number;
  declared_mcps: number;
  declared_skills: number;
  tool_calls: number;
  mcp_calls: number;
  skill_calls: number;
};

export type TelemetryRun = {
  at?: string;
  model: string;
  account?: string;
  kind: ItemKind;
  name: string;
  duration_ms: number;
  tokens: number;
  source: string;
  /** Quantas chamadas o item representa. Observações do proxy não repetem a chamada. */
  calls?: number;
};
