//! Port dos trechos legados de `tui/src/tui.ts`: `MultilineInputState`,
//! `parseTerminalKey` e `splitStdinTokens` (usados pelo picker de modelo no
//! caminho legado; o caminho pi usa a mesma máquina de estados do picker).

use crate::pi_tui::keys::{parse_kitty_csi_u, parse_modify_other_keys};

#[derive(Debug, Clone, PartialEq)]
pub enum ParsedKey {
    Enter,
    ShiftEnter,
    AltEnter,
    Tab,
    ShiftTab,
    Escape,
    Backspace,
    AltBackspace,
    Delete,
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    Ctrl(char),
    AltM,
    Text(String),
}

fn decode_modifiers(wire: u32) -> (bool, bool, bool) {
    let bits = wire.saturating_sub(1);
    (bits & 1 != 0, bits & 2 != 0, bits & 4 != 0)
}

pub fn parse_terminal_key(seq: &str) -> ParsedKey {
    // Kitty CSI-u
    if let Some(k) = parse_kitty_csi_u(seq) {
        let (shift, alt, ctrl) = decode_modifiers(k.mods_raw as u32 + 1);
        let cp = k.codepoint;
        return match cp {
            13 => {
                if shift {
                    ParsedKey::ShiftEnter
                } else if alt {
                    ParsedKey::AltEnter
                } else {
                    ParsedKey::Enter
                }
            }
            9 => {
                if shift {
                    ParsedKey::ShiftTab
                } else {
                    ParsedKey::Tab
                }
            }
            27 => ParsedKey::Escape,
            127 | 8 => {
                if alt {
                    ParsedKey::AltBackspace
                } else {
                    ParsedKey::Backspace
                }
            }
            99 if ctrl => ParsedKey::Ctrl('c'),
            108 if ctrl => ParsedKey::Ctrl('l'),
            109 if ctrl => ParsedKey::Ctrl('m'),
            97 if ctrl => ParsedKey::Ctrl('a'),
            101 if ctrl => ParsedKey::Ctrl('e'),
            106 if ctrl => ParsedKey::Ctrl('j'),
            107 if ctrl => ParsedKey::Ctrl('k'),
            117 if ctrl => ParsedKey::Ctrl('u'),
            119 if ctrl => ParsedKey::Ctrl('w'),
            109 if alt => ParsedKey::AltM,
            _ if cp >= 32 && !ctrl && !alt => ParsedKey::Text(
                char::from_u32(cp)
                    .map(|c| c.to_string())
                    .unwrap_or_default(),
            ),
            _ => ParsedKey::Text(seq.to_string()),
        };
    }
    // modifyOtherKeys ESC[27;<mod>;<cp>~
    if let Some(m) = parse_modify_other_keys(seq) {
        let (shift, alt, ctrl) = decode_modifiers(m.mods_raw as u32 + 1);
        return match m.codepoint {
            13 => {
                if shift {
                    ParsedKey::ShiftEnter
                } else if alt {
                    ParsedKey::AltEnter
                } else {
                    ParsedKey::Enter
                }
            }
            9 => {
                if shift {
                    ParsedKey::ShiftTab
                } else {
                    ParsedKey::Tab
                }
            }
            109 if ctrl => ParsedKey::Ctrl('m'),
            99 if ctrl => ParsedKey::Ctrl('c'),
            _ => ParsedKey::Text(seq.to_string()),
        };
    }
    match seq {
        "\r" | "\x1bOM" => ParsedKey::Enter,
        "\n" => ParsedKey::Ctrl('j'),
        "\x1b\r" => ParsedKey::AltEnter,
        "\t" => ParsedKey::Tab,
        "\x1b[Z" => ParsedKey::ShiftTab,
        "\x1b" => ParsedKey::Escape,
        "\x7f" | "\x08" => ParsedKey::Backspace,
        "\x1b\x7f" | "\x1b\x08" => ParsedKey::AltBackspace,
        "\x1b[3~" => ParsedKey::Delete,
        "\x1b[A" | "\x1bOA" => ParsedKey::Up,
        "\x1b[B" | "\x1bOB" => ParsedKey::Down,
        "\x1b[C" | "\x1bOC" => ParsedKey::Right,
        "\x1b[D" | "\x1bOD" => ParsedKey::Left,
        "\x1b[H" | "\x1bOH" | "\x1b[1~" => ParsedKey::Home,
        "\x1b[F" | "\x1bOF" | "\x1b[4~" => ParsedKey::End,
        "\x01" => ParsedKey::Ctrl('a'),
        "\x03" => ParsedKey::Ctrl('c'),
        "\x05" => ParsedKey::Ctrl('e'),
        "\x0b" => ParsedKey::Ctrl('k'),
        "\x0c" => ParsedKey::Ctrl('l'),
        "\x15" => ParsedKey::Ctrl('u'),
        "\x17" => ParsedKey::Ctrl('w'),
        "\x1bm" | "\x1bM" => ParsedKey::AltM,
        _ => ParsedKey::Text(seq.to_string()),
    }
}

pub fn split_stdin_tokens(input: &str) -> Vec<String> {
    let bytes = input.as_bytes();
    let mut tokens = Vec::new();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == 0x1b {
            if i + 1 < bytes.len() && (bytes[i + 1] == b'[' || bytes[i + 1] == b'O') {
                // Consome parâmetros até o byte final (0x40..=0x7E).
                let mut j = i + 2;
                while j < bytes.len() && !(0x40..=0x7e).contains(&bytes[j]) {
                    j += 1;
                }
                if j < bytes.len() {
                    j += 1;
                }
                tokens.push(input[i..j].to_string());
                i = j;
                continue;
            }
            // ESC + próximo caractere.
            let next_len = if i + 1 < bytes.len() {
                1 + input[i + 1..]
                    .chars()
                    .next()
                    .map(|c| c.len_utf8())
                    .unwrap_or(1)
            } else {
                1
            };
            tokens.push(input[i..(i + next_len).min(bytes.len())].to_string());
            i += next_len;
            continue;
        }
        let ch_len = input[i..].chars().next().map(|c| c.len_utf8()).unwrap_or(1);
        tokens.push(input[i..i + ch_len].to_string());
        i += ch_len;
    }
    tokens
}

// ---------------------------------------------------------------------------
// MultilineInputState
// ---------------------------------------------------------------------------

pub struct MultilineInputState {
    pub lines: Vec<String>,
    pub row: usize,
    pub col: usize,
    pub history: Vec<String>,
    history_index: i64,
    draft_before_history: String,
}

impl Default for MultilineInputState {
    fn default() -> Self {
        Self::new()
    }
}

impl MultilineInputState {
    pub fn new() -> Self {
        Self {
            lines: vec![String::new()],
            row: 0,
            col: 0,
            history: Vec::new(),
            history_index: -1,
            draft_before_history: String::new(),
        }
    }

    pub fn value(&self) -> String {
        self.lines.join("\n")
    }

    pub fn set_value(&mut self, text: &str) {
        if text.is_empty() {
            self.lines = vec![String::new()];
        } else {
            self.lines = text
                .replace("\r\n", "\n")
                .split('\n')
                .map(|s| s.to_string())
                .collect();
        }
        self.row = self.lines.len() - 1;
        self.col = self.lines[self.row].len();
    }

    pub fn clear(&mut self) {
        self.lines = vec![String::new()];
        self.row = 0;
        self.col = 0;
        self.history_index = -1;
        self.draft_before_history = String::new();
    }

    pub fn insert_text(&mut self, text: &str) {
        let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
        let line = self.lines[self.row].clone();
        let before = &line[..self.col.min(line.len())];
        let after = &line[self.col.min(line.len())..];
        let parts: Vec<&str> = normalized.split('\n').collect();
        let orig_row = self.row;
        let mut new_lines: Vec<String> = Vec::new();
        if parts.len() == 1 {
            new_lines.push(format!("{}{}{}", before, parts[0], after));
            self.col = before.len() + parts[0].len();
        } else {
            new_lines.push(format!("{}{}", before, parts[0]));
            for p in &parts[1..parts.len() - 1] {
                new_lines.push(p.to_string());
            }
            new_lines.push(format!("{}{}", parts[parts.len() - 1], after));
            self.row = orig_row + parts.len() - 1;
            self.col = parts[parts.len() - 1].len();
        }
        let tail: Vec<String> = self.lines.drain(orig_row + 1..).collect();
        self.lines.truncate(orig_row);
        self.lines.extend(new_lines);
        self.lines.extend(tail);
        self.row = self.row.min(self.lines.len() - 1);
    }

    pub fn insert_newline(&mut self) {
        self.insert_text("\n");
    }

    pub fn backspace(&mut self) {
        if self.col > 0 {
            let line = self.lines[self.row].clone();
            let prev = prev_char_boundary(&line, self.col);
            let mut new_line = String::new();
            new_line.push_str(&line[..prev]);
            new_line.push_str(&line[self.col..]);
            self.lines[self.row] = new_line;
            self.col = prev;
        } else if self.row > 0 {
            let current = self.lines.remove(self.row);
            self.row -= 1;
            self.col = self.lines[self.row].len();
            self.lines[self.row].push_str(&current);
        }
    }

    pub fn delete_forward(&mut self) {
        let line = self.lines[self.row].clone();
        if self.col < line.len() {
            let next = next_char_boundary(&line, self.col);
            let mut new_line = String::new();
            new_line.push_str(&line[..self.col]);
            new_line.push_str(&line[next..]);
            self.lines[self.row] = new_line;
        } else if self.row + 1 < self.lines.len() {
            let next = self.lines.remove(self.row + 1);
            self.lines[self.row].push_str(&next);
        }
    }

    pub fn delete_word_back(&mut self) {
        if self.col == 0 {
            self.backspace();
            return;
        }
        let line = self.lines[self.row].clone();
        let before = &line[..self.col];
        let trimmed_end_len = before.trim_end().len();
        // Remove /\S+\s*$/ do lado esquerdo.
        let start = {
            let core = &before[..trimmed_end_len];
            match core.rfind(char::is_whitespace) {
                Some(idx) => idx + core[idx..].chars().next().unwrap().len_utf8(),
                None => 0,
            }
        };
        if start < self.col {
            let after = &line[self.col..];
            self.lines[self.row] = format!("{}{}", &before[..start], after);
            self.col = start;
        } else {
            self.backspace();
        }
    }

    pub fn kill_to_start(&mut self) {
        let line = self.lines[self.row].clone();
        self.lines[self.row] = line[self.col..].to_string();
        self.col = 0;
    }

    pub fn kill_to_end(&mut self) {
        let line = self.lines[self.row].clone();
        self.lines[self.row] = line[..self.col].to_string();
    }

    pub fn move_left(&mut self) {
        if self.col > 0 {
            self.col = prev_char_boundary(&self.lines[self.row].clone(), self.col);
        } else if self.row > 0 {
            self.row -= 1;
            self.col = self.lines[self.row].len();
        }
    }

    pub fn move_right(&mut self) {
        let line = self.lines[self.row].clone();
        if self.col < line.len() {
            self.col = next_char_boundary(&line, self.col);
        } else if self.row + 1 < self.lines.len() {
            self.row += 1;
            self.col = 0;
        }
    }

    pub fn move_home(&mut self) {
        self.col = 0;
    }

    pub fn move_end(&mut self) {
        self.col = self.lines[self.row].len();
    }

    pub fn move_up_or_history(&mut self) {
        if self.row > 0 {
            self.row -= 1;
            self.col = self.col.min(self.lines[self.row].len());
            return;
        }
        if self.col == 0 && !self.history.is_empty() {
            if self.history_index < 0 {
                self.draft_before_history = self.value();
                self.history_index = self.history.len() as i64 - 1;
            } else if self.history_index > 0 {
                self.history_index -= 1;
            } else {
                return;
            }
            let entry = self.history[self.history_index as usize].clone();
            self.set_value(&entry);
            self.row = 0;
            self.col = 0;
        }
    }

    pub fn move_down_or_history(&mut self) {
        if self.row + 1 < self.lines.len() {
            self.row += 1;
            self.col = self.col.min(self.lines[self.row].len());
            return;
        }
        if self.history_index >= 0 {
            let last = self.history.len() as i64 - 1;
            if self.history_index < last {
                self.history_index += 1;
                let entry = self.history[self.history_index as usize].clone();
                self.set_value(&entry);
                self.row = 0;
                self.col = 0;
            } else {
                let draft = std::mem::take(&mut self.draft_before_history);
                self.history_index = -1;
                self.set_value(&draft);
            }
        }
    }

    pub fn commit_history(&mut self, text: &str) {
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return;
        }
        if self.history.last().is_some_and(|h| h == trimmed) {
            self.history_index = -1;
            return;
        }
        self.history.push(trimmed.to_string());
        self.history_index = -1;
    }
}

fn prev_char_boundary(s: &str, pos: usize) -> usize {
    let mut prev = 0;
    for (idx, _) in s.char_indices() {
        if idx >= pos {
            break;
        }
        prev = idx;
    }
    if pos > 0 && pos <= s.len() && s.is_char_boundary(pos) {
        // volta um codepoint a partir de pos
        let before = &s[..pos];
        before.char_indices().last().map(|(i, _)| i).unwrap_or(0)
    } else {
        prev
    }
}

fn next_char_boundary(s: &str, pos: usize) -> usize {
    if pos >= s.len() {
        return s.len();
    }
    match s[pos..].chars().next() {
        Some(c) => pos + c.len_utf8(),
        None => s.len(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn multiline_editing() {
        let mut input = MultilineInputState::new();
        input.insert_text("ab\ncd");
        assert_eq!(input.value(), "ab\ncd");
        assert_eq!((input.row, input.col), (1, 2));
        input.move_home();
        input.backspace();
        assert_eq!(input.value(), "abcd");
        input.set_value("hello world");
        input.delete_word_back();
        assert_eq!(input.value(), "hello ");
        input.commit_history("hello ");
        input.clear();
        input.move_up_or_history();
        assert_eq!(input.value(), "hello"); // commitHistory faz trim, como no TS
    }

    #[test]
    fn key_parsing() {
        assert_eq!(parse_terminal_key("\x03"), ParsedKey::Ctrl('c'));
        assert_eq!(parse_terminal_key("\x1b[Z"), ParsedKey::ShiftTab);
        assert_eq!(parse_terminal_key("\x1bm"), ParsedKey::AltM);
        assert_eq!(parse_terminal_key("x"), ParsedKey::Text("x".into()));
        assert_eq!(split_stdin_tokens("a\x1b[Ab").len(), 3);
    }
}
