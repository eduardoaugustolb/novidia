//! Minimal ANSI terminal parser.
//!
//! The parser maintains a character grid, cursor movement, the common CSI
//! sequences (erase, insert/delete, scroll) and a bounded scrollback of the
//! lines that scrolled off the top. It is intentionally small: it understands
//! enough of ECMA-48 to keep a terminal view and a scrollback usable without
//! pulling in a full VT emulator.
//!
//! Unsupported sequences are consumed and ignored, never printed.

use crate::scrollback::BoundedScrollback;

const TAB_WIDTH: usize = 8;

/// Parser state machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ParseState {
    /// Regular text.
    Ground,
    /// Escape sequence introducer.
    Escape,
    /// Control sequence introducer (`CSI`).
    Csi,
    /// Operating system command.
    Osc,
    /// Escape byte inside an operating system command.
    OscEscape,
    /// Device control string.
    StringSeq,
    /// Escape byte inside a device control string.
    StringSeqEscape,
}

/// A character grid terminal parser with bounded scrollback.
#[derive(Debug, Clone)]
pub struct TerminalParser {
    rows: usize,
    cols: usize,
    screen: Vec<Vec<char>>,
    cursor_row: usize,
    cursor_col: usize,
    saved_cursor: (usize, usize),
    scrollback: BoundedScrollback,
    pending: Vec<u8>,
    state: ParseState,
    params: String,
}

impl TerminalParser {
    /// Creates a parser for a `rows` x `cols` terminal.
    pub fn new(rows: u16, cols: u16, scrollback_lines: usize, scrollback_max_bytes: usize) -> Self {
        let rows = usize::from(rows.max(1));
        let cols = usize::from(cols.max(1));
        TerminalParser {
            rows,
            cols,
            screen: vec![vec![' '; cols]; rows],
            cursor_row: 0,
            cursor_col: 0,
            saved_cursor: (0, 0),
            scrollback: BoundedScrollback::new(scrollback_lines, scrollback_max_bytes),
            pending: Vec::new(),
            state: ParseState::Ground,
            params: String::new(),
        }
    }

    /// Feeds raw bytes and returns the plain text they produced.
    ///
    /// Escape sequences are consumed and do not appear in the returned text.
    pub fn feed(&mut self, bytes: &[u8]) -> String {
        let mut buffer = std::mem::take(&mut self.pending);
        buffer.extend_from_slice(bytes);
        let mut text = String::new();

        'outer: loop {
            match std::str::from_utf8(&buffer) {
                Ok(valid) => {
                    let valid = valid.to_owned();
                    buffer.clear();
                    for character in valid.chars() {
                        self.handle_character(character, &mut text);
                    }
                    break 'outer;
                }
                Err(error) => {
                    let valid_up_to = error.valid_up_to();
                    let error_len = error.error_len();
                    let valid = String::from_utf8_lossy(&buffer[..valid_up_to]).into_owned();
                    for character in valid.chars() {
                        self.handle_character(character, &mut text);
                    }
                    buffer.drain(..valid_up_to);
                    match error_len {
                        None => break 'outer,
                        Some(len) => {
                            text.push('\u{FFFD}');
                            buffer.drain(..len);
                        }
                    }
                }
            }
        }

        self.pending = buffer;
        text
    }

    /// Resizes the terminal grid.
    pub fn resize(&mut self, rows: u16, cols: u16) {
        let rows = usize::from(rows.max(1));
        let cols = usize::from(cols.max(1));
        if rows < self.screen.len() {
            self.screen.truncate(rows);
        } else {
            while self.screen.len() < rows {
                self.screen.push(vec![' '; self.cols]);
            }
        }
        for line in &mut self.screen {
            line.resize(cols, ' ');
        }
        self.rows = rows;
        self.cols = cols;
        self.cursor_row = self.cursor_row.min(rows - 1);
        self.cursor_col = self.cursor_col.min(cols - 1);
    }

    /// Current terminal height in rows.
    pub fn rows(&self) -> u16 {
        self.rows as u16
    }

    /// Current terminal width in columns.
    pub fn cols(&self) -> u16 {
        self.cols as u16
    }

    /// Cursor position as `(row, column)`, zero based.
    pub fn cursor_position(&self) -> (usize, usize) {
        (self.cursor_row, self.cursor_col)
    }

    /// Visible screen lines, one entry per row, without trailing spaces.
    pub fn screen_lines(&self) -> Vec<String> {
        self.screen.iter().map(|line| render_line(line)).collect()
    }

    /// Visible screen as text, rows joined with `\n`.
    pub fn screen_text(&self) -> String {
        self.screen_lines().join("\n")
    }

    /// Retained scrollback lines in chronological order.
    pub fn scrollback_lines(&self) -> Vec<String> {
        self.scrollback.lines()
    }

    /// Retained scrollback as text, lines joined with `\n`.
    pub fn scrollback_text(&self) -> String {
        self.scrollback.text()
    }

    /// Removes every retained scrollback line.
    pub fn clear_scrollback(&mut self) {
        self.scrollback.clear();
    }

    fn handle_character(&mut self, character: char, text: &mut String) {
        match self.state {
            ParseState::Ground => self.handle_ground(character, text),
            ParseState::Escape => self.handle_escape(character),
            ParseState::Csi => self.handle_csi(character),
            ParseState::Osc => match character {
                '\u{7}' => self.state = ParseState::Ground,
                '\u{1b}' => self.state = ParseState::OscEscape,
                _ => {}
            },
            ParseState::OscEscape => {
                self.state = if character == '\\' {
                    ParseState::Ground
                } else {
                    ParseState::Osc
                };
            }
            ParseState::StringSeq => match character {
                '\u{7}' => self.state = ParseState::Ground,
                '\u{1b}' => self.state = ParseState::StringSeqEscape,
                _ => {}
            },
            ParseState::StringSeqEscape => {
                self.state = if character == '\\' {
                    ParseState::Ground
                } else {
                    ParseState::StringSeq
                };
            }
        }
    }

    fn handle_ground(&mut self, character: char, text: &mut String) {
        match character {
            '\u{1b}' => {
                self.state = ParseState::Escape;
                self.params.clear();
            }
            '\n' => {
                self.line_feed();
                self.cursor_col = 0;
                text.push('\n');
            }
            '\r' => self.cursor_col = 0,
            '\u{8}' => self.cursor_col = self.cursor_col.saturating_sub(1),
            '\t' => {
                let next = (self.cursor_col / TAB_WIDTH + 1) * TAB_WIDTH;
                self.cursor_col = next.min(self.cols - 1);
            }
            '\u{7}' => {}
            control if (control as u32) < 0x20 => {}
            printable => {
                self.put_char(printable);
                text.push(printable);
            }
        }
    }

    fn handle_escape(&mut self, character: char) {
        self.state = ParseState::Ground;
        match character {
            '[' => {
                self.state = ParseState::Csi;
                self.params.clear();
            }
            ']' => self.state = ParseState::Osc,
            'P' | 'X' | '^' | '_' => self.state = ParseState::StringSeq,
            '7' => self.saved_cursor = (self.cursor_row, self.cursor_col),
            '8' => {
                self.cursor_row = self.saved_cursor.0.min(self.rows - 1);
                self.cursor_col = self.saved_cursor.1.min(self.cols - 1);
            }
            'D' => self.line_feed(),
            'M' => self.reverse_index(),
            'c' => self.reset(),
            _ => {}
        }
    }

    fn handle_csi(&mut self, character: char) {
        let code = character as u32;
        if (0x40..=0x7E).contains(&code) {
            self.apply_csi(character);
            self.state = ParseState::Ground;
            self.params.clear();
        } else if character.is_ascii() {
            self.params.push(character);
        }
    }

    fn apply_csi(&mut self, final_byte: char) {
        let private = self.params.starts_with('?');
        let body = if private {
            &self.params[1..]
        } else {
            self.params.as_str()
        };
        let numbers = parse_numbers(body);
        let first = numbers.first().copied().unwrap_or(1).max(1) as usize;

        match final_byte {
            'A' => self.cursor_row = self.cursor_row.saturating_sub(first),
            'B' => self.cursor_row = (self.cursor_row + first).min(self.rows - 1),
            'C' => self.cursor_col = (self.cursor_col + first).min(self.cols - 1),
            'D' => self.cursor_col = self.cursor_col.saturating_sub(first),
            'E' => {
                self.cursor_row = (self.cursor_row + first).min(self.rows - 1);
                self.cursor_col = 0;
            }
            'F' => {
                self.cursor_row = self.cursor_row.saturating_sub(first);
                self.cursor_col = 0;
            }
            'G' | '`' => self.cursor_col = (first - 1).min(self.cols - 1),
            'd' => self.cursor_row = (first - 1).min(self.rows - 1),
            'H' | 'f' => {
                let row = numbers.first().copied().unwrap_or(1).max(1) as usize;
                let col = numbers.get(1).copied().unwrap_or(1).max(1) as usize;
                self.cursor_row = (row - 1).min(self.rows - 1);
                self.cursor_col = (col - 1).min(self.cols - 1);
            }
            'J' => self.erase_display(numbers.first().copied().unwrap_or(0)),
            'K' => self.erase_line(numbers.first().copied().unwrap_or(0)),
            'L' => self.insert_lines(first),
            'M' => self.delete_lines(first),
            'P' => self.delete_chars(first),
            '@' => self.insert_chars(first),
            'X' => self.erase_chars(first),
            'S' => self.scroll_up(first),
            'T' => self.scroll_down(first),
            's' => self.saved_cursor = (self.cursor_row, self.cursor_col),
            'u' => {
                self.cursor_row = self.saved_cursor.0.min(self.rows - 1);
                self.cursor_col = self.saved_cursor.1.min(self.cols - 1);
            }
            _ => {}
        }
    }

    fn put_char(&mut self, character: char) {
        if self.cursor_col >= self.cols {
            self.cursor_col = 0;
            self.line_feed();
        }
        let row = self.cursor_row.min(self.rows - 1);
        self.screen[row][self.cursor_col] = character;
        self.cursor_col += 1;
    }

    fn line_feed(&mut self) {
        if self.cursor_row + 1 >= self.rows {
            self.scroll_up(1);
            self.cursor_row = self.rows - 1;
        } else {
            self.cursor_row += 1;
        }
    }

    fn reverse_index(&mut self) {
        if self.cursor_row == 0 {
            self.scroll_down(1);
        } else {
            self.cursor_row -= 1;
        }
    }

    fn scroll_up(&mut self, count: usize) {
        for _ in 0..count {
            if self.screen.is_empty() {
                break;
            }
            let line = self.screen.remove(0);
            self.scrollback.push(render_line(&line));
            self.screen.push(vec![' '; self.cols]);
        }
    }

    fn scroll_down(&mut self, count: usize) {
        for _ in 0..count {
            if self.screen.is_empty() {
                break;
            }
            self.screen.remove(self.screen.len() - 1);
            self.screen.insert(0, vec![' '; self.cols]);
        }
    }

    fn insert_lines(&mut self, count: usize) {
        for _ in 0..count {
            if self.screen.is_empty() {
                break;
            }
            self.screen.remove(self.screen.len() - 1);
            self.screen.insert(self.cursor_row, vec![' '; self.cols]);
        }
    }

    fn delete_lines(&mut self, count: usize) {
        for _ in 0..count {
            if self.screen.is_empty() {
                break;
            }
            if self.cursor_row < self.screen.len() {
                self.screen.remove(self.cursor_row);
                self.screen.push(vec![' '; self.cols]);
            }
        }
    }

    fn insert_chars(&mut self, count: usize) {
        let row = self.cursor_row.min(self.rows - 1);
        for _ in 0..count {
            if self.cols == 0 {
                break;
            }
            self.screen[row].insert(self.cursor_col, ' ');
            self.screen[row].truncate(self.cols);
        }
    }

    fn delete_chars(&mut self, count: usize) {
        let row = self.cursor_row.min(self.rows - 1);
        for _ in 0..count {
            if self.screen[row].is_empty() {
                break;
            }
            let index = self.cursor_col.min(self.screen[row].len() - 1);
            self.screen[row].remove(index);
            self.screen[row].push(' ');
        }
    }

    fn erase_chars(&mut self, count: usize) {
        let row = self.cursor_row.min(self.rows - 1);
        for offset in 0..count {
            let column = self.cursor_col + offset;
            if column >= self.cols {
                break;
            }
            self.screen[row][column] = ' ';
        }
    }

    fn erase_line(&mut self, mode: u16) {
        let row = self.cursor_row.min(self.rows - 1);
        match mode {
            1 => {
                for column in 0..=self.cursor_col.min(self.cols - 1) {
                    self.screen[row][column] = ' ';
                }
            }
            2 => {
                for column in 0..self.cols {
                    self.screen[row][column] = ' ';
                }
            }
            _ => {
                for column in self.cursor_col.min(self.cols)..self.cols {
                    self.screen[row][column] = ' ';
                }
            }
        }
    }

    fn erase_display(&mut self, mode: u16) {
        match mode {
            1 => {
                for row in 0..=self.cursor_row.min(self.rows - 1) {
                    let limit = if row == self.cursor_row {
                        self.cursor_col.min(self.cols - 1)
                    } else {
                        self.cols - 1
                    };
                    for column in 0..=limit {
                        self.screen[row][column] = ' ';
                    }
                }
            }
            2 | 3 => {
                for row in 0..self.rows {
                    for column in 0..self.cols {
                        self.screen[row][column] = ' ';
                    }
                }
            }
            _ => {
                for row in self.cursor_row.min(self.rows)..self.rows {
                    let start = if row == self.cursor_row {
                        self.cursor_col.min(self.cols)
                    } else {
                        0
                    };
                    for column in start..self.cols {
                        self.screen[row][column] = ' ';
                    }
                }
            }
        }
    }

    fn reset(&mut self) {
        for row in 0..self.rows {
            for column in 0..self.cols {
                self.screen[row][column] = ' ';
            }
        }
        self.cursor_row = 0;
        self.cursor_col = 0;
        self.saved_cursor = (0, 0);
    }
}

fn parse_numbers(body: &str) -> Vec<u16> {
    if body.is_empty() {
        return Vec::new();
    }
    body.split(';')
        .map(|part| part.trim().parse::<u16>().unwrap_or(0))
        .collect()
}

fn render_line(line: &[char]) -> String {
    let rendered: String = line.iter().collect();
    rendered.trim_end_matches(' ').to_owned()
}

#[cfg(test)]
mod tests {
    use super::TerminalParser;

    fn parser(rows: u16, cols: u16) -> TerminalParser {
        TerminalParser::new(rows, cols, 100, 1024 * 1024)
    }

    #[test]
    fn plain_text_is_returned_verbatim() {
        let mut parser = parser(5, 20);
        assert_eq!(parser.feed(b"hello"), "hello");
        assert_eq!(parser.screen_lines()[0], "hello");
    }

    #[test]
    fn escape_sequences_are_not_printed() {
        let mut parser = parser(5, 20);
        let text = parser.feed(b"\x1b[31mred\x1b[0m");
        assert_eq!(text, "red");
        assert_eq!(parser.screen_lines()[0], "red");
    }

    #[test]
    fn osc_sequences_are_ignored() {
        let mut parser = parser(5, 20);
        let text = parser.feed(b"\x1b]0;title\x07ok");
        assert_eq!(text, "ok");
    }

    #[test]
    fn carriage_return_overwrites_the_line() {
        let mut parser = parser(5, 20);
        parser.feed(b"abc\rX");
        assert_eq!(parser.screen_lines()[0], "Xbc");
    }

    #[test]
    fn newline_moves_to_the_next_row() {
        let mut parser = parser(5, 20);
        parser.feed(b"one\ntwo");
        assert_eq!(parser.screen_lines()[0], "one");
        assert_eq!(parser.screen_lines()[1], "two");
    }

    #[test]
    fn wrapped_text_continues_on_the_next_row() {
        let mut parser = parser(5, 3);
        parser.feed(b"abcd");
        assert_eq!(parser.screen_lines()[0], "abc");
        assert_eq!(parser.screen_lines()[1], "d");
    }

    #[test]
    fn scrolled_lines_are_retained_in_scrollback() {
        let mut parser = parser(2, 10);
        parser.feed(b"one\ntwo\nthree");
        assert_eq!(parser.scrollback_lines(), vec!["one".to_owned()]);
        assert_eq!(parser.screen_lines()[0], "two");
        assert_eq!(parser.screen_lines()[1], "three");
    }

    #[test]
    fn cursor_position_is_tracked() {
        let mut parser = parser(5, 20);
        parser.feed(b"\x1b[3;4H");
        assert_eq!(parser.cursor_position(), (2, 3));
    }

    #[test]
    fn erase_line_clears_to_the_end() {
        let mut parser = parser(5, 20);
        parser.feed(b"abcdef\r\x1b[K");
        assert_eq!(parser.screen_lines()[0], "");
    }

    #[test]
    fn resize_keeps_content_and_clamps_the_cursor() {
        let mut parser = parser(5, 20);
        parser.feed(b"hello\r\nworld");
        parser.resize(3, 10);
        assert_eq!(parser.rows(), 3);
        assert_eq!(parser.cols(), 10);
        assert_eq!(parser.screen_lines()[1], "world");
    }

    #[test]
    fn utf8_split_across_chunks_is_preserved() {
        let mut parser = parser(5, 20);
        assert_eq!(parser.feed(&[0xE2, 0x9C]), "");
        assert_eq!(parser.feed(&[0x93]), "✓");
        assert_eq!(parser.screen_lines()[0], "✓");
    }
}
