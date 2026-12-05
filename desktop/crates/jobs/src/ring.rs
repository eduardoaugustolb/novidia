//! Bounded output ring behind one background job.
//!
//! Chunks carry monotonic sequence numbers instead of byte offsets, so a
//! reader can coalesce every chunk produced since its cursor into one
//! response. Retention drops the oldest chunks once the byte budget is
//! exceeded; the reader learns that bytes were lost through the `truncated`
//! flag.

use std::collections::VecDeque;

use crate::types::{JobOutput, OutputChunk};

/// One retained chunk plus its bookkeeping.
#[derive(Debug)]
struct RetainedChunk {
    seq: u64,
    text: String,
    bytes: usize,
}

/// Bounded, sequence-numbered output buffer.
#[derive(Debug)]
pub(crate) struct OutputBuffer {
    chunks: VecDeque<RetainedChunk>,
    next_seq: u64,
    retained_bytes: usize,
    total_bytes: u64,
    cap_bytes: usize,
    dropped_before_seq: u64,
}

impl OutputBuffer {
    /// Creates an empty buffer retaining at most `cap_bytes` bytes.
    pub(crate) fn new(cap_bytes: usize) -> Self {
        Self {
            chunks: VecDeque::new(),
            next_seq: 0,
            retained_bytes: 0,
            total_bytes: 0,
            cap_bytes: cap_bytes.max(1),
            dropped_before_seq: 0,
        }
    }

    /// Appends one chunk of output, evicting the oldest chunks when needed.
    ///
    /// Empty text is ignored: it carries no bytes and would only wake readers.
    pub(crate) fn append(&mut self, text: &str) -> Option<u64> {
        if text.is_empty() {
            return None;
        }
        let bytes = text.len();
        let seq = self.next_seq;
        self.next_seq += 1;
        self.retained_bytes += bytes;
        self.total_bytes += bytes as u64;
        self.chunks.push_back(RetainedChunk {
            seq,
            text: text.to_owned(),
            bytes,
        });
        self.trim();
        Some(seq)
    }

    /// Reads every retained chunk produced at or after `since_seq`.
    pub(crate) fn read(&self, since_seq: u64) -> JobOutput {
        let chunks: Vec<OutputChunk> = self
            .chunks
            .iter()
            .filter(|chunk| chunk.seq >= since_seq)
            .map(|chunk| OutputChunk {
                seq: chunk.seq,
                text: chunk.text.clone(),
            })
            .collect();
        JobOutput {
            seq: self.next_seq,
            chunks,
            truncated: since_seq < self.dropped_before_seq,
        }
    }

    /// Total bytes ever appended.
    pub(crate) fn total_bytes(&self) -> u64 {
        self.total_bytes
    }

    /// Bytes currently retained.
    pub(crate) fn retained_bytes(&self) -> u64 {
        self.retained_bytes as u64
    }

    /// Whether retention dropped older output.
    pub(crate) fn truncated(&self) -> bool {
        self.dropped_before_seq > 0
    }

    /// Drops retained output until the ring fits its byte budget.
    fn trim(&mut self) {
        while self.retained_bytes > self.cap_bytes {
            if self.chunks.len() > 1 {
                if let Some(dropped) = self.chunks.pop_front() {
                    self.retained_bytes -= dropped.bytes;
                    self.dropped_before_seq = self.dropped_before_seq.max(dropped.seq + 1);
                }
                continue;
            }
            let Some(front) = self.chunks.front_mut() else {
                break;
            };
            let start = utf8_tail_start(&front.text, self.cap_bytes);
            let tail = front.text[start..].to_owned();
            front.bytes = tail.len();
            front.text = tail;
            self.retained_bytes = front.bytes;
            self.dropped_before_seq = self.dropped_before_seq.max(front.seq + 1);
            break;
        }
    }
}

/// Byte index where the UTF-8-safe tail of `text` no longer than `keep` starts.
fn utf8_tail_start(text: &str, keep: usize) -> usize {
    let len = text.len();
    if keep >= len {
        return 0;
    }
    let mut start = len - keep;
    while start < len && !text.is_char_boundary(start) {
        start += 1;
    }
    start
}
