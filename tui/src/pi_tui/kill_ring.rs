//! Port de `pi-tui/kill-ring.ts`: anel de kills sem capacidade máxima.

#[derive(Debug, Default, Clone)]
pub struct KillRing {
    entries: Vec<String>,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct PushOptions {
    pub prepend: bool,
    pub accumulate: bool,
}

impl KillRing {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push(&mut self, text: &str, opts: PushOptions) {
        if text.is_empty() {
            return;
        }
        if opts.accumulate {
            if let Some(last) = self.entries.last_mut() {
                if opts.prepend {
                    *last = format!("{}{}", text, last);
                } else {
                    last.push_str(text);
                }
                return;
            }
        }
        self.entries.push(text.to_string());
    }

    pub fn push_new(&mut self, text: &str) {
        self.push(text, PushOptions::default());
    }

    pub fn peek(&self) -> Option<&str> {
        self.entries.last().map(|s| s.as_str())
    }

    pub fn rotate(&mut self) {
        if self.entries.len() > 1 {
            let last = self.entries.pop().unwrap();
            self.entries.insert(0, last);
        }
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn clear(&mut self) {
        self.entries.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accumulate_and_rotate() {
        let mut ring = KillRing::new();
        ring.push("a", PushOptions::default());
        ring.push(
            "b",
            PushOptions {
                prepend: false,
                accumulate: true,
            },
        );
        assert_eq!(ring.peek(), Some("ab"));
        ring.push(
            "c",
            PushOptions {
                prepend: true,
                accumulate: true,
            },
        );
        assert_eq!(ring.peek(), Some("cab"));
        ring.push_new("x");
        ring.rotate();
        assert_eq!(ring.peek(), Some(ring.entries[1].as_str()));
        assert_eq!(ring.len(), 2);
    }
}
