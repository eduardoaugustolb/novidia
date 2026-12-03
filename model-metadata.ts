function parseContextLength(html: string) {
  // shortcut: lê as especificações serializadas no HTML da NVIDIA, revise se a página mudar o formato.
  const match = html.match(/\\?"specifications\\?"\s*:\s*\{[^{}]*?\\?"contextLength\\?"\s*:\s*(\d+)(?=\s*[,}])/);
  const length = Number(match?.[1]);
  return Number.isSafeInteger(length) && length > 0 ? length : undefined;
}

export function createContextLengthLookup() {
  const cache = new Map<string, { lookup: Promise<number | undefined>; until: number }>();

  return function contextLength(playground: string) {
    const url = playground.replace(/\/playground$/, "");
    const previous = cache.get(url);
    if (previous && Date.now() < previous.until) return previous.lookup;

    const entry = {
      until: Infinity,
      lookup: Promise.resolve().then(async () => {
        try {
          const response = await fetch(url, { signal: AbortSignal.timeout(15_000) });
          if (!response.ok) throw new Error("HTTP " + response.status);
          const length = parseContextLength(await response.text());
          if (length === undefined) throw new Error("Campo specifications.contextLength ausente ou inválido");
          entry.until = Date.now() + 3_600_000;
          return length;
        } catch (error) {
          entry.until = Date.now() + 60_000;
          console.error("Playground: não foi possível atualizar o contexto em " + url + " (" + String(error) + ").");
          return previous?.lookup;
        }
      }),
    };
    cache.set(url, entry);
    return entry.lookup;
  };
}
