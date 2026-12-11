//! Parser SSE incremental — port de `backend/proxy/sse.ts`.

#[derive(Debug, Default)]
pub struct SseParser {
    buffer: String,
    done: bool,
}

impl SseParser {
    pub fn new() -> Self {
        SseParser::default()
    }

    pub fn done(&self) -> bool {
        self.done
    }

    pub fn push(&mut self, text: &str) -> Vec<serde_json::Value> {
        self.buffer.push_str(text);
        let blocks = split_blocks(&self.buffer);
        self.buffer = blocks.last().cloned().unwrap_or_default();
        let mut events = Vec::new();
        for block in &blocks[..blocks.len().saturating_sub(1)] {
            for line in split_lines(block) {
                if let Some(rest) = line.strip_prefix("data:") {
                    let data = rest.trim();
                    if data.is_empty() {
                        continue;
                    }
                    if data == "[DONE]" {
                        self.done = true;
                        return events;
                    }
                    if let Ok(v) = serde_json::from_str::<serde_json::Value>(data) {
                        events.push(v);
                    }
                    // Fragmento incompleto: o Playground só emite JSON por evento.
                }
            }
        }
        events
    }
}

/// `String.split(/\r?\n\r?\n/)` do JS.
fn split_blocks(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let bytes = s.as_bytes();
    let mut start = 0;
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\n' {
            // \n\n ou \r\n\r\n ou \r\n\n etc: o separador é ( \r?\n \r?\n )
            let mut j = i + 1;
            if j < bytes.len() && bytes[j] == b'\r' {
                j += 1;
            }
            if j < bytes.len() && bytes[j] == b'\n' {
                out.push(s[start..i].strip_suffix('\r').unwrap_or(&s[start..i]).to_string());
                start = j + 1;
                i = start;
                continue;
            }
        }
        i += 1;
    }
    out.push(s[start..].to_string());
    out
}

fn split_lines(s: &str) -> Vec<String> {
    s.split('\n').map(|l| l.strip_suffix('\r').unwrap_or(l).to_string()).collect()
}
