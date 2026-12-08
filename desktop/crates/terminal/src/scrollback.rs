//! Bounded scrollback buffer.
//!
//! The reference harness retains a bounded number of logical lines and a
//! bounded number of UTF-8 bytes; older lines are evicted first. This module
//! implements the same eviction policy for the Rust terminal crate.

use std::collections::VecDeque;

/// A line and byte bounded FIFO of retained terminal lines.
#[derive(Debug, Clone)]
pub struct BoundedScrollback {
    lines: VecDeque<String>,
    max_lines: usize,
    max_bytes: usize,
    bytes: usize,
}

impl BoundedScrollback {
    /// Creates an empty buffer bounded by `max_lines` lines and `max_bytes`.
    pub fn new(max_lines: usize, max_bytes: usize) -> Self {
        BoundedScrollback {
            lines: VecDeque::new(),
            max_lines: max_lines.max(1),
            max_bytes: max_bytes.max(1),
            bytes: 0,
        }
    }

    /// Appends one line, evicting the oldest lines when a bound is exceeded.
    pub fn push(&mut self, line: String) {
        if self.max_lines == 0 || self.max_bytes == 0 {
            return;
        }
        self.bytes += line.len();
        self.lines.push_back(line);
        while self.lines.len() > self.max_lines || self.bytes > self.max_bytes {
            match self.lines.pop_front() {
                Some(evicted) => self.bytes = self.bytes.saturating_sub(evicted.len()),
                None => break,
            }
        }
    }

    /// Number of retained lines.
    pub fn len(&self) -> usize {
        self.lines.len()
    }

    /// Whether the buffer is empty.
    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }

    /// Number of retained bytes.
    pub fn byte_len(&self) -> usize {
        self.bytes
    }

    /// Retained lines in chronological order.
    pub fn lines(&self) -> Vec<String> {
        self.lines.iter().cloned().collect()
    }

    /// Last `max_lines` retained lines in chronological order, without cloning older lines.
    pub fn tail_lines(&self, max_lines: usize) -> Vec<String> {
        if max_lines == 0 || self.lines.is_empty() {
            return Vec::new();
        }
        let skip = self.lines.len().saturating_sub(max_lines);
        self.lines.iter().skip(skip).cloned().collect()
    }

    /// Retained lines joined with `\n`.
    pub fn text(&self) -> String {
        self.lines.iter().cloned().collect::<Vec<_>>().join("\n")
    }

    /// Removes every retained line.
    pub fn clear(&mut self) {
        self.lines.clear();
        self.bytes = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::BoundedScrollback;

    #[test]
    fn evicts_oldest_lines_by_count() {
        let mut buffer = BoundedScrollback::new(2, 1024);
        buffer.push("one".to_owned());
        buffer.push("two".to_owned());
        buffer.push("three".to_owned());
        assert_eq!(buffer.lines(), vec!["two".to_owned(), "three".to_owned()]);
    }

    #[test]
    fn evicts_oldest_lines_by_bytes() {
        let mut buffer = BoundedScrollback::new(10, 5);
        buffer.push("abc".to_owned());
        buffer.push("def".to_owned());
        assert_eq!(buffer.lines(), vec!["def".to_owned()]);
        assert_eq!(buffer.byte_len(), 3);
    }

    #[test]
    fn text_is_chronological() {
        let mut buffer = BoundedScrollback::new(4, 1024);
        buffer.push("a".to_owned());
        buffer.push("b".to_owned());
        assert_eq!(buffer.text(), "a\nb");
    }
}
