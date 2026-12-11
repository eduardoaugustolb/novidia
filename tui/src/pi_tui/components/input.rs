//! Port de `components/input.ts`: editor de linha única com kill-ring.

use super::{identity_fn, ThemeFn};
use crate::pi_tui::kill_ring::{KillRing, PushOptions};
use crate::pi_tui::tui::{
    render_fake_cursor, Component, InputContext, TuiMouseEvent, TuiMouseEventResult,
    TuiMouseEventType, CURSOR_MARKER,
};
use crate::pi_tui::undo_stack::UndoStack;
use crate::pi_tui::utils;
use crate::pi_tui::word_navigation::{find_word_backward, find_word_forward};
use std::rc::Rc;
use unicode_segmentation::UnicodeSegmentation;

#[derive(Clone)]
struct InputSnapshot {
    value: String,
    cursor: usize,
}

pub struct InputOptions {
    pub prompt: String,
    pub placeholder: String,
    pub placeholder_style: ThemeFn,
}

impl Default for InputOptions {
    fn default() -> Self {
        Self {
            prompt: "> ".to_string(),
            placeholder: String::new(),
            placeholder_style: identity_fn(),
        }
    }
}

pub struct Input {
    prompt: String,
    placeholder: String,
    placeholder_style: ThemeFn,
    value: String,
    cursor: usize,
    pub focused: bool,
    pub on_submit: Option<Rc<dyn Fn(String)>>,
    pub on_escape: Option<Rc<dyn Fn()>>,
    kill_ring: KillRing,
    undo_stack: UndoStack<InputSnapshot>,
    rendered_start_column: usize,
    in_paste: bool,
    paste_buffer: String,
    last_action_was_kill: bool,
    last_was_yank: bool,
}

impl Input {
    pub fn new(options: InputOptions) -> Self {
        Self {
            prompt: options.prompt,
            placeholder: options.placeholder,
            placeholder_style: options.placeholder_style,
            value: String::new(),
            cursor: 0,
            focused: false,
            on_submit: None,
            on_escape: None,
            kill_ring: KillRing::new(),
            undo_stack: UndoStack::new(),
            rendered_start_column: 0,
            in_paste: false,
            paste_buffer: String::new(),
            last_action_was_kill: false,
            last_was_yank: false,
        }
    }

    pub fn get_value(&self) -> &str {
        &self.value
    }

    pub fn set_value(&mut self, value: &str) {
        self.value = value.to_string();
        self.cursor =
            utils::snap_grapheme_boundary_down(&self.value, self.cursor.min(self.value.len()));
    }

    pub fn get_cursor(&self) -> usize {
        self.cursor
    }

    pub fn set_cursor(&mut self, pos: usize) {
        self.cursor = utils::snap_grapheme_boundary_down(&self.value, pos.min(self.value.len()));
    }

    fn snapshot(&self) -> InputSnapshot {
        InputSnapshot {
            value: self.value.clone(),
            cursor: self.cursor,
        }
    }

    fn push_undo(&mut self) {
        let snap = self.snapshot();
        self.undo_stack.push(snap);
    }

    fn mark_non_kill(&mut self) {
        self.last_action_was_kill = false;
        self.last_was_yank = false;
    }

    fn insert_at_cursor(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        self.push_undo();
        self.value.insert_str(self.cursor, text);
        self.cursor += text.len();
        self.mark_non_kill();
    }

    fn delete_range(&mut self, start: usize, end: usize, kill: Option<bool>) {
        if start >= end {
            return;
        }
        self.push_undo();
        let removed: String = self.value.drain(start..end).collect();
        if self.cursor > start {
            self.cursor = start;
        }
        if let Some(prepend) = kill {
            self.kill_ring.push(
                &removed,
                PushOptions {
                    prepend,
                    accumulate: self.last_action_was_kill,
                },
            );
            self.last_action_was_kill = true;
            self.last_was_yank = false;
        } else {
            self.mark_non_kill();
        }
    }

    fn handle_paste(&mut self, raw: &str) {
        // Input: newlines/CR removidos por inteiro, tab -> 4 espaços.
        let cleaned: String = raw
            .chars()
            .filter(|&c| c != '\n' && c != '\r')
            .flat_map(|c| {
                if c == '\t' {
                    "    ".chars().collect::<Vec<_>>()
                } else {
                    vec![c]
                }
            })
            .collect();
        self.insert_at_cursor(&cleaned);
    }

    fn undo(&mut self) {
        if let Some(snap) = self.undo_stack.pop() {
            self.value = snap.value;
            self.cursor = snap.cursor.min(self.value.len());
            self.mark_non_kill();
        }
    }

    fn yank(&mut self, pop: bool) {
        if pop {
            if !self.last_was_yank || self.kill_ring.len() <= 1 {
                return;
            }
            // Remove o texto yankado anteriormente (aproximação: volta ao snapshot)
            if let Some(snap) = self.undo_stack.pop() {
                self.value = snap.value;
                self.cursor = snap.cursor.min(self.value.len());
            }
            self.kill_ring.rotate();
        }
        if let Some(text) = self.kill_ring.peek().map(|s| s.to_string()) {
            self.push_undo();
            let at = self.cursor;
            self.value.insert_str(at, &text);
            self.cursor = at + text.len();
            self.last_was_yank = true;
            self.last_action_was_kill = false;
        }
    }
}

impl Component for Input {
    fn render(&mut self, width: usize) -> Vec<String> {
        let prompt_w = utils::visible_width(&self.prompt);
        if width <= prompt_w {
            return vec![utils::truncate_to_width(&self.prompt, width, "", false)];
        }
        let available = width - prompt_w;
        let marker = if self.focused { CURSOR_MARKER } else { "" };

        if self.value.is_empty() && !self.placeholder.is_empty() {
            let graphemes = utils::graphemes(&self.placeholder);
            let first = graphemes.first().copied().unwrap_or(" ");
            let rest: String = graphemes
                .iter()
                .skip(1)
                .copied()
                .collect::<Vec<&str>>()
                .concat();
            let mut line = format!(
                "{}{}{}{}",
                self.prompt,
                marker,
                render_fake_cursor(first),
                (self.placeholder_style)(&rest)
            );
            let vw = utils::visible_width(&line);
            if vw < width {
                line.push_str(&" ".repeat(width - vw));
            }
            self.rendered_start_column = 0;
            return vec![line];
        }

        let total_width = utils::visible_width(&self.value);
        let cursor_col = utils::visible_width(&self.value[..self.cursor]);

        if total_width < available {
            self.rendered_start_column = 0;
            let (before, cursor_g, after) = if self.cursor < self.value.len() {
                let end = utils::next_grapheme_boundary(&self.value, self.cursor);
                (
                    self.value[..self.cursor].to_string(),
                    self.value[self.cursor..end].to_string(),
                    self.value[end..].to_string(),
                )
            } else {
                (self.value.clone(), " ".to_string(), String::new())
            };
            let mut line = format!(
                "{}{}{}{}{}",
                self.prompt,
                before,
                marker,
                render_fake_cursor(&cursor_g),
                after
            );
            let vw = utils::visible_width(&line);
            if vw < width {
                line.push_str(&" ".repeat(width - vw));
            }
            return vec![line];
        }

        // Scroll horizontal.
        let at_end = cursor_col >= total_width;
        let window_w = if at_end {
            available.saturating_sub(1).max(1)
        } else {
            available
        };
        let half = window_w / 2;
        let start_col = if cursor_col < half {
            0
        } else if cursor_col + (window_w - half) >= total_width {
            total_width.saturating_sub(window_w)
        } else {
            cursor_col - half
        };
        // Alinha para cima até a próxima fronteira de grafema.
        let (start_byte, rendered_start) = column_to_byte(&self.value, start_col, true);
        self.rendered_start_column = rendered_start;
        let rel_cursor = cursor_col - rendered_start;
        let prefix = utils::slice_by_column(&self.value, rendered_start, rel_cursor, false);
        let (cursor_g, cursor_g_end_col) = if at_end {
            (" ".to_string(), cursor_col)
        } else {
            let end_byte = utils::next_grapheme_boundary(&self.value, self.cursor);
            (
                self.value[self.cursor..end_byte].to_string(),
                cursor_col + utils::grapheme_width(&self.value[self.cursor..end_byte]),
            )
        };
        let rest_len = window_w.saturating_sub(rel_cursor + (cursor_g_end_col - cursor_col));
        let rest = if at_end {
            String::new()
        } else {
            utils::slice_by_column(&self.value, cursor_g_end_col, rest_len, true)
        };
        let _ = start_byte;
        let mut line = format!(
            "{}{}{}{}{}",
            self.prompt,
            prefix,
            marker,
            render_fake_cursor(&cursor_g),
            rest
        );
        let vw = utils::visible_width(&line);
        if vw < width {
            line.push_str(&" ".repeat(width - vw));
        }
        vec![line]
    }

    fn handle_input(&mut self, data: &str, ctx: &InputContext) {
        let kb = &ctx.kb;

        // Bracketed paste
        if self.in_paste {
            if let Some(end) = data.find("\x1b[201~") {
                self.paste_buffer.push_str(&data[..end]);
                let content = std::mem::take(&mut self.paste_buffer);
                self.in_paste = false;
                self.handle_paste(&content);
                let rest = &data[end + "\x1b[201~".len()..];
                if !rest.is_empty() {
                    let rest = rest.to_string();
                    self.handle_input(&rest, ctx);
                }
            } else {
                self.paste_buffer.push_str(data);
            }
            return;
        }
        if let Some(start) = data.find("\x1b[200~") {
            let (before, after) = data.split_at(start);
            if !before.is_empty() {
                let before = before.to_string();
                self.handle_input(&before, ctx);
            }
            self.in_paste = true;
            let rest = after[PROBE_PASTE_START_LEN..].to_string();
            self.handle_input(&rest, ctx);
            return;
        }

        if kb.matches(data, "tui.select.cancel") {
            if let Some(cb) = &self.on_escape {
                cb();
            }
            return;
        }
        if kb.matches(data, "tui.editor.undo") {
            self.undo();
            return;
        }
        if kb.matches(data, "tui.input.submit") || data == "\n" {
            let value = self.value.clone();
            if let Some(cb) = &self.on_submit {
                cb(value);
            }
            return;
        }
        if kb.matches(data, "tui.editor.deleteToLineStart") {
            let start = self.line_start(self.cursor);
            let cursor = self.cursor;
            self.delete_range(start, cursor, Some(true));
            return;
        }
        if kb.matches(data, "tui.editor.deleteToLineEnd") {
            let end = self.line_end(self.cursor);
            let cursor = self.cursor;
            self.delete_range(cursor, end, Some(false));
            return;
        }
        if kb.matches(data, "tui.editor.deleteWordBackward") {
            let target = find_word_backward(&self.value, self.cursor, None);
            let cursor = self.cursor;
            self.delete_range(target, cursor, Some(true));
            return;
        }
        if kb.matches(data, "tui.editor.deleteWordForward") {
            let target = find_word_forward(&self.value, self.cursor, None);
            let cursor = self.cursor;
            self.delete_range(cursor, target, Some(false));
            return;
        }
        if kb.matches(data, "tui.editor.deleteCharBackward") {
            if self.cursor > 0 {
                let start = utils::prev_grapheme_boundary(&self.value, self.cursor);
                let cursor = self.cursor;
                self.delete_range(start, cursor, None);
            }
            return;
        }
        if kb.matches(data, "tui.editor.deleteCharForward") {
            if self.cursor < self.value.len() {
                let end = utils::next_grapheme_boundary(&self.value, self.cursor);
                let cursor = self.cursor;
                self.delete_range(cursor, end, None);
            }
            return;
        }
        if kb.matches(data, "tui.editor.yank") {
            self.yank(false);
            return;
        }
        if kb.matches(data, "tui.editor.yankPop") {
            self.yank(true);
            return;
        }
        if kb.matches(data, "tui.editor.cursorLeft") {
            self.cursor = utils::prev_grapheme_boundary(&self.value, self.cursor);
            self.mark_non_kill();
            return;
        }
        if kb.matches(data, "tui.editor.cursorRight") {
            self.cursor = utils::next_grapheme_boundary(&self.value, self.cursor);
            self.mark_non_kill();
            return;
        }
        if kb.matches(data, "tui.editor.cursorLineStart") {
            self.cursor = self.line_start(self.cursor);
            self.mark_non_kill();
            return;
        }
        if kb.matches(data, "tui.editor.cursorLineEnd") {
            self.cursor = self.line_end(self.cursor);
            self.mark_non_kill();
            return;
        }
        if kb.matches(data, "tui.editor.cursorWordLeft") {
            self.cursor = find_word_backward(&self.value, self.cursor, None);
            self.mark_non_kill();
            return;
        }
        if kb.matches(data, "tui.editor.cursorWordRight") {
            self.cursor = find_word_forward(&self.value, self.cursor, None);
            self.mark_non_kill();
            return;
        }

        // Kitty CSI-u printable primeiro; resto com controle é rejeitado.
        if let Some(text) = crate::pi_tui::keys::decode_printable_key(data) {
            self.insert_at_cursor(&text);
            return;
        }
        if data.chars().any(|c| {
            let cp = c as u32;
            cp < 0x20 || (0x7f..=0x9f).contains(&cp)
        }) {
            return;
        }
        self.insert_at_cursor(data);
    }

    fn handle_mouse(&mut self, event: &TuiMouseEvent) -> Option<TuiMouseEventResult> {
        if event.typ != TuiMouseEventType::Press
            || event.button != crate::pi_tui::tui::TuiMouseButton::Left
            || event.y != 0
        {
            return None;
        }
        let prompt_w = utils::visible_width(&self.prompt);
        let col = self.rendered_start_column + event.x.saturating_sub(prompt_w);
        let (byte, _) = column_to_byte(&self.value, col, false);
        self.cursor = byte;
        self.mark_non_kill();
        Some(TuiMouseEventResult {
            handled: true,
            render: Some(true),
            ..Default::default()
        })
    }

    fn invalidate(&mut self) {}

    fn is_focused(&self) -> bool {
        self.focused
    }

    fn set_focused(&mut self, focused: bool) {
        self.focused = focused;
    }
}

const PROBE_PASTE_START_LEN: usize = "\x1b[200~".len();

impl Input {
    fn line_start(&self, _pos: usize) -> usize {
        // Linha única neste componente.
        0
    }
    fn line_end(&self, pos: usize) -> usize {
        self.value.len().max(pos)
    }
}

/// Converte coluna visual → (byte, coluna efetiva). `align_up`: próxima
/// fronteira de grafema com coluna >= alvo; senão a fronteira anterior.
fn column_to_byte(s: &str, target_col: usize, align_up: bool) -> (usize, usize) {
    let mut col = 0usize;
    let mut last = (0usize, 0usize);
    for (byte_idx, g) in s.grapheme_indices(true) {
        if col >= target_col {
            return if align_up { (byte_idx, col) } else { last };
        }
        last = (byte_idx, col);
        col += utils::grapheme_width(g);
        if col > target_col {
            // Grafema cruza o alvo.
            if align_up {
                return (byte_idx + g.len(), col);
            }
            return last;
        }
    }
    (s.len(), col)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pi_tui::keybindings::KeybindingsManager;
    use crate::pi_tui::tui::InputContext;
    use std::cell::RefCell as StdRefCell;

    fn ctx() -> InputContext {
        InputContext {
            kb: Rc::new(KeybindingsManager::new()),
            request_render: Rc::new(|_| {}),
        }
    }

    #[test]
    fn typing_and_kills() {
        crate::pi_tui::keys::set_kitty_protocol_active(false);
        let mut input = Input::new(InputOptions::default());
        let c = ctx();
        input.handle_input("hello world", &c);
        assert_eq!(input.get_value(), "hello world");
        input.handle_input("\x17", &c); // ctrl+w
        assert_eq!(input.get_value(), "hello ");
        input.handle_input("\x19", &c); // ctrl+y cola "world"
        assert_eq!(input.get_value(), "hello world");
    }

    #[test]
    fn placeholder_render() {
        let mut input = Input::new(InputOptions {
            prompt: "> ".to_string(),
            placeholder: "type here".to_string(),
            placeholder_style: identity_fn(),
        });
        input.focused = true;
        let lines = input.render(12);
        assert!(utils::visible_width(&lines[0]) == 12, "{lines:?}");
        assert!(lines[0].contains("\x1b_pi:c\x07"));
    }

    #[test]
    fn submitted_value_via_callback() {
        crate::pi_tui::keys::set_kitty_protocol_active(false);
        let got: Rc<StdRefCell<Option<String>>> = Rc::new(StdRefCell::new(None));
        let cloned = got.clone();
        let mut input = Input::new(InputOptions::default());
        input.on_submit = Some(Rc::new(move |v| *cloned.borrow_mut() = Some(v)));
        let c = ctx();
        input.handle_input("abc", &c);
        input.handle_input("\r", &c);
        assert_eq!(got.borrow().as_deref(), Some("abc"));
    }
}
