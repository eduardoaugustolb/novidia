import type { Json } from "./types";

export class SseParser {
  private buffer = "";
  done = false;

  push(text: string): Json[] {
    this.buffer += text;
    const blocks = this.buffer.split(/\r?\n\r?\n/);
    this.buffer = blocks.pop() ?? "";
    const events: Json[] = [];
    for (const block of blocks) {
      for (const line of block.split(/\r?\n/)) {
        if (!line.startsWith("data:")) continue;
        const data = line.slice(5).trim();
        if (!data) continue;
        if (data === "[DONE]") {
          this.done = true;
          return events;
        }
        try {
          events.push(JSON.parse(data));
        } catch {
          // Fragmento incompleto: o Playground só emite JSON por evento.
        }
      }
    }
    return events;
  }
}
