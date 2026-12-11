//! Port de `pi-tui/utils.ts`: substrato de largura/wrap/truncate ciente de ANSI.
//!
//! Semântica espelhada do TS (ver PARITY.md para desvios conhecidos):
//! - CSI só é reconhecido como ANSI se o byte final ∈ {m,G,K,H,J};
//!   OSC (`ESC]`) e APC (`ESC_`) terminam em BEL ou `ESC\`.
//! - `visibleWidth`: tab conta 3; demais via largura de grafemas.
//! - `truncateToWidth`: no caminho de corte sempre anexa reset (`ESC[0m`)
//!   antes e depois da elipse, e fecha OSC-8 aberto.
//! - `wrapTextWithAnsi`: sem padding e sem reset na última linha; códigos
//!   ativos (SGR + OSC-8) são reabertos após quebras.

use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

// ---------------------------------------------------------------------------
// Escape scanning
// ---------------------------------------------------------------------------

/// Comprimento da sequência de escape reconhecida em `b` (TS `ansiCodeLength`):
/// CSI somente com final em `m,G,K,H,J`; OSC/APC até BEL ou `ESC\`.
/// Retorna 0 se a posição não inicia uma sequência reconhecida.
pub fn ansi_code_len(s: &str, start: usize) -> usize {
    let b = s.as_bytes();
    if start >= b.len() || b[start] != 0x1b {
        return 0;
    }
    if start + 1 >= b.len() {
        return 0;
    }
    match b[start + 1] {
        b'[' => {
            // CSI: parâmetros/intermediários 0x20..=0x3F, final 0x40..=0x7E.
            let mut i = start + 2;
            while i < b.len() && (0x20..=0x3f).contains(&b[i]) {
                i += 1;
            }
            if i < b.len() && (0x40..=0x7e).contains(&b[i]) {
                let fin = b[i] as char;
                if matches!(fin, 'm' | 'G' | 'K' | 'H' | 'J') {
                    return i + 1 - start;
                }
            }
            0
        }
        b']' | b'_' => {
            // OSC / APC terminados por BEL ou ST (ESC '\').
            let mut i = start + 2;
            while i < b.len() {
                if b[i] == 0x07 {
                    return i + 1 - start;
                }
                if b[i] == 0x1b && i + 1 < b.len() && b[i + 1] == b'\\' {
                    return i + 2 - start;
                }
                i += 1;
            }
            0
        }
        _ => 0,
    }
}

/// Como `ansi_code_len`, mas aceita qualquer CSI (para `stripTerminalSequences`
/// e `visibleWidth`, que no TS removem toda sequência de escape).
pub fn any_escape_len(s: &str, start: usize) -> usize {
    let b = s.as_bytes();
    if start >= b.len() || b[start] != 0x1b || start + 1 >= b.len() {
        return 0;
    }
    match b[start + 1] {
        b'[' => {
            let mut i = start + 2;
            while i < b.len() && (0x20..=0x3f).contains(&b[i]) {
                i += 1;
            }
            if i < b.len() && (0x40..=0x7e).contains(&b[i]) {
                return i + 1 - start;
            }
            0
        }
        b']' | b'_' => ansi_code_len(s, start),
        _ => 0,
    }
}

pub fn strip_terminal_sequences(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while i < s.len() {
        let n = any_escape_len(s, i);
        if n > 0 {
            i += n;
            continue;
        }
        let ch_len = s[i..].chars().next().map(|c| c.len_utf8()).unwrap_or(1);
        out.push_str(&s[i..i + ch_len]);
        i += ch_len;
    }
    out
}

// ---------------------------------------------------------------------------
// Grapheme width / visible width
// ---------------------------------------------------------------------------

pub fn graphemes(s: &str) -> Vec<&str> {
    s.grapheme_indices(true).map(|(_, g)| g).collect()
}

/// Largura em células de um único grafema (sem ANSI embutido).
/// Tab = 3 (regra do TS); controles = 0.
pub fn grapheme_width(g: &str) -> usize {
    if g == "\t" {
        return 3;
    }
    if g.is_empty() {
        return 0;
    }
    // Controles C0/C1/DEL têm largura 0 no modelo TS.
    let stripped: String = g
        .chars()
        .filter(|&c| {
            let cp = c as u32;
            !(cp < 0x20 || (0x7f..=0x9f).contains(&cp))
        })
        .collect();
    if stripped.is_empty() {
        return 0;
    }
    UnicodeWidthStr::width(stripped.as_str())
}

pub fn visible_width(s: &str) -> usize {
    // Caminho rápido ASCII sem ESC.
    if !s.contains('\x1b') && s.is_ascii() {
        return s
            .chars()
            .map(|c| {
                if c == '\t' {
                    3
                } else if (0x20..=0x7e).contains(&(c as u32)) {
                    1
                } else {
                    0
                }
            })
            .sum();
    }
    let clean = strip_terminal_sequences(s);
    clean
        .grapheme_indices(true)
        .map(|(_, g)| grapheme_width(g))
        .sum()
}

/// URL do hyperlink OSC-8 ativo na coluna visível `col` (TS `getOsc8LinkAtColumn`).
pub fn get_osc8_link_at_column(line: &str, col: usize) -> Option<String> {
    let mut current_url: Option<String> = None;
    let mut col_cursor = 0usize;
    let mut i = 0usize;
    while i < line.len() {
        let n = ansi_code_len(line, i);
        if n > 0 {
            let code = &line[i..i + n];
            if let Some(rest) = code.strip_prefix("\x1b]8;") {
                // \x1b]8;<params>;<uri>
                if let Some(semi) = rest.find(';') {
                    let uri_raw = &rest[semi + 1..];
                    let uri = uri_raw.trim_end_matches('\x07').trim_end_matches("\x1b\\");
                    if uri.is_empty() {
                        current_url = None;
                    } else {
                        current_url = Some(uri.to_string());
                    }
                }
            }
            i += n;
            continue;
        }
        let g = match line[i..].grapheme_indices(true).next() {
            Some((_, g)) => g,
            None => break,
        };
        let gw = grapheme_width(g);
        if col >= col_cursor && col < col_cursor + gw {
            return current_url;
        }
        col_cursor += gw;
        i += g.len();
    }
    None
}

pub fn is_whitespace_char(c: char) -> bool {
    c.is_whitespace()
}

const PUNCTUATION: &str = "(){}[]<>.,;:'\"!?+-=*/\\|&%^$#@~`";

pub fn is_punctuation_char(c: char) -> bool {
    PUNCTUATION.contains(c)
}

pub fn is_cjk_char(c: char) -> bool {
    let cp = c as u32;
    matches!(cp,
        0x1100..=0x115F      // Hangul Jamo
        | 0x2E80..=0xA4CF    // CJK radicals..Yi (exceto 0x303F tratado à parte)
        | 0xAC00..=0xD7A3    // Hangul syllables
        | 0xF900..=0xFAFF    // CJK compatibility ideographs
        | 0xFE10..=0xFE19
        | 0xFE30..=0xFE6F
        | 0xFF00..=0xFF60    // fullwidth forms
        | 0xFFE0..=0xFFE6
        | 0x1F300..=0x1FAFF
        | 0x20000..=0x3FFFD)
        && cp != 0x303F
}

/// Próxima fronteira de grafema (byte) a partir de `pos` (pos em fronteira).
pub fn next_grapheme_boundary(s: &str, pos: usize) -> usize {
    if pos >= s.len() {
        return s.len();
    }
    match s[pos..].grapheme_indices(true).nth(1) {
        Some((i, _)) => pos + i,
        None => s.len(),
    }
}

pub fn prev_grapheme_boundary(s: &str, pos: usize) -> usize {
    if pos == 0 {
        return 0;
    }
    s[..pos.min(s.len())]
        .grapheme_indices(true)
        .next_back()
        .map(|(i, _)| i)
        .unwrap_or(0)
}

/// Ajusta um byte-índice para baixo até a fronteira de grafema mais próxima.
pub fn snap_grapheme_boundary_down(s: &str, pos: usize) -> usize {
    let pos = pos.min(s.len());
    for (i, _) in s.grapheme_indices(true) {
        if i > pos {
            break;
        }
        if i == pos {
            return pos;
        }
    }
    prev_grapheme_boundary(s, pos)
}

// ---------------------------------------------------------------------------
// Normalização
// ---------------------------------------------------------------------------

pub fn replace_control_characters(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_run = false;
    for c in s.chars() {
        let cp = c as u32;
        if cp < 0x20 || (0x7f..=0x9f).contains(&cp) {
            if !in_run {
                out.push(' ');
                in_run = true;
            }
        } else {
            in_run = false;
            out.push(c);
        }
    }
    out
}

pub fn normalize_terminal_output(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while i < s.len() {
        let n = any_escape_len(s, i);
        if n > 0 {
            out.push_str(&s[i..i + n]);
            i += n;
            continue;
        }
        let c = s[i..].chars().next().unwrap();
        match c {
            '\t' => out.push_str("   "),
            '\u{0e33}' => out.push_str("\u{0e4d}\u{0e32}"), // Thai sara am
            '\u{0eb3}' => out.push_str("\u{0ecd}\u{0eb2}"), // Lao am
            _ => out.push(c),
        }
        i += c.len_utf8();
    }
    out
}

pub fn apply_background_to_line(
    line: &str,
    width: usize,
    bg_fn: &dyn Fn(&str) -> String,
) -> String {
    let w = visible_width(line);
    let padded = if w < width {
        format!("{}{}", line, " ".repeat(width - w))
    } else {
        line.to_string()
    };
    bg_fn(&padded)
}

// ---------------------------------------------------------------------------
// truncateToWidth
// ---------------------------------------------------------------------------

fn osc8_close_for(code: &str) -> Option<String> {
    // code = "\x1b]8;<params>;<uri>..." ; fecha preservando o terminador.
    if !code.starts_with("\x1b]8;") {
        return None;
    }
    let term = if code.ends_with("\x1b\\") {
        "\x1b\\"
    } else {
        "\x07"
    };
    // URI vazio após o segundo ';' => já é um fechamento.
    let rest = &code[4..];
    let uri_empty = match rest.find(';') {
        Some(idx) => {
            let uri = &rest[idx + 1..];
            uri == term || uri.is_empty()
        }
        None => true,
    };
    if uri_empty {
        None
    } else {
        Some(format!("\x1b]8;;{}", term))
    }
}

pub fn truncate_to_width(text: &str, max_width: usize, ellipsis: &str, pad: bool) -> String {
    if max_width == 0 {
        return String::new();
    }
    let vw = visible_width(text);
    if vw <= max_width {
        if pad && vw < max_width {
            return format!("{}{}", text, " ".repeat(max_width - vw));
        }
        return text.to_string();
    }
    let ew = visible_width(ellipsis);
    if ew >= max_width {
        // Elipse maior que o espaço: devolve a elipse cortada.
        return slice_by_column(ellipsis, 0, max_width, false);
    }
    let limit = max_width - ew;
    let mut out = String::new();
    let mut pending_ansi = String::new();
    let mut col = 0usize;
    let mut osc8_close: Option<String> = None;
    let mut i = 0;
    while i < text.len() {
        let n = ansi_code_len(text, i);
        if n > 0 {
            let code = &text[i..i + n];
            if code.starts_with("\x1b]8;") {
                osc8_close = osc8_close_for(code);
            }
            pending_ansi.push_str(code);
            i += n;
            continue;
        }
        let g = match text[i..].grapheme_indices(true).next() {
            Some((_, g)) => g,
            None => break,
        };
        let w = grapheme_width(g);
        if col + w > limit {
            break;
        }
        if !pending_ansi.is_empty() {
            out.push_str(&pending_ansi);
            pending_ansi.clear();
        }
        out.push_str(g);
        col += w;
        i += g.len();
    }
    if let Some(close) = osc8_close {
        out.push_str(&close);
    }
    out.push_str("\x1b[0m");
    out.push_str(ellipsis);
    out.push_str("\x1b[0m");
    if pad {
        let w = visible_width(&out);
        if w < max_width {
            out.push_str(&" ".repeat(max_width - w));
        }
    }
    out
}

// ---------------------------------------------------------------------------
// sliceByColumn
// ---------------------------------------------------------------------------

pub fn slice_by_column(line: &str, start: usize, len: usize, strict: bool) -> String {
    let end = start.saturating_add(len);
    let mut out = String::new();
    let mut pending = String::new();
    let mut col = 0usize;
    let mut i = 0;
    while i < line.len() {
        let n = ansi_code_len(line, i);
        if n > 0 {
            let code = &line[i..i + n];
            if col < start {
                // APC (ex.: cursor marker) antes do intervalo é descartado;
                // demais códigos são carregados como pendentes.
                if !code.starts_with("\x1b_") {
                    pending.push_str(code);
                }
            } else if col < end {
                out.push_str(code);
            }
            i += n;
            continue;
        }
        let g = match line[i..].grapheme_indices(true).next() {
            Some((_, g)) => g,
            None => break,
        };
        let w = grapheme_width(g);
        if col >= start && col < end && (!strict || col + w <= end) {
            if !pending.is_empty() {
                out.push_str(&pending);
                pending.clear();
            }
            out.push_str(g);
        }
        col += w;
        i += g.len();
        if col >= end && !strict {
            // Não-estrito pode ultrapassar com grafema largo, mas nada além
            // do primeiro grafema que cruza o fim é mantido.
            if col > end {
                break;
            }
        }
        if col >= end && strict {
            break;
        }
    }
    out
}

pub fn slice_with_width(line: &str, start: usize, width: usize, strict: bool) -> String {
    slice_by_column(line, start, width, strict)
}

// ---------------------------------------------------------------------------
// AnsiCodeTracker + wrapTextWithAnsi
// ---------------------------------------------------------------------------

#[derive(Default, Clone)]
pub struct AnsiCodeTracker {
    bold: bool,
    dim: bool,
    italic: bool,
    underline: bool,
    blink: bool,
    inverse: bool,
    hidden: bool,
    strike: bool,
    fg: Option<String>,
    bg: Option<String>,
    osc8_open: Option<String>,
    osc8_close: Option<String>,
}

impl AnsiCodeTracker {
    pub fn new() -> Self {
        Self::default()
    }

    /// Alimenta uma sequência de escape completa (CSI SGR ou OSC-8).
    pub fn feed(&mut self, code: &str) {
        if code.starts_with("\x1b[") && code.ends_with('m') {
            self.feed_sgr(&code[2..code.len() - 1]);
        } else if code.starts_with("\x1b]8;") {
            match osc8_close_for(code) {
                Some(close) => {
                    self.osc8_open = Some(code.to_string());
                    self.osc8_close = Some(close);
                }
                None => {
                    self.osc8_open = None;
                    self.osc8_close = None;
                }
            }
        }
    }

    fn feed_sgr(&mut self, param_str: &str) {
        let params: Vec<i64> = if param_str.is_empty() {
            vec![0]
        } else {
            param_str
                .split(';')
                .map(|p| {
                    if p.is_empty() {
                        0
                    } else {
                        p.parse().unwrap_or(0)
                    }
                })
                .collect()
        };
        let mut i = 0;
        while i < params.len() {
            match params[i] {
                0 => {
                    self.bold = false;
                    self.dim = false;
                    self.italic = false;
                    self.underline = false;
                    self.blink = false;
                    self.inverse = false;
                    self.hidden = false;
                    self.strike = false;
                    self.fg = None;
                    self.bg = None;
                }
                1 => self.bold = true,
                2 => self.dim = true,
                3 => self.italic = true,
                4 => self.underline = true,
                5 => self.blink = true,
                7 => self.inverse = true,
                8 => self.hidden = true,
                9 => self.strike = true,
                21 | 24 => self.underline = false,
                22 => {
                    self.bold = false;
                    self.dim = false;
                }
                23 => self.italic = false,
                25 => self.blink = false,
                27 => self.inverse = false,
                28 => self.hidden = false,
                29 => self.strike = false,
                38 | 48 => {
                    let is_fg = params[i] == 38;
                    if let Some((color_params, consumed)) = take_color_params(&params, i + 1) {
                        let joined: Vec<String> =
                            color_params.iter().map(|n| n.to_string()).collect();
                        let s = format!("{};{}", params[i], joined.join(";"));
                        if is_fg {
                            self.fg = Some(s);
                        } else {
                            self.bg = Some(s);
                        }
                        i += consumed;
                    }
                }
                39 => self.fg = None,
                49 => self.bg = None,
                _ => {}
            }
            i += 1;
        }
    }

    pub fn active_codes(&self) -> String {
        let mut attrs: Vec<&str> = Vec::new();
        if self.bold {
            attrs.push("1");
        }
        if self.dim {
            attrs.push("2");
        }
        if self.italic {
            attrs.push("3");
        }
        if self.underline {
            attrs.push("4");
        }
        if self.blink {
            attrs.push("5");
        }
        if self.inverse {
            attrs.push("7");
        }
        if self.hidden {
            attrs.push("8");
        }
        if self.strike {
            attrs.push("9");
        }
        let mut parts: Vec<String> = attrs.iter().map(|s| s.to_string()).collect();
        if let Some(fg) = &self.fg {
            parts.push(fg.clone());
        }
        if let Some(bg) = &self.bg {
            parts.push(bg.clone());
        }
        let mut out = String::new();
        if !parts.is_empty() {
            out.push_str(&format!("\x1b[{}m", parts.join(";")));
        }
        if let Some(open) = &self.osc8_open {
            out.push_str(open);
        }
        out
    }

    /// Reset de fim de linha do TS: só underline/strike + fechar OSC-8.
    pub fn line_end_reset(&self) -> String {
        let mut out = String::new();
        if self.underline {
            out.push_str("\x1b[24m");
        }
        if self.strike {
            out.push_str("\x1b[29m");
        }
        if let Some(close) = &self.osc8_close {
            out.push_str(close);
            // O TS fecha o link no reset; zera estado para não reabrir à toa
            // é tratado pelo chamador via feed do próximo código.
        }
        out
    }
}

/// Retorna (params da cor, quantos índices foram consumidos a partir de `start`).
fn take_color_params(params: &[i64], start: usize) -> Option<(Vec<i64>, usize)> {
    if start >= params.len() {
        return None;
    }
    match params[start] {
        5 => {
            if start + 1 < params.len() {
                Some((vec![5, params[start + 1]], 2))
            } else {
                None
            }
        }
        2 => {
            if start + 3 < params.len() {
                Some((
                    vec![2, params[start + 1], params[start + 2], params[start + 3]],
                    4,
                ))
            } else {
                None
            }
        }
        _ => None,
    }
}

#[derive(Debug, Clone)]
struct Token {
    ansi: String,
    text: String,
    width: usize,
    is_space: bool,
    is_newline: bool,
}

fn tokenize_for_wrap(text: &str) -> Vec<Token> {
    let mut tokens: Vec<Token> = Vec::new();
    let mut pending = String::new();
    let mut i = 0;
    let mut cur: Option<Token> = None;
    macro_rules! flush_cur {
        () => {
            if let Some(t) = cur.take() {
                tokens.push(t);
            }
        };
    }
    while i < text.len() {
        let n = ansi_code_len(text, i);
        if n > 0 {
            pending.push_str(&text[i..i + n]);
            i += n;
            continue;
        }
        // Quebra de linha literal (\n ou \r\n / \r vira um token newline).
        if text[i..].starts_with("\r\n")
            || text.as_bytes()[i] == b'\n'
            || text.as_bytes()[i] == b'\r'
        {
            flush_cur!();
            let adv = if text[i..].starts_with("\r\n") { 2 } else { 1 };
            tokens.push(Token {
                ansi: std::mem::take(&mut pending),
                text: "\n".to_string(),
                width: 0,
                is_space: false,
                is_newline: true,
            });
            i += adv;
            continue;
        }
        let g = match text[i..].grapheme_indices(true).next() {
            Some((_, g)) => g,
            None => break,
        };
        let first = g.chars().next().unwrap_or(' ');
        let is_space = g.chars().all(|c| c == ' ' || c == '\t');
        let own_token = is_cjk_char(first);
        if !pending.is_empty() {
            flush_cur!();
            cur = Some(Token {
                ansi: std::mem::take(&mut pending),
                text: String::new(),
                width: 0,
                is_space,
                is_newline: false,
            });
        }
        let need_new = match &cur {
            None => true,
            Some(t) => t.is_space != is_space || own_token,
        };
        if need_new {
            flush_cur!();
            cur = Some(Token {
                ansi: String::new(),
                text: String::new(),
                width: 0,
                is_space,
                is_newline: false,
            });
        }
        let t = cur.as_mut().unwrap();
        t.text.push_str(g);
        t.width += grapheme_width(g);
        i += g.len();
    }
    flush_cur!();
    tokens
}

fn rtrim_line(s: &str) -> String {
    // trimEnd sobre espaços visíveis no fim (códigos ANSI após o último
    // espaço são preservados na medida do possível).
    let trimmed = s.trim_end_matches(' ');
    trimmed.to_string()
}

pub fn wrap_text_with_ansi(text: &str, width: usize) -> Vec<String> {
    if width == 0 {
        return vec![text.to_string()];
    }
    if text.is_empty() {
        return vec![String::new()];
    }
    let tokens = tokenize_for_wrap(text);
    let mut tracker = AnsiCodeTracker::new();
    let mut lines: Vec<String> = Vec::new();
    let mut cur = String::new();
    let mut cur_w = 0usize;
    let mut keep_leading_spaces = true;

    let flush =
        |lines: &mut Vec<String>, cur: &mut String, tracker: &AnsiCodeTracker, with_reset: bool| {
            let mut line = rtrim_line(cur);
            if with_reset {
                line.push_str(&tracker.line_end_reset());
            }
            lines.push(line);
            cur.clear();
        };

    for token in &tokens {
        if token.is_newline {
            // Códigos que precedem a quebra alimentam o tracker.
            feed_ansi_str(&mut tracker, &token.ansi);
            flush(&mut lines, &mut cur, &tracker, false);
            cur_w = 0;
            keep_leading_spaces = true;
            cur.push_str(&tracker.active_codes());
            continue;
        }
        if token.width > width && !token.is_space {
            // Palavra longa: quebra grafema a grafema.
            if cur_w > 0 {
                feed_ansi_str(&mut tracker, &token.ansi);
                cur.push_str(&token.ansi);
                flush(&mut lines, &mut cur, &tracker, true);
            } else {
                feed_ansi_str(&mut tracker, &token.ansi);
            }
            let mut chunk = tracker.active_codes();
            let mut chunk_w = 0usize;
            for g in graphemes(&token.text) {
                let w = grapheme_width(g);
                if chunk_w + w > width && chunk_w > 0 {
                    let mut line = rtrim_line(&chunk);
                    line.push_str(&tracker.line_end_reset());
                    lines.push(line);
                    chunk = tracker.active_codes();
                    chunk_w = 0;
                }
                chunk.push_str(g);
                chunk_w += w;
            }
            cur = chunk;
            cur_w = chunk_w;
            continue;
        }
        if token.is_space {
            feed_ansi_str(&mut tracker, &token.ansi);
            if cur_w == 0 && !keep_leading_spaces {
                // Espaço inicial após quebra por overflow: descarta o texto.
                continue;
            }
            if cur_w > 0 && cur_w + token.width > width {
                flush(&mut lines, &mut cur, &tracker, true);
                cur_w = 0;
                keep_leading_spaces = false;
                cur.push_str(&tracker.active_codes());
                continue;
            }
            cur.push_str(&token.ansi);
            cur.push_str(&token.text);
            cur_w += token.width;
            continue;
        }
        // Token de palavra normal.
        if cur_w > 0 && cur_w + token.width > width {
            flush(&mut lines, &mut cur, &tracker, true);
            feed_ansi_str(&mut tracker, &token.ansi);
            cur.push_str(&tracker.active_codes());
            cur.push_str(&token.text);
            cur_w = token.width;
            keep_leading_spaces = false;
        } else {
            if cur_w == 0 {
                feed_ansi_str(&mut tracker, &token.ansi);
                cur.push_str(&tracker.active_codes());
            } else {
                feed_ansi_str(&mut tracker, &token.ansi);
                cur.push_str(&token.ansi);
            }
            cur.push_str(&token.text);
            cur_w += token.width;
            keep_leading_spaces = false;
        }
    }
    lines.push(rtrim_line(&cur));
    lines
}

fn feed_ansi_str(tracker: &mut AnsiCodeTracker, ansi: &str) {
    let mut i = 0;
    while i < ansi.len() {
        let n = ansi_code_len(ansi, i);
        if n > 0 {
            tracker.feed(&ansi[i..i + n]);
            i += n;
        } else {
            break;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn visible_width_tab_is_three() {
        assert_eq!(visible_width("a\tb"), 5);
        assert_eq!(visible_width("\x1b[31mred\x1b[0m"), 3);
        assert_eq!(visible_width(""), 0);
    }

    #[test]
    fn truncate_plain_appends_reset() {
        let out = truncate_to_width("hello world", 8, "...", false);
        assert_eq!(visible_width(&out), 8);
        assert!(out.contains("\x1b[0m"), "reseta sempre: {out:?}");
        assert!(
            strip_terminal_sequences(&out).starts_with("hello.."),
            "{out:?}"
        );
    }

    #[test]
    fn truncate_noop_when_fits() {
        assert_eq!(truncate_to_width("hi", 5, "...", false), "hi");
        assert_eq!(truncate_to_width("hi", 5, "...", true), "hi   ");
    }

    #[test]
    fn wrap_basic_and_long_word() {
        assert_eq!(
            wrap_text_with_ansi("hello world foo", 5),
            vec!["hello", "world", "foo"]
        );
        let lines = wrap_text_with_ansi("abcdefghij", 4);
        assert_eq!(lines, vec!["abcd", "efgh", "ij"]);
        assert_eq!(wrap_text_with_ansi("", 10), vec![""]);
    }

    #[test]
    fn wrap_preserves_newlines() {
        assert_eq!(wrap_text_with_ansi("one\ntwo", 10), vec!["one", "two"]);
    }

    #[test]
    fn slice_columns() {
        assert_eq!(slice_by_column("hello", 1, 3, false), "ell");
        assert_eq!(slice_by_column("hello", 1, 3, true), "ell");
    }

    #[test]
    fn ansi_code_len_recognition() {
        assert_eq!(ansi_code_len("\x1b[31m", 0), 5);
        // Final 'h' não é reconhecido pelo ansiCodeLength do TS.
        assert_eq!(ansi_code_len("\x1b[?25h", 0), 0);
        assert_eq!(
            ansi_code_len("\x1b]8;;http://x\x1b\\", 0),
            "\x1b]8;;http://x\x1b\\".len()
        );
        assert_eq!(ansi_code_len("\x1b_pi:c\x07", 0), "\x1b_pi:c\x07".len());
    }

    #[test]
    fn tracker_consumes_color_params() {
        let mut t = AnsiCodeTracker::new();
        t.feed("\x1b[38;5;196m");
        assert_eq!(t.active_codes(), "\x1b[38;5;196m");
        t.feed("\x1b[1m");
        assert_eq!(t.active_codes(), "\x1b[1;38;5;196m");
        t.feed("\x1b[0m");
        assert_eq!(t.active_codes(), "");
        t.feed("\x1b[48;2;10;20;30m");
        assert_eq!(t.active_codes(), "\x1b[48;2;10;20;30m");
    }
}
