use crate::error::{LlmError, LlmResult};

/// One decoded Server-Sent Events block.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SseEvent {
    /// Value of the `event:` field, when the server sent one.
    pub event: Option<String>,
    /// Payload of the `data:` lines, joined with `\n`.
    pub data: String,
}

/// Incremental SSE decoder.
///
/// The decoder is byte oriented on purpose: network chunks may split a UTF-8
/// sequence in the middle, and only complete lines are decoded, so a multi-byte
/// character is never mistaken for invalid UTF-8.
#[derive(Debug, Default)]
pub struct SseDecoder {
    buffer: Vec<u8>,
    data_lines: Vec<String>,
    event_name: Option<String>,
}

impl SseDecoder {
    pub fn new() -> Self {
        Self::default()
    }

    /// Feeds a network chunk and returns every complete event it produced.
    pub fn push(&mut self, bytes: &[u8]) -> LlmResult<Vec<SseEvent>> {
        self.buffer.extend_from_slice(bytes);
        let mut events = Vec::new();
        while let Some(index) = self.buffer.iter().position(|byte| *byte == b'\n') {
            let line: Vec<u8> = self.buffer.drain(..=index).collect();
            let line = &line[..line.len() - 1];
            if let Some(event) = self.process_line(line)? {
                events.push(event);
            }
        }
        Ok(events)
    }

    /// Flushes a trailing event when the stream ended without a final blank line.
    pub fn finish(&mut self) -> LlmResult<Vec<SseEvent>> {
        let mut events = Vec::new();
        if !self.buffer.is_empty() {
            let line = std::mem::take(&mut self.buffer);
            if let Some(event) = self.process_line(&line)? {
                events.push(event);
            }
        }
        if let Some(event) = self.dispatch() {
            events.push(event);
        }
        Ok(events)
    }

    fn process_line(&mut self, raw: &[u8]) -> LlmResult<Option<SseEvent>> {
        let raw = raw.strip_suffix(b"\r").unwrap_or(raw);
        if raw.is_empty() {
            return Ok(self.dispatch());
        }
        if raw[0] == b':' {
            return Ok(None);
        }
        let text = std::str::from_utf8(raw).map_err(|error| {
            LlmError::invalid_response("sse", format!("invalid UTF-8: {error}"))
        })?;
        let (field, value) = match text.split_once(':') {
            Some((field, value)) => (field, value),
            None => (text, ""),
        };
        let value = value.strip_prefix(' ').unwrap_or(value);
        match field {
            "data" => self.data_lines.push(value.to_owned()),
            "event" => self.event_name = Some(value.to_owned()),
            _ => {}
        }
        Ok(None)
    }

    fn dispatch(&mut self) -> Option<SseEvent> {
        if self.data_lines.is_empty() {
            self.event_name = None;
            return None;
        }
        let data = self.data_lines.join("\n");
        self.data_lines.clear();
        let event = self.event_name.take();
        Some(SseEvent { event, data })
    }
}

#[cfg(test)]
mod tests {
    use super::SseDecoder;

    #[test]
    fn decodes_data_lines_and_done_marker() {
        let mut decoder = SseDecoder::new();
        let events = decoder
            .push(b"data: one\ndata: two\n\ndata: [DONE]\n\n")
            .expect("valid sse");
        assert_eq!(events.len(), 2);
        assert_eq!(events[0].data, "one\ntwo");
        assert_eq!(events[1].data, "[DONE]");
    }

    #[test]
    fn keeps_utf8_split_between_chunks() {
        let mut decoder = SseDecoder::new();
        let mut events = decoder.push(b"data: caf\xc3").expect("valid sse");
        assert!(events.is_empty());
        events = decoder.push(b"\xa9\n\n").expect("valid sse");
        assert_eq!(events[0].data, "café");
    }

    #[test]
    fn ignores_comments_and_keeps_event_name() {
        let mut decoder = SseDecoder::new();
        let events = decoder
            .push(b": ping\nevent: message_stop\ndata: {}\n\n")
            .expect("valid sse");
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].event.as_deref(), Some("message_stop"));
        assert_eq!(events[0].data, "{}");
    }
}
