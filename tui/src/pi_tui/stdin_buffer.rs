//! Port de `pi-tui/stdin-buffer.ts`: fatiamento de chunks de stdin em
//! sequências completas, bracketed paste e proteção a respostas do terminal.
//!
//! Tempos limite: buffer exatamente `ESC` → `escape_timeout` (10 ms, 100 ms
//! em SSH ou `PI_TUI_ESC_TIMEOUT`); demais restos → 50 ms. Buffers com header
//! de resposta do terminal (OSC 10/11/4/7501, DCS XTVersion, Kitty graphics)
//! nunca são flushados por timeout.

use std::time::{Duration, Instant};

#[derive(Debug, Clone, PartialEq)]
pub enum StdinOutput {
    Data(String),
    Paste(String),
}

pub fn resolve_escape_timeout_ms() -> u64 {
    if let Ok(v) = std::env::var("PI_TUI_ESC_TIMEOUT") {
        if let Ok(n) = v.parse::<u64>() {
            if n > 0 {
                return n;
            }
        }
    }
    if std::env::var_os("SSH_CONNECTION").is_some() || std::env::var_os("SSH_TTY").is_some() {
        100
    } else {
        10
    }
}

const PASTE_START: &[u8] = b"\x1b[200~";
const PASTE_END: &[u8] = b"\x1b[201~";

pub struct StdinBuffer {
    escape_timeout_ms: u64,
    buffer: Vec<u8>,
    in_paste: bool,
    paste_buf: Vec<u8>,
    last_data_at: Option<Instant>,
    suppress_raw: Option<char>,
}

impl Default for StdinBuffer {
    fn default() -> Self {
        Self::new()
    }
}

impl StdinBuffer {
    pub fn new() -> Self {
        Self {
            escape_timeout_ms: resolve_escape_timeout_ms(),
            buffer: Vec::new(),
            in_paste: false,
            paste_buf: Vec::new(),
            last_data_at: None,
            suppress_raw: None,
        }
    }

    pub fn with_escape_timeout_ms(ms: u64) -> Self {
        Self {
            escape_timeout_ms: ms,
            ..Self::new()
        }
    }

    pub fn get_buffer(&self) -> String {
        String::from_utf8_lossy(&self.buffer).into_owned()
    }

    pub fn clear(&mut self) {
        self.buffer.clear();
        self.paste_buf.clear();
        self.in_paste = false;
        self.suppress_raw = None;
    }

    pub fn process(&mut self, chunk: &[u8]) -> Vec<StdinOutput> {
        if !chunk.is_empty() {
            self.last_data_at = Some(Instant::now());
        }
        self.buffer.extend_from_slice(chunk);
        let mut out = Vec::new();
        self.drain(&mut out);
        out
    }

    /// Flush por timeout (chamado periodicamente pelo loop de leitura).
    pub fn check_timeout(&mut self, now: Instant) -> Vec<StdinOutput> {
        let mut out = Vec::new();
        if self.buffer.is_empty() && !self.in_paste {
            return out;
        }
        if self.is_reply_header_pending() {
            return out;
        }
        let Some(last) = self.last_data_at else {
            return out;
        };
        let timeout = if self.buffer == [0x1b] {
            Duration::from_millis(self.escape_timeout_ms)
        } else {
            Duration::from_millis(50)
        };
        if now.duration_since(last) < timeout {
            return out;
        }
        self.flush_into(&mut out);
        out
    }

    pub fn flush(&mut self) -> Vec<StdinOutput> {
        let mut out = Vec::new();
        if !self.is_reply_header_pending() {
            self.flush_into(&mut out);
        }
        out
    }

    fn flush_into(&mut self, out: &mut Vec<StdinOutput>) {
        self.in_paste = false;
        self.paste_buf.clear();
        self.suppress_raw = None;
        let buf = std::mem::take(&mut self.buffer);
        if buf.is_empty() {
            return;
        }
        // Strings de controle cortadas (ESC + ]/P/_ com >2 bytes) são
        // recuperadas como ESC+char (alt-key) e a cauda é reprocessada.
        if buf.len() > 2 && buf[0] == 0x1b && matches!(buf[1], b']' | b'P' | b'_') {
            let second_char_len = char_len_at(&buf, 1);
            let head = String::from_utf8_lossy(&buf[..1 + second_char_len]).into_owned();
            out.push(StdinOutput::Data(head));
            let tail = buf[1 + second_char_len..].to_vec();
            self.buffer = tail;
            self.drain(out);
            return;
        }
        out.push(StdinOutput::Data(
            String::from_utf8_lossy(&buf).into_owned(),
        ));
    }

    fn drain(&mut self, out: &mut Vec<StdinOutput>) {
        loop {
            if self.in_paste {
                if !self.advance_paste(out) {
                    break;
                }
                continue;
            }
            if self.buffer.is_empty() {
                break;
            }
            // Início de bracketed paste.
            if self.buffer.starts_with(PASTE_START) {
                self.buffer.drain(..PASTE_START.len());
                self.in_paste = true;
                self.paste_buf.clear();
                continue;
            }
            // Resposta de terminal com header reconhecido: segurar até o fim,
            // tratrando CAN/SUB (descarta) e ESC avulso (reescana a partir dele).
            if reply_header_len(&self.buffer).is_some() {
                match self.scan_reply() {
                    ReplyScan::Complete => {}
                    ReplyScan::Hold => break,
                    ReplyScan::Restart => continue,
                }
            }
            // ESC ESC + um de [ ] O P _ : emite o primeiro ESC sozinho.
            if self.buffer.len() >= 3
                && self.buffer[0] == 0x1b
                && self.buffer[1] == 0x1b
                && matches!(self.buffer[2], b'[' | b']' | b'O' | b'P' | b'_')
            {
                self.buffer.drain(..1);
                self.emit_data("\x1b".to_string(), out, true);
                continue;
            }
            if self.buffer[0] != 0x1b {
                let n = char_len_at(&self.buffer, 0);
                let s = String::from_utf8_lossy(&self.buffer[..n]).into_owned();
                self.buffer.drain(..n);
                self.emit_data(s, out, false);
                continue;
            }
            match complete_sequence_len(&self.buffer) {
                Some(n) => {
                    let raw: Vec<u8> = self.buffer.drain(..n).collect();
                    let s = String::from_utf8_lossy(&raw).into_owned();
                    self.emit_data(s, out, true);
                }
                None => break,
            }
        }
    }

    fn advance_paste(&mut self, out: &mut Vec<StdinOutput>) -> bool {
        // Combina o acumulado com o buffer atual procurando o marcador final.
        let mut combined = std::mem::take(&mut self.paste_buf);
        combined.extend_from_slice(&self.buffer);
        self.buffer.clear();
        if let Some(pos) = find_subslice(&combined, PASTE_END) {
            let content = String::from_utf8_lossy(&combined[..pos]).into_owned();
            let rest = combined[pos + PASTE_END.len()..].to_vec();
            self.in_paste = false;
            self.paste_buf.clear();
            self.suppress_raw = None;
            out.push(StdinOutput::Paste(content));
            self.buffer = rest;
            true
        } else {
            // Mantém os últimos bytes que podem ser o início do marcador.
            let keep = (PASTE_END.len() - 1).min(combined.len());
            let (store, tail) = combined.split_at(combined.len() - keep);
            self.paste_buf = store.to_vec();
            self.buffer = tail.to_vec();
            false
        }
    }

    fn emit_data(&mut self, s: String, out: &mut Vec<StdinOutput>, from_escape: bool) {
        // Supressão de duplicata: CSI-u printable seguido do mesmo char cru.
        if !from_escape {
            if let Some(c) = self.suppress_raw {
                if s.chars().count() == 1 && s.starts_with(c) {
                    self.suppress_raw = None;
                    return;
                }
            }
            self.suppress_raw = None;
            out.push(StdinOutput::Data(s));
            return;
        }
        self.suppress_raw = kitty_unmodified_printable(&s);
        out.push(StdinOutput::Data(s));
    }

    fn scan_reply(&mut self) -> ReplyScan {
        // Varre o buffer a partir do byte 1 procurando terminador/CAN/SUB/ESC.
        let b = &self.buffer;
        let mut i = 1;
        while i < b.len() {
            match b[i] {
                0x07 => return ReplyScan::Complete,
                0x18 | 0x1a => {
                    self.buffer.drain(..=i);
                    return ReplyScan::Restart;
                }
                0x1b => {
                    if i + 1 < b.len() && b[i + 1] == b'\\' {
                        return ReplyScan::Complete;
                    }
                    if i + 1 >= b.len() {
                        return ReplyScan::Hold;
                    }
                    self.buffer.drain(..i);
                    return ReplyScan::Restart;
                }
                _ => i += 1,
            }
        }
        ReplyScan::Hold
    }

    fn is_reply_header_pending(&self) -> bool {
        if self.in_paste || self.buffer.is_empty() {
            return false;
        }
        reply_header_len(&self.buffer).is_some()
            && matches!(self.scan_reply_peek(), ReplyScan::Hold)
    }

    fn scan_reply_peek(&self) -> ReplyScan {
        let b = &self.buffer;
        let mut i = 1;
        while i < b.len() {
            match b[i] {
                0x07 => return ReplyScan::Complete,
                0x18 | 0x1a => return ReplyScan::Restart,
                0x1b => {
                    if i + 1 < b.len() && b[i + 1] == b'\\' {
                        return ReplyScan::Complete;
                    }
                    return ReplyScan::Hold;
                }
                _ => i += 1,
            }
        }
        ReplyScan::Hold
    }
}

enum ReplyScan {
    Complete,
    Hold,
    Restart,
}

fn char_len_at(b: &[u8], start: usize) -> usize {
    if start >= b.len() {
        return 0;
    }
    let first = b[start];
    if first < 0x80 {
        return 1;
    }
    let expected = if first >= 0xF0 {
        4
    } else if first >= 0xE0 {
        3
    } else if first >= 0xC0 {
        2
    } else {
        1
    };
    let avail = (b.len() - start).min(expected);
    match std::str::from_utf8(&b[start..start + avail]) {
        Ok(_) => avail,
        Err(_) => 1,
    }
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || haystack.len() < needle.len() {
        return None;
    }
    haystack.windows(needle.len()).position(|w| w == needle)
}

/// Comprimento do header de resposta do terminal, se o buffer começar com um:
/// OSC 10/11 (`]10;`), OSC 4 (`]4;<n>;`), OSC 7501 query, DCS XTVersion
/// (`P>|`), Kitty graphics (`_G...;` / `_Ga=...`).
fn reply_header_len(b: &[u8]) -> Option<usize> {
    let s = b;
    let starts = |prefix: &[u8]| s.starts_with(prefix);
    if starts(b"\x1b]10;") {
        return Some(5);
    }
    if starts(b"\x1b]11;") {
        return Some(5);
    }
    if starts(b"\x1b]7501;?") {
        return Some(8);
    }
    if starts(b"\x1bP>|") {
        return Some(4);
    }
    if starts(b"\x1b]4;") {
        // ]4;<1-3 dígitos>;
        let mut i = 4;
        let mut digits = 0;
        while i < s.len() && s[i].is_ascii_digit() && digits < 3 {
            i += 1;
            digits += 1;
        }
        if digits > 0 && i < s.len() && s[i] == b';' {
            return Some(i + 1);
        }
        return None;
    }
    if starts(b"\x1b_G") {
        // (_G([a-z]=\d+,)*[a-z]=\d+;)
        let mut i = 3;
        loop {
            if i + 1 >= s.len() || !(s[i].is_ascii_lowercase()) || s[i + 1] != b'=' {
                return None;
            }
            i += 2;
            let mut any_digit = false;
            while i < s.len() && s[i].is_ascii_digit() {
                i += 1;
                any_digit = true;
            }
            if !any_digit {
                return None;
            }
            if i < s.len() && s[i] == b';' {
                return Some(i + 1);
            }
            if i < s.len() && s[i] == b',' {
                i += 1;
                continue;
            }
            return None;
        }
    }
    None
}

fn complete_sequence_len(b: &[u8]) -> Option<usize> {
    if b.len() < 2 {
        return None;
    }
    match b[1] {
        b'[' => {
            if b.len() >= 3 && b[2] == b'M' {
                // Mouse legado X10: ESC [ M + 3 bytes.
                if b.len() >= 6 {
                    return Some(6);
                }
                return None;
            }
            let mut i = 2;
            while i < b.len() && (0x20..=0x3f).contains(&b[i]) {
                i += 1;
            }
            if i >= b.len() {
                return None;
            }
            let fin = b[i];
            if !(0x40..=0x7e).contains(&fin) {
                return Some(i + 1);
            }
            // SGR mouse: payload deve casar <n;n;n[mM].
            if b.len() > 2 && b[2] == b'<' {
                let payload = &b[3..i];
                let ok = payload.split(|&c| c == b';').count() == 3
                    && payload
                        .split(|&c| c == b';')
                        .all(|p| !p.is_empty() && p.iter().all(|c| c.is_ascii_digit()))
                    && (fin == b'm' || fin == b'M');
                if !ok {
                    return None;
                }
            }
            Some(i + 1)
        }
        b']' => {
            // OSC termina em BEL ou ST.
            let mut i = 2;
            while i < b.len() {
                if b[i] == 0x07 {
                    return Some(i + 1);
                }
                if b[i] == 0x1b && i + 1 < b.len() && b[i + 1] == b'\\' {
                    return Some(i + 2);
                }
                if b[i] == 0x1b && i + 1 >= b.len() {
                    return None;
                }
                i += 1;
            }
            None
        }
        b'P' | b'_' => {
            // DCS/APC terminam em ST.
            let mut i = 2;
            while i < b.len() {
                if b[i] == 0x1b && i + 1 < b.len() && b[i + 1] == b'\\' {
                    return Some(i + 2);
                }
                if b[i] == 0x1b && i + 1 >= b.len() {
                    return None;
                }
                i += 1;
            }
            None
        }
        b'O' => {
            if b.len() >= 3 {
                Some(2 + char_len_at(b, 2))
            } else {
                None
            }
        }
        _ => Some(1 + char_len_at(b, 1)),
    }
}

fn kitty_unmodified_printable(s: &str) -> Option<char> {
    // ^\x1b\[(\d+)(?::\d*)?(?::\d+)?u$ sem modificadores, cp >= 32.
    let body = s.strip_prefix("\x1b[")?.strip_suffix('u')?;
    if body.contains(';') {
        return None;
    }
    let mut parts = body.split(':');
    let cp_s = parts.next()?;
    let rest: Vec<&str> = parts.collect();
    if rest.len() > 2 {
        return None;
    }
    // Restos devem ser vazios ("::") ou dígitos? Versões ":<shifted>" são
    // emitidas por terminais; o TS exige o formato sem ';' apenas.
    let cp: u32 = cp_s.parse().ok()?;
    if cp < 32 {
        return None;
    }
    char::from_u32(cp)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_plain_and_sequences() {
        let mut b = StdinBuffer::new();
        let out = b.process(b"a\x1b[A\x1b[5~b");
        assert_eq!(
            out,
            vec![
                StdinOutput::Data("a".into()),
                StdinOutput::Data("\x1b[A".into()),
                StdinOutput::Data("\x1b[5~".into()),
                StdinOutput::Data("b".into()),
            ]
        );
    }

    #[test]
    fn bracketed_paste_split_across_chunks() {
        let mut b = StdinBuffer::new();
        let o1 = b.process(b"x\x1b[200~hel");
        assert_eq!(o1, vec![StdinOutput::Data("x".into())]);
        let o2 = b.process(b"lo\x1b[20");
        assert!(o2.is_empty(), "{o2:?}");
        let o3 = b.process(b"1~y");
        assert_eq!(
            o3,
            vec![
                StdinOutput::Paste("hello".into()),
                StdinOutput::Data("y".into())
            ]
        );
    }

    #[test]
    fn lone_esc_waits_then_flushes() {
        let mut b = StdinBuffer::with_escape_timeout_ms(10);
        assert!(b.process(b"\x1b").is_empty());
        let now = Instant::now() + Duration::from_millis(20);
        assert_eq!(b.check_timeout(now), vec![StdinOutput::Data("\x1b".into())]);
    }

    #[test]
    fn meta_pair_is_one_sequence() {
        let mut b = StdinBuffer::new();
        assert_eq!(b.process(b"\x1bm"), vec![StdinOutput::Data("\x1bm".into())]);
    }
}
