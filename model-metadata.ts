export type ModelMetadata = {
  contextLength?: number;
  parameters?: string;
  inputModalities?: string[];
  outputModalities?: string[];
  supportsVision?: boolean;
};

function extractSpecificationsObject(html: string): Record<string, unknown> | undefined {
  const keyMatch = html.match(/\\?"specifications\\?"\s*:\s*\{/);
  if (!keyMatch || keyMatch.index === undefined) return undefined;
  const rscEscaped = keyMatch[0].startsWith('\\"');
  const start = keyMatch.index + keyMatch[0].length - 1;
  let depth = 0;
  let inString = false;
  let escaped = false;
  let end = -1;
  for (let i = start; i < html.length; i++) {
    const ch = html[i];
    if (escaped) {
      escaped = false;
      continue;
    }
    if (rscEscaped) {
      if (ch === "\\" && html[i + 1] === '"') {
        inString = !inString;
        i++;
        continue;
      }
      if (ch === "\\" && html[i + 1] === "\\") {
        if (html[i + 2] === '"' || html[i + 2] === "\\") {
          i += 2;
          continue;
        }
        escaped = true;
        continue;
      }
    } else {
      if (ch === "\\") {
        escaped = true;
        continue;
      }
      if (ch === '"') {
        inString = !inString;
        continue;
      }
    }
    if (inString) continue;
    if (ch === "{") depth++;
    else if (ch === "}") {
      depth--;
      if (depth === 0) {
        end = i + 1;
        break;
      }
    }
  }
  if (end === -1) return undefined;
  let slice = html.slice(start, end);
  if (rscEscaped) {
    slice = slice.replace(/\\"/g, '"').replace(/\\\\/g, "\\");
  }
  try {
    const parsed = JSON.parse(slice);
    return parsed && typeof parsed === "object" && !Array.isArray(parsed)
      ? (parsed as Record<string, unknown>)
      : undefined;
  } catch {
    return undefined;
  }
}

function normalizeModalities(value: unknown): string[] | undefined {
  if (!Array.isArray(value)) return undefined;
  const list = value
    .filter((item): item is string => typeof item === "string" && item.trim().length > 0)
    .map(item => item.trim());
  return list.length ? list : undefined;
}

export function parseModelMetadata(html: string): ModelMetadata {
  // shortcut: lê as especificações serializadas no HTML da NVIDIA, revise se a página mudar o formato.
  const spec = extractSpecificationsObject(html);
  let contextLength: number | undefined;
  if (spec && spec.contextLength !== undefined) {
    const length = Number(spec.contextLength);
    if (Number.isSafeInteger(length) && length > 0) contextLength = length;
  }
  if (contextLength === undefined) {
    const match = html.match(/\\?"specifications\\?"\s*:\s*\{[^{}]*?\\?"contextLength\\?"\s*:\s*(\d+)(?=\s*[,}])/);
    const length = Number(match?.[1]);
    if (Number.isSafeInteger(length) && length > 0) contextLength = length;
  }

  const inputModalities = spec ? normalizeModalities(spec.inputModalities) : undefined;
  const outputModalities = spec ? normalizeModalities(spec.outputModalities) : undefined;
  const rawParams = spec?.parameters;
  const parameters = typeof rawParams === "string" && rawParams.trim()
    ? rawParams.trim()
    : typeof rawParams === "number" && Number.isFinite(rawParams)
      ? String(rawParams)
      : undefined;

  const supportsVision = inputModalities !== undefined
    ? inputModalities.some(modality => modality.toLowerCase() === "image")
    : undefined;

  return {
    ...(contextLength !== undefined ? { contextLength } : {}),
    ...(parameters !== undefined ? { parameters } : {}),
    ...(inputModalities !== undefined ? { inputModalities } : {}),
    ...(outputModalities !== undefined ? { outputModalities } : {}),
    ...(supportsVision !== undefined ? { supportsVision } : {}),
  };
}

export function createModelMetadataLookup(options: { fetch?: typeof fetch } = {}) {
  const fetchFn = options.fetch ?? fetch;
  const cache = new Map<string, {
    lookup: Promise<ModelMetadata>;
    until: number;
    value?: ModelMetadata;
  }>();

  return function metadata(playground: string, opts?: { force?: boolean }): Promise<ModelMetadata> {
    const url = playground.replace(/\/playground$/, "");
    const previous = cache.get(url);
    if (!opts?.force && previous && Date.now() < previous.until) return previous.lookup;

    const entry: { lookup: Promise<ModelMetadata>; until: number; value?: ModelMetadata } = {
      until: Infinity,
      value: previous?.value,
      lookup: Promise.resolve().then(async () => {
        try {
          const response = await fetchFn(url, { signal: AbortSignal.timeout(15_000) });
          if (!response.ok) throw new Error("HTTP " + response.status);
          const parsed = parseModelMetadata(await response.text());
          if (parsed.contextLength === undefined) {
            throw new Error("Campo specifications.contextLength ausente ou inválido");
          }
          entry.value = parsed;
          entry.until = Date.now() + 3_600_000;
          return parsed;
        } catch (error) {
          entry.until = Date.now() + 60_000;
          console.error("Playground: não foi possível atualizar os detalhes em " + url + " (" + String(error) + ").");
          return previous?.value ?? {};
        }
      }),
    };
    cache.set(url, entry);
    return entry.lookup;
  };
}

export function createContextLengthLookup() {
  const lookup = createModelMetadataLookup();
  return async function contextLength(playground: string) {
    return (await lookup(playground)).contextLength;
  };
}
