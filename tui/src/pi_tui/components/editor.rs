//! Port de `components/editor.ts`: editor multilinha + popup de autocomplete.

use super::select_list::{SelectItem, SelectList, SelectListLayoutOptions};
use super::{identity_fn, ThemeFn};
use crate::pi_tui::autocomplete::{
    AutocompleteContext, AutocompleteItem, AutocompleteProvider, AutocompleteSuggestions,
};
use crate::pi_tui::kill_ring::{KillRing, PushOptions};
use crate::pi_tui::paste_burst::PasteBurst;
use crate::pi_tui::tui::{
    render_fake_cursor, Component, InputContext, RequestRenderFn, TuiMouseEvent,
    TuiMouseEventResult, TuiMouseEventType, CURSOR_MARKER,
};
use crate::pi_tui::undo_stack::UndoStack;
use crate::pi_tui::utils;
use crate::pi_tui::word_navigation::{
    find_word_backward, find_word_forward, WordNavigationOptions,
};
use serde_json::Value;
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;
use std::time::Instant;
use unicode_segmentation::UnicodeSegmentation;

pub type HistoryFilterFn = Rc<dyn Fn(&str) -> bool>;
pub type RecallFn = Rc<dyn Fn(&str, i32) -> Option<String>>;

#[derive(Clone)]
pub struct EditorTheme {
    pub border_color: ThemeFn,
    pub select_list: crate::pi_tui::components::select_list::SelectListTheme,
    pub placeholder_color: ThemeFn,
}

impl Default for EditorTheme {
    fn default() -> Self {
        Self {
            border_color: identity_fn(),
            select_list: Default::default(),
            placeholder_color: Rc::new(|t: &str| format!("\x1b[2m{}\x1b[22m", t)),
        }
    }
}

#[derive(Clone)]
pub struct EditorOptions {
    pub padding_x: usize,
    pub autocomplete_max_visible: usize,
    pub disable_paste_burst: bool,
    pub placeholder: String,
    pub borderless: bool,
    pub inline_slash_trigger: bool,
}

impl Default for EditorOptions {
    fn default() -> Self {
        Self {
            padding_x: 0,
            autocomplete_max_visible: 5,
            disable_paste_burst: false,
            placeholder: String::new(),
            borderless: false,
            inline_slash_trigger: false,
        }
    }
}

#[derive(Clone)]
struct EditorSnapshot {
    lines: Vec<String>,
    cursor_line: usize,
    cursor_col: usize,
    pastes: BTreeMap<u32, String>,
    paste_counter: u32,
}

#[derive(PartialEq, Clone, Copy)]
enum LastAction {
    None,
    TypeWord,
    Kill,
    Yank,
}

#[derive(PartialEq, Clone, Copy)]
enum JumpDir {
    Forward,
    Backward,
}

struct PendingRequest {
    fire_at: Instant,
    snapshot_lines: Vec<String>,
    snapshot_line: usize,
    snapshot_col: usize,
    force: bool,
    explicit_tab: bool,
}

struct AutocompleteState {
    list: SelectList,
    prefix: String,
}

#[derive(Debug, Clone)]
pub struct TextChunk {
    pub text: String,
    pub start_index: usize,
    pub end_index: usize,
}

/// Wrap de uma linha lógica (TS `wordWrapLine` exportado).
pub fn word_wrap_line(line: &str, width: usize) -> Vec<TextChunk> {
    if width == 0 {
        return vec![TextChunk {
            text: line.to_string(),
            start_index: 0,
            end_index: line.len(),
        }];
    }
    if line.is_empty() {
        return vec![TextChunk {
            text: String::new(),
            start_index: 0,
            end_index: 0,
        }];
    }
    let graphemes: Vec<(usize, &str)> = line.grapheme_indices(true).collect();
    let mut chunks: Vec<TextChunk> = Vec::new();
    let mut chunk_start_g = 0usize; // índice em graphemes
    let mut col = 0usize;
    // Última oportunidade de wrap: (índice do grafema após o espaço, col)
    let mut last_break: Option<(usize, usize)> = None;
    for gi in 0..graphemes.len() {
        let (byte_idx, g) = graphemes[gi];
        let gw = utils::grapheme_width(g);
        let is_space = g.chars().all(|c| c == ' ' || c == '\t');
        if is_space {
            if col >= width {
                // Espaço que estoura: fecha o chunk (trim) e começa o próximo.
                let sb = graphemes[chunk_start_g].0;
                let eb = byte_idx + g.len();
                let text = line[sb..eb].trim_end().to_string();
                chunks.push(TextChunk {
                    text,
                    start_index: sb,
                    end_index: eb,
                });
                chunk_start_g = gi + 1;
                col = 0;
                last_break = None;
                continue;
            }
            col += gw;
            let next_is_space = gi + 1 >= graphemes.len()
                || graphemes[gi + 1].1.chars().all(|c| c == ' ' || c == '\t');
            if !next_is_space {
                last_break = Some((gi + 1, col));
            }
            continue;
        }
        let prev_is_space = gi > 0 && graphemes[gi - 1].1.chars().all(|c| c == ' ' || c == '\t');
        let cjk_boundary = gi > 0 && {
            let prev_c = graphemes[gi - 1].1.chars().next().unwrap_or(' ');
            let cur_c = g.chars().next().unwrap_or(' ');
            utils::is_cjk_char(prev_c) || utils::is_cjk_char(cur_c)
        };
        if col + gw > width && col > 0 {
            if let Some((break_g, break_col)) = last_break {
                if break_g > chunk_start_g && break_g < gi {
                    let _ = break_col;
                    let start_byte = graphemes[chunk_start_g].0;
                    let end_byte = graphemes[break_g - 1].0 + graphemes[break_g - 1].1.len();
                    chunks.push(TextChunk {
                        text: line[start_byte..end_byte].trim_end().to_string(),
                        start_index: start_byte,
                        end_index: end_byte,
                    });
                    chunk_start_g = break_g;
                    col = 0;
                    for gg in &graphemes[chunk_start_g..gi] {
                        col += utils::grapheme_width(gg.1);
                    }
                    last_break = None;
                    // Reprocessa o grafema atual abaixo (col já inclui anteriores;
                    // adiciona o atual se ainda couber no novo chunk).
                    if col + gw > width && col > 0 {
                        // força quebra antes deste grafema
                        let sb = graphemes[chunk_start_g].0;
                        chunks.push(TextChunk {
                            text: line[sb..byte_idx].to_string(),
                            start_index: sb,
                            end_index: byte_idx,
                        });
                        chunk_start_g = gi;
                        col = 0;
                    }
                } else {
                    // Sem oportunidade útil: quebra forçada.
                    let sb = graphemes[chunk_start_g].0;
                    chunks.push(TextChunk {
                        text: line[sb..byte_idx].to_string(),
                        start_index: sb,
                        end_index: byte_idx,
                    });
                    chunk_start_g = gi;
                    col = 0;
                    last_break = None;
                }
            } else {
                let sb = graphemes[chunk_start_g].0;
                chunks.push(TextChunk {
                    text: line[sb..byte_idx].to_string(),
                    start_index: sb,
                    end_index: byte_idx,
                });
                chunk_start_g = gi;
                col = 0;
            }
        }
        col += gw;
        // Registra oportunidade: após espaço antes de não-espaço, ou fronteira CJK.
        let next_is_space =
            gi + 1 >= graphemes.len() || graphemes[gi + 1].1.chars().all(|c| c == ' ' || c == '\t');
        if is_space && !next_is_space {
            last_break = Some((gi + 1, col));
        } else if cjk_boundary && !is_space && !prev_is_space {
            last_break = Some((gi, col - gw));
        }
    }
    let start_byte = graphemes[chunk_start_g].0;
    chunks.push(TextChunk {
        text: line[start_byte..].to_string(),
        start_index: start_byte,
        end_index: line.len(),
    });
    chunks
}

struct VisualRow {
    line_idx: usize,
    chunk: TextChunk,
    is_last_in_line: bool,
}

pub struct Editor {
    theme: EditorTheme,
    padding_x: usize,
    autocomplete_max_visible: usize,
    disable_paste_burst: bool,
    placeholder: String,
    borderless: bool,
    inline_slash_trigger: bool,

    lines: Vec<String>,
    cursor_line: usize,
    cursor_col: usize,
    scroll_offset: usize,
    last_width: usize,

    history: Vec<String>,
    history_index: i64,
    history_draft: Option<EditorSnapshot>,
    host_draft: Option<Value>,
    history_filter: Option<HistoryFilterFn>,

    kill_ring: KillRing,
    undo_stack: UndoStack<EditorSnapshot>,
    last_action: LastAction,
    last_yank_range: Option<(usize, usize, usize, usize)>,

    preferred_visual_col: Option<usize>,
    jump_mode: Option<JumpDir>,

    pastes: BTreeMap<u32, String>,
    paste_counter: u32,
    in_paste: bool,
    paste_buffer: String,
    paste_burst: PasteBurst,

    provider: Option<Rc<RefCell<Box<dyn AutocompleteProvider>>>>,
    trigger_chars: Vec<char>,
    autocomplete: Option<AutocompleteState>,
    last_suggestions: Option<AutocompleteSuggestions>,
    pending_request: Option<PendingRequest>,

    pub focused: bool,
    pub border_color: Option<ThemeFn>,
    pub on_submit: Option<Rc<dyn Fn(String)>>,
    pub on_change: Option<Rc<dyn Fn(String)>>,
    pub on_recall: Option<RecallFn>,
    pub on_history_draft_save: Option<Rc<dyn Fn() -> Value>>,
    pub on_history_draft_restore: Option<Rc<dyn Fn(Value)>>,
    pub disable_submit: bool,

    rows_provider: Option<Rc<dyn Fn() -> usize>>,
    request_render: Option<RequestRenderFn>,

    last_visual_rows: Vec<VisualRow>,
    last_autocomplete_lines: usize,
    last_editor_lines: usize,
    last_content_row_offset: usize,
    last_padding_x_used: usize,
    last_content_width: usize,
}

impl Editor {
    pub fn new(theme: EditorTheme, options: EditorOptions) -> Self {
        Self {
            theme,
            padding_x: options.padding_x,
            autocomplete_max_visible: options.autocomplete_max_visible.clamp(3, 20),
            disable_paste_burst: options.disable_paste_burst,
            placeholder: options.placeholder,
            borderless: options.borderless,
            inline_slash_trigger: options.inline_slash_trigger,
            lines: vec![String::new()],
            cursor_line: 0,
            cursor_col: 0,
            scroll_offset: 0,
            last_width: 80,
            history: Vec::new(),
            history_index: -1,
            history_draft: None,
            host_draft: None,
            history_filter: None,
            kill_ring: KillRing::new(),
            undo_stack: UndoStack::new(),
            last_action: LastAction::None,
            last_yank_range: None,
            preferred_visual_col: None,
            jump_mode: None,
            pastes: BTreeMap::new(),
            paste_counter: 0,
            in_paste: false,
            paste_buffer: String::new(),
            paste_burst: PasteBurst::new(),
            provider: None,
            trigger_chars: vec!['@', '#'],
            autocomplete: None,
            last_suggestions: None,
            pending_request: None,
            focused: false,
            border_color: None,
            on_submit: None,
            on_change: None,
            on_recall: None,
            on_history_draft_save: None,
            on_history_draft_restore: None,
            disable_submit: false,
            rows_provider: None,
            request_render: None,
            last_visual_rows: Vec::new(),
            last_autocomplete_lines: 0,
            last_editor_lines: 0,
            last_content_row_offset: 0,
            last_padding_x_used: 0,
            last_content_width: 80,
        }
    }

    pub fn set_request_render(&mut self, f: RequestRenderFn) {
        self.request_render = Some(f);
    }

    pub fn set_rows_provider(&mut self, f: Rc<dyn Fn() -> usize>) {
        self.rows_provider = Some(f);
    }

    fn terminal_rows(&self) -> usize {
        self.rows_provider.as_ref().map(|f| f()).unwrap_or(24)
    }

    fn max_visible_lines(&self) -> usize {
        (((self.terminal_rows() as f64) * 0.3).floor() as usize).max(5)
    }

    pub fn get_padding_x(&self) -> usize {
        self.padding_x
    }

    pub fn set_padding_x(&mut self, padding_x: usize) {
        self.padding_x = padding_x;
        if let Some(f) = &self.request_render {
            f(false);
        }
    }

    pub fn get_autocomplete_max_visible(&self) -> usize {
        self.autocomplete_max_visible
    }

    pub fn set_autocomplete_max_visible(&mut self, v: usize) {
        self.autocomplete_max_visible = v.clamp(3, 20);
    }

    pub fn set_disable_paste_burst(&mut self, v: bool) {
        self.disable_paste_burst = v;
        if v {
            self.paste_burst.reset();
        }
    }

    pub fn set_autocomplete_provider(
        &mut self,
        provider: Option<Rc<RefCell<Box<dyn AutocompleteProvider>>>>,
    ) {
        let mut triggers = vec!['@', '#'];
        if let Some(p) = &provider {
            for c in p.borrow().trigger_characters() {
                if c != '/' && !triggers.contains(&c) {
                    triggers.push(c);
                }
            }
        }
        self.trigger_chars = triggers;
        self.provider = provider;
    }

    pub fn set_history_filter(&mut self, filter: Option<HistoryFilterFn>) {
        self.history_filter = filter;
    }

    pub fn add_to_history(&mut self, text: &str) {
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return;
        }
        if let Some(pos) = self.history.iter().position(|h| h == trimmed) {
            self.history.remove(pos);
        }
        self.history.insert(0, trimmed.to_string());
        while self.history.len() > 100 {
            self.history.pop();
        }
    }

    pub fn clear_history(&mut self) {
        self.history.clear();
        self.history_index = -1;
        self.history_draft = None;
        self.host_draft = None;
    }

    pub fn get_text(&self) -> String {
        self.lines.join("\n")
    }

    pub fn get_expanded_text(&self) -> String {
        self.lines
            .iter()
            .map(|line| expand_markers(line, &self.pastes))
            .collect::<Vec<_>>()
            .join("\n")
    }

    pub fn get_lines(&self) -> Vec<String> {
        self.lines.clone()
    }

    pub fn get_cursor(&self) -> (usize, usize) {
        (self.cursor_line, self.cursor_col)
    }

    pub fn set_text(&mut self, text: &str, preserve_paste_registry: bool) {
        let normalized = normalize_text(text);
        if normalized != self.get_text() {
            self.push_undo();
        }
        if !preserve_paste_registry {
            self.pastes.clear();
            self.paste_counter = 0;
        }
        self.exit_history();
        self.lines = normalized.split('\n').map(|s| s.to_string()).collect();
        if self.lines.is_empty() {
            self.lines.push(String::new());
        }
        self.cursor_line = self.lines.len() - 1;
        self.cursor_col = self.lines[self.cursor_line].len();
        self.scroll_offset = 0;
        self.last_action = LastAction::None;
        self.paste_burst.reset();
    }

    pub fn insert_text_at_cursor(&mut self, text: &str) {
        self.push_undo();
        self.exit_history();
        let normalized = normalize_text(text);
        self.insert_plain(&normalized);
        self.last_action = LastAction::None;
    }

    pub fn is_showing_autocomplete(&self) -> bool {
        self.autocomplete.is_some()
    }

    // -- estado interno -------------------------------------------------------

    fn snapshot(&self) -> EditorSnapshot {
        EditorSnapshot {
            lines: self.lines.clone(),
            cursor_line: self.cursor_line,
            cursor_col: self.cursor_col,
            pastes: self.pastes.clone(),
            paste_counter: self.paste_counter,
        }
    }

    fn push_undo(&mut self) {
        self.undo_stack.push(self.snapshot());
    }

    fn restore(&mut self, snap: EditorSnapshot) {
        self.lines = snap.lines;
        if self.lines.is_empty() {
            self.lines.push(String::new());
        }
        self.cursor_line = snap.cursor_line.min(self.lines.len() - 1);
        self.cursor_col = snap.cursor_col.min(self.lines[self.cursor_line].len());
        self.cursor_col = snap_cursor(&self.lines[self.cursor_line], self.cursor_col);
        self.pastes = snap.pastes;
        self.paste_counter = snap.paste_counter;
    }

    fn undo(&mut self) {
        if let Some(snap) = self.undo_stack.pop() {
            self.restore(snap);
            self.exit_history();
            self.last_action = LastAction::None;
            self.fire_on_change();
        }
    }

    fn fire_on_change(&self) {
        if let Some(cb) = &self.on_change {
            cb(self.get_text());
        }
    }

    fn exit_history(&mut self) {
        self.history_index = -1;
        self.history_draft = None;
        self.host_draft = None;
    }

    fn touch(&mut self) {
        self.last_action = LastAction::None;
        self.last_yank_range = None;
        self.preferred_visual_col = None;
    }

    fn current_line(&self) -> String {
        self.lines
            .get(self.cursor_line)
            .cloned()
            .unwrap_or_default()
    }

    fn insert_plain(&mut self, text: &str) {
        // Insere texto (possivelmente multilinha) sem snapshot próprio.
        let orig_line = self.cursor_line;
        let line = self.current_line();
        let before = line[..self.cursor_col.min(line.len())].to_string();
        let after = line[self.cursor_col.min(line.len())..].to_string();
        let parts: Vec<&str> = text.split('\n').collect();
        let mut new_lines: Vec<String> = Vec::new();
        if parts.len() == 1 {
            new_lines.push(format!("{}{}{}", before, parts[0], after));
            self.cursor_col = before.len() + parts[0].len();
        } else {
            new_lines.push(format!("{}{}", before, parts[0]));
            for p in &parts[1..parts.len() - 1] {
                new_lines.push(p.to_string());
            }
            let last = format!("{}{}", parts[parts.len() - 1], after);
            self.cursor_col = parts[parts.len() - 1].len();
            new_lines.push(last);
        }
        self.cursor_line = orig_line + parts.len() - 1;
        let tail: Vec<String> = self.lines.drain(orig_line + 1..).collect();
        self.lines.truncate(orig_line);
        self.lines.extend(new_lines);
        self.lines.extend(tail);
        if self.lines.is_empty() {
            self.lines.push(String::new());
            self.cursor_line = 0;
            self.cursor_col = 0;
        }
        self.cursor_line = self.cursor_line.min(self.lines.len() - 1);
        self.cursor_col = self.cursor_col.min(self.lines[self.cursor_line].len());
    }

    fn insert_character(&mut self, text: &str) {
        self.exit_history();
        let is_whitespace = text.chars().all(|c| c.is_whitespace()) && !text.is_empty();
        if is_whitespace {
            // Espaço empurra snapshot ANTES de inserir, mas continua a unidade
            // "type-word": um undo remove espaço + palavra seguinte (fish-style).
            self.push_undo();
        } else if self.last_action != LastAction::TypeWord {
            self.push_undo();
        }
        self.insert_plain(text);
        self.last_action = LastAction::TypeWord;
        self.preferred_visual_col = None;
        self.fire_on_change();
        if self.autocomplete.is_some() {
            self.update_autocomplete();
        } else {
            self.maybe_trigger_after_insert(text);
        }
    }

    fn delete_range_bytes(&mut self, line_idx: usize, start: usize, end: usize) {
        let line = self.lines[line_idx].clone();
        let mut new_line = String::with_capacity(line.len());
        new_line.push_str(&line[..start]);
        new_line.push_str(&line[end..]);
        self.lines[line_idx] = new_line;
    }

    fn kill_range(&mut self, line_idx: usize, start: usize, end: usize, prepend: bool) {
        if start >= end {
            return;
        }
        self.push_undo();
        self.exit_history();
        let removed = self.lines[line_idx][start..end].to_string();
        self.kill_ring.push(
            &removed,
            PushOptions {
                prepend,
                accumulate: self.last_action == LastAction::Kill,
            },
        );
        self.delete_range_bytes(line_idx, start, end);
        self.cursor_line = line_idx;
        self.cursor_col = start;
        self.last_action = LastAction::Kill;
        self.last_yank_range = None;
        self.preferred_visual_col = None;
        self.fire_on_change();
    }

    fn merge_line_with_previous(&mut self, line_idx: usize, kill: bool, prepend_kill: bool) {
        if line_idx == 0 {
            return;
        }
        self.push_undo();
        self.exit_history();
        if kill {
            self.kill_ring.push(
                "\n",
                PushOptions {
                    prepend: prepend_kill,
                    accumulate: self.last_action == LastAction::Kill,
                },
            );
        }
        let current = self.lines.remove(line_idx);
        let prev_len = self.lines[line_idx - 1].len();
        self.lines[line_idx - 1].push_str(&current);
        self.cursor_line = line_idx - 1;
        self.cursor_col = prev_len;
        self.last_action = if kill {
            LastAction::Kill
        } else {
            LastAction::None
        };
        if kill {
            self.last_yank_range = None;
        }
        self.fire_on_change();
        self.after_delete_autocomplete();
    }

    fn after_delete_autocomplete(&mut self) {
        if self.autocomplete.is_some() {
            self.update_autocomplete();
        } else if self.provider.is_some() {
            // Re-dispara se ainda estiver em contexto de trigger.
            let before = self.line_before_cursor();
            if self.in_trigger_context(&before) {
                self.request_autocomplete(false, false);
            }
        }
    }

    fn line_before_cursor(&self) -> String {
        let line = self.current_line();
        line[..self.cursor_col.min(line.len())].to_string()
    }

    fn in_slash_name_context(&self, before: &str) -> bool {
        let trimmed = before.trim_start();
        trimmed.starts_with('/') && !trimmed.contains(char::is_whitespace)
    }

    fn token_starts_with_trigger(&self, before: &str) -> bool {
        let token = token_of(before);
        let stripped = strip_wrappers(&token);
        self.trigger_chars.iter().any(|&c| stripped.starts_with(c))
    }

    fn in_trigger_context(&self, before: &str) -> bool {
        self.in_slash_name_context(before) || self.token_starts_with_trigger(before)
    }

    fn maybe_trigger_after_insert(&mut self, inserted: &str) {
        if self.provider.is_none() {
            return;
        }
        let mut chars = inserted.chars();
        let (Some(c), None) = (chars.next(), chars.next()) else {
            return;
        };
        let before = self.line_before_cursor();
        if c == '/' {
            let before_slash = &before[..before.len().saturating_sub(1)];
            if self.cursor_line == 0 && before_slash.trim().is_empty() {
                self.request_autocomplete(false, false);
                return;
            }
            if self.inline_slash_trigger {
                let prev_char = before_slash.chars().last();
                let at_line_start = before_slash.is_empty() || before_slash.trim().is_empty();
                if at_line_start || prev_char.is_some_and(|p| p == ' ' || p == '\t') {
                    self.request_autocomplete(false, false);
                    return;
                }
            }
            return;
        }
        if self.trigger_chars.contains(&c) && trigger_pattern_matches(&before, c) {
            self.request_autocomplete(false, false);
            return;
        }
        let is_symbol_char =
            c.is_ascii_alphanumeric() || ".:-_".contains(c) || utils::is_cjk_char(c);
        if is_symbol_char {
            let token = token_of(&before);
            let slash_token = token.starts_with('/');
            if self.in_slash_name_context(&before)
                || self.token_starts_with_trigger(&before)
                || (self.inline_slash_trigger && slash_token)
            {
                self.request_autocomplete(false, false);
            }
        }
    }

    // -- autocomplete -----------------------------------------------------------

    fn update_autocomplete(&mut self) {
        self.request_autocomplete(false, false);
    }

    fn request_autocomplete(&mut self, force: bool, explicit_tab: bool) {
        if self.provider.is_none() {
            return;
        }
        let provider = self.provider.clone().unwrap();
        let debounce_ms = provider.borrow().autocomplete_debounce_ms();
        let before = self.line_before_cursor();
        let needs_debounce = debounce_ms > 0
            && !force
            && !explicit_tab
            && !before.ends_with('@')
            && !before.ends_with("@\"");
        if needs_debounce {
            // Preview derivado do anterior, se houver.
            if let Some(prev) = self.last_suggestions.clone() {
                let preview_ctx = crate::pi_tui::autocomplete::AutocompletePreviewContext {
                    lines: self.lines.clone(),
                    cursor_line: self.cursor_line,
                    cursor_col: self.cursor_col,
                    previous: AutocompleteContext {
                        lines: self.lines.clone(),
                        cursor_line: self.cursor_line,
                        cursor_col: self.cursor_col,
                    },
                    previous_suggestions: prev,
                };
                if let Some(preview) = provider.borrow().get_autocomplete_preview(&preview_ctx) {
                    self.open_menu(preview);
                }
            }
            self.pending_request = Some(PendingRequest {
                fire_at: Instant::now() + std::time::Duration::from_millis(debounce_ms),
                snapshot_lines: self.lines.clone(),
                snapshot_line: self.cursor_line,
                snapshot_col: self.cursor_col,
                force,
                explicit_tab,
            });
            return;
        }
        self.apply_autocomplete_request(
            self.lines.clone(),
            self.cursor_line,
            self.cursor_col,
            force,
            explicit_tab,
        );
    }

    fn apply_autocomplete_request(
        &mut self,
        lines: Vec<String>,
        cursor_line: usize,
        cursor_col: usize,
        force: bool,
        explicit_tab: bool,
    ) {
        let Some(provider) = self.provider.clone() else {
            return;
        };
        // Descarta se o snapshot ficou obsoleto.
        if lines != self.lines || cursor_line != self.cursor_line || cursor_col != self.cursor_col {
            return;
        }
        let ctx = AutocompleteContext {
            lines: lines.clone(),
            cursor_line,
            cursor_col,
        };
        let result = provider.borrow_mut().get_suggestions(&ctx, force);
        let Some(suggestions) = result else {
            self.autocomplete = None;
            return;
        };
        if suggestions.items.is_empty() {
            self.autocomplete = None;
            self.last_suggestions = None;
            return;
        }
        if force && explicit_tab && suggestions.items.len() == 1 {
            let item = suggestions.items[0].clone();
            self.apply_completion_item(&item, &suggestions.prefix);
            return;
        }
        self.last_suggestions = Some(suggestions.clone());
        self.open_menu(suggestions);
    }

    fn open_menu(&mut self, suggestions: AutocompleteSuggestions) {
        let items: Vec<SelectItem> = suggestions
            .items
            .iter()
            .map(|it| SelectItem {
                value: it.value.clone(),
                label: it.label.clone(),
                description: it.description.clone(),
                data: it.data.clone(),
            })
            .collect();
        let layout = if suggestions.prefix.starts_with('/') {
            SelectListLayoutOptions {
                min_primary_column_width: Some(12),
                max_primary_column_width: Some(32),
                truncate_primary: None,
            }
        } else {
            SelectListLayoutOptions::default()
        };
        let mut list = SelectList::new(
            items,
            self.autocomplete_max_visible,
            self.theme.select_list.clone(),
            layout,
        );
        // Melhor match inicial.
        let cmp_prefix = suggestions
            .prefix
            .strip_prefix('/')
            .unwrap_or(&suggestions.prefix);
        let mut best: Option<usize> = None;
        for (i, item) in list.filtered_items().iter().enumerate() {
            if item.value == cmp_prefix {
                best = Some(i);
                break;
            }
            if best.is_none() && item.value.starts_with(cmp_prefix) {
                best = Some(i);
            }
        }
        if let Some(i) = best {
            list.set_selected_index(i);
        }
        self.autocomplete = Some(AutocompleteState {
            list,
            prefix: suggestions.prefix,
        });
    }

    fn selected_autocomplete_item(&self) -> Option<AutocompleteItem> {
        let state = self.autocomplete.as_ref()?;
        let sel = state.list.get_selected_item()?;
        Some(AutocompleteItem {
            value: sel.value,
            label: sel.label,
            description: sel.description,
            data: sel.data,
        })
    }

    fn apply_completion_item(&mut self, item: &AutocompleteItem, prefix: &str) {
        self.push_undo();
        self.exit_history();
        let Some(provider) = self.provider.clone() else {
            return;
        };
        let ctx = AutocompleteContext {
            lines: self.lines.clone(),
            cursor_line: self.cursor_line,
            cursor_col: self.cursor_col,
        };
        let (lines, cursor_line, cursor_col) =
            provider.borrow().apply_completion(&ctx, item, prefix);
        self.lines = if lines.is_empty() {
            vec![String::new()]
        } else {
            lines
        };
        self.cursor_line = cursor_line.min(self.lines.len() - 1);
        self.cursor_col = cursor_col.min(self.lines[self.cursor_line].len());
        self.cursor_col = snap_cursor(&self.lines[self.cursor_line], self.cursor_col);
        self.autocomplete = None;
        self.last_action = LastAction::None;
        self.fire_on_change();
    }

    fn cancel_autocomplete(&mut self) {
        self.autocomplete = None;
        self.pending_request = None;
    }

    // -- histórico ---------------------------------------------------------------

    fn navigate_history(&mut self, dir: i32) {
        self.cancel_autocomplete();
        if dir < 0 {
            // Anterior (mais antigo)
            let mut idx = if self.history_index < 0 {
                0
            } else {
                self.history_index + 1
            };
            loop {
                if idx as usize >= self.history.len() {
                    return;
                }
                let entry = self.history[idx as usize].clone();
                if self.history_filter.as_ref().is_none_or(|f| f(&entry)) {
                    if self.history_index < 0 {
                        self.history_draft = Some(self.snapshot());
                        self.host_draft = self.on_history_draft_save.as_ref().map(|cb| cb());
                    }
                    self.history_index = idx;
                    self.recall_entry(&entry, dir, true);
                    return;
                }
                idx += 1;
            }
        } else {
            if self.history_index < 0 {
                return;
            }
            if self.history_index == 0 {
                // Restaura o rascunho.
                let draft = self.history_draft.take();
                let host = self.host_draft.take();
                self.history_index = -1;
                if let Some(snap) = draft {
                    self.restore(snap);
                }
                if let (Some(cb), Some(state)) = (&self.on_history_draft_restore, host) {
                    cb(state);
                }
                self.fire_on_change();
                return;
            }
            let mut idx = self.history_index - 1;
            loop {
                let entry = self.history[idx as usize].clone();
                if self.history_filter.as_ref().is_none_or(|f| f(&entry)) {
                    self.history_index = idx;
                    self.recall_entry(&entry, dir, false);
                    return;
                }
                if idx == 0 {
                    return;
                }
                idx -= 1;
            }
        }
    }

    fn recall_entry(&mut self, entry: &str, dir: i32, to_start: bool) {
        let text = self
            .on_recall
            .as_ref()
            .and_then(|cb| cb(entry, dir))
            .unwrap_or_else(|| entry.to_string());
        let normalized = normalize_text(&text);
        self.lines = normalized.split('\n').map(|s| s.to_string()).collect();
        if self.lines.is_empty() {
            self.lines.push(String::new());
        }
        if to_start {
            self.cursor_line = 0;
            self.cursor_col = 0;
        } else {
            self.cursor_line = self.lines.len() - 1;
            self.cursor_col = self.lines[self.cursor_line].len();
        }
        self.scroll_offset = 0;
        self.fire_on_change();
    }

    // -- paste ---------------------------------------------------------------------

    fn handle_paste(&mut self, raw: &str) {
        let decoded = decode_csi_u_ctrl_letters(raw);
        let mut normalized = String::with_capacity(decoded.len());
        let mut prev_cr = false;
        for c in decoded.chars() {
            if c == '\r' {
                if !prev_cr {
                    normalized.push('\n');
                }
                prev_cr = true;
                continue;
            }
            prev_cr = false;
            if c == '\t' {
                normalized.push_str("    ");
            } else if (c as u32) < 32 && c != '\n' {
                continue;
            } else {
                normalized.push(c);
            }
        }
        // Espaço antes se começar com [/~.] e cursor após \w.
        let before_char = self.line_before_cursor().chars().last();
        let first = normalized.chars().next();
        if matches!(first, Some('/') | Some('~') | Some('.'))
            && before_char.is_some_and(|c| c.is_ascii_alphanumeric() || c == '_')
        {
            normalized.insert(0, ' ');
        }
        let line_count = normalized.matches('\n').count() + 1;
        let char_count = normalized.chars().count();
        self.push_undo();
        self.exit_history();
        if line_count > 10 || char_count > 1000 {
            self.paste_counter += 1;
            let id = self.paste_counter;
            let marker = if line_count > 10 {
                format!("[paste #{} {} lines]", id, line_count)
            } else {
                format!("[paste #{} {} chars]", id, char_count)
            };
            self.pastes.insert(id, normalized);
            self.insert_plain(&marker);
        } else {
            self.insert_plain(&normalized);
        }
        self.last_action = LastAction::None;
        self.fire_on_change();
        if self.autocomplete.is_some() {
            self.update_autocomplete();
        }
    }

    fn delete_paste_marker(&mut self, id: u32) {
        self.pastes.remove(&id);
        let mut renumbered: BTreeMap<u32, String> = BTreeMap::new();
        for (k, v) in self.pastes.iter() {
            let new_key = if *k > id { *k - 1 } else { *k };
            renumbered.insert(new_key, v.clone());
        }
        self.pastes = renumbered;
        self.paste_counter = self.paste_counter.saturating_sub(1);
    }

    // -- layout visual ---------------------------------------------------------------

    fn layout_rows(&self, layout_width: usize) -> Vec<VisualRow> {
        let mut rows = Vec::new();
        for (idx, line) in self.lines.iter().enumerate() {
            let chunks = word_wrap_line(line, layout_width.max(1));
            let n = chunks.len();
            for (ci, chunk) in chunks.into_iter().enumerate() {
                rows.push(VisualRow {
                    line_idx: idx,
                    chunk,
                    is_last_in_line: ci == n - 1,
                });
            }
        }
        rows
    }

    fn cursor_visual(&self, rows: &[VisualRow]) -> (usize, usize) {
        // Retorna (índice da linha visual, coluna visual na linha).
        for (ri, row) in rows.iter().enumerate() {
            if row.line_idx != self.cursor_line {
                continue;
            }
            let owns = if row.is_last_in_line {
                self.cursor_col >= row.chunk.start_index && self.cursor_col <= row.chunk.end_index
            } else {
                self.cursor_col >= row.chunk.start_index && self.cursor_col < row.chunk.end_index
            };
            if owns {
                let offset = self
                    .cursor_col
                    .saturating_sub(row.chunk.start_index)
                    .min(row.chunk.text.len());
                let col = utils::visible_width(&row.chunk.text[..offset]);
                return (ri, col);
            }
        }
        (rows.len().saturating_sub(1), 0)
    }

    fn set_cursor_from_visual(&mut self, rows: &[VisualRow], visual_row: usize, visual_col: usize) {
        let Some(row) = rows.get(visual_row) else {
            return;
        };
        let line_idx = row.line_idx;
        let chunk = &row.chunk;
        let mut col = 0usize;
        let mut byte = chunk.end_index;
        for (off, g) in chunk.text.grapheme_indices(true) {
            let gw = utils::grapheme_width(g);
            if col + gw > visual_col {
                byte = chunk.start_index + off;
                break;
            }
            col += gw;
            byte = chunk.start_index + off + g.len();
        }
        if visual_col >= col {
            byte = chunk.end_index;
        }
        self.cursor_line = line_idx;
        self.cursor_col = byte.min(self.lines[line_idx].len());
    }

    fn create_scroll_border(&self, label: &str, width: usize) -> String {
        let border = self.border_color_fn();
        let bordered = format!(" {} ", label);
        let bw = utils::visible_width(&bordered);
        if width >= bw + 2 {
            let total_fill = width - bw;
            let left = total_fill / 2;
            let right = total_fill - left;
            (border)(&format!(
                "{}{}{}",
                "─".repeat(left),
                bordered,
                "─".repeat(right)
            ))
        } else if width > 4 {
            let indicator = format!("───{} ", label);
            let iw = utils::visible_width(&indicator);
            if iw < width {
                let fill = width - iw;
                (border)(&format!("{}{}", indicator, "─".repeat(fill)))
            } else {
                let ellipsis_w = 3;
                let clipped =
                    utils::slice_by_column(&indicator, 0, width.saturating_sub(ellipsis_w), true);
                (border)(&format!("{}...", clipped))
            }
        } else {
            (border)(&"─".repeat(width))
        }
    }

    fn border_color_fn(&self) -> ThemeFn {
        self.border_color
            .clone()
            .unwrap_or_else(|| self.theme.border_color.clone())
    }
}

fn snap_cursor(line: &str, pos: usize) -> usize {
    utils::snap_grapheme_boundary_down(line, pos.min(line.len()))
}

fn normalize_text(text: &str) -> String {
    text.replace("\r\n", "\n")
        .replace('\r', "\n")
        .replace('\t', "    ")
}

fn expand_markers(line: &str, pastes: &BTreeMap<u32, String>) -> String {
    let mut out = String::new();
    let mut rest = line;
    loop {
        match find_marker_in(rest) {
            Some((start, end, id)) => {
                out.push_str(&rest[..start]);
                if let Some(content) = pastes.get(&id) {
                    out.push_str(content);
                } else {
                    out.push_str(&rest[start..end]);
                }
                rest = &rest[end..];
            }
            None => {
                out.push_str(rest);
                break;
            }
        }
    }
    out
}

fn find_marker_in(s: &str) -> Option<(usize, usize, u32)> {
    let mut search = 0usize;
    while let Some(rel) = s[search..].find("[paste #") {
        let start = search + rel;
        let after_hash = start + "[paste #".len();
        let mut num_end = after_hash;
        while num_end < s.len() && s.as_bytes()[num_end].is_ascii_digit() {
            num_end += 1;
        }
        if num_end == after_hash {
            search = start + 1;
            continue;
        }
        let id: u32 = s[after_hash..num_end].parse().ok()?;
        let tail = &s[num_end..];
        // " N lines]" ou " N chars]"
        let suffix_len = if let Some(stripped) = tail.strip_prefix(' ') {
            if let Some(end_rel) = stripped.find(" lines]") {
                1 + end_rel + " lines]".len()
            } else if let Some(end_rel) = stripped.find(" chars]") {
                1 + end_rel + " chars]".len()
            } else {
                search = start + 1;
                continue;
            }
        } else {
            search = start + 1;
            continue;
        };
        return Some((start, num_end + suffix_len, id));
    }
    None
}

fn find_markers(line: &str) -> Vec<(usize, usize, u32)> {
    let mut out = Vec::new();
    let mut rest_offset = 0usize;
    while let Some((s, e, id)) = find_marker_in(&line[rest_offset..]) {
        out.push((rest_offset + s, rest_offset + e, id));
        rest_offset += e;
    }
    out
}

fn decode_csi_u_ctrl_letters(raw: &str) -> String {
    // ESC[<cp>;5u com a-z/A-Z -> byte de controle.
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(idx) = rest.find("\x1b[") {
        out.push_str(&rest[..idx]);
        let after = &rest[idx + 2..];
        match after.find('u') {
            Some(end_rel) => {
                let body = &after[..end_rel];
                let decoded = parse_ctrl_csi_u(body);
                match decoded {
                    Some(ch) => {
                        out.push(ch);
                        rest = &after[end_rel + 1..];
                    }
                    None => {
                        out.push_str(&rest[idx..idx + 2]);
                        rest = after;
                    }
                }
            }
            None => {
                out.push_str(&rest[idx..]);
                rest = "";
                break;
            }
        }
    }
    out.push_str(rest);
    out
}

fn parse_ctrl_csi_u(body: &str) -> Option<char> {
    let (cp_part, mod_part) = body.split_once(';')?;
    if mod_part != "5" {
        return None;
    }
    let cp: u32 = cp_part.parse().ok()?;
    match cp {
        97..=122 => char::from_u32(cp - 96), // a-z -> 1..26
        65..=90 => char::from_u32(cp - 64),  // A-Z -> 1..26
        _ => None,
    }
}

fn token_of(before: &str) -> String {
    let start = before
        .rfind(char::is_whitespace)
        .map(|i| i + 1)
        .unwrap_or(0);
    before[start..].to_string()
}

fn strip_wrappers(token: &str) -> &str {
    token.trim_start_matches(['(', '[', '{', '<', '`'])
}

fn trigger_pattern_matches(before: &str, trigger: char) -> bool {
    let token = token_of(before);
    let stripped = strip_wrappers(&token);
    if trigger == '@' {
        // @"..." citado ou token começando com @.
        return stripped.starts_with('@');
    }
    stripped.starts_with(trigger)
}

impl Editor {
    fn word_nav_opts(&self) -> WordNavigationOptions<'_> {
        // O closure captura &self.pastes via referência estendida pelo chamador;
        // aqui construímos com um Fn que lê o mapa por referência ao snapshot
        // atual — para simplificar, marcadores são testados pelo formato.
        WordNavigationOptions {
            is_atomic_segment: Some(&|seg: &str| {
                find_marker_in(seg).is_some_and(|(s, e, _)| s == 0 && e == seg.len())
            }),
        }
    }

    fn prev_unit_boundary(&self, line: &str, pos: usize) -> usize {
        for (s, e, _) in find_markers(line) {
            if e == pos {
                return s;
            }
        }
        utils::prev_grapheme_boundary(line, pos)
    }

    fn next_unit_boundary(&self, line: &str, pos: usize) -> usize {
        for (s, _e, _) in find_markers(line) {
            if s == pos {
                return _e;
            }
        }
        utils::next_grapheme_boundary(line, pos)
    }

    fn marker_ending_at(&self, line: &str, pos: usize) -> Option<(usize, usize, u32)> {
        find_markers(line).into_iter().find(|(_, e, _)| *e == pos)
    }

    fn marker_starting_at(&self, line: &str, pos: usize) -> Option<(usize, usize, u32)> {
        find_markers(line).into_iter().find(|(s, _, _)| *s == pos)
    }

    fn submit_value(&mut self) {
        let expanded = self.get_expanded_text();
        let result = expanded.trim().to_string();
        self.lines = vec![String::new()];
        self.cursor_line = 0;
        self.cursor_col = 0;
        self.pastes.clear();
        self.paste_counter = 0;
        self.undo_stack.clear();
        self.exit_history();
        self.scroll_offset = 0;
        self.last_action = LastAction::None;
        self.cancel_autocomplete();
        if let Some(cb) = &self.on_change {
            cb(String::new());
        }
        if let Some(cb) = &self.on_submit {
            cb(result);
        }
    }

    fn should_submit_on_backslash_enter(
        &self,
        kb: &crate::pi_tui::keybindings::KeybindingsManager,
    ) -> bool {
        kb.get_keys("tui.input.submit")
            .iter()
            .any(|k| k == "shift+enter" || k == "shift+return")
    }

    fn handle_paste_accumulated(&mut self, data: &str, ctx: &InputContext) -> bool {
        // Retorna true se `data` foi consumido (total ou parcialmente) pelo paste.
        if self.in_paste {
            if let Some(end) = data.find("\x1b[201~") {
                self.paste_buffer.push_str(&data[..end]);
                let content = std::mem::take(&mut self.paste_buffer);
                self.in_paste = false;
                self.handle_paste(&content);
                let rest = data[end + "\x1b[201~".len()..].to_string();
                if !rest.is_empty() {
                    self.handle_input(&rest, ctx);
                }
            } else {
                self.paste_buffer.push_str(data);
            }
            return true;
        }
        if let Some(start) = data.find("\x1b[200~") {
            let (before, after) = data.split_at(start);
            if !before.is_empty() {
                let before = before.to_string();
                self.handle_input(&before, ctx);
            }
            self.in_paste = true;
            let rest = after["\x1b[200~".len()..].to_string();
            return self.handle_paste_accumulated(&rest, ctx);
        }
        false
    }
}

impl Component for Editor {
    fn render(&mut self, width: usize) -> Vec<String> {
        self.last_width = width;
        let pad_x = self.padding_x.min((width.saturating_sub(1)) / 2);
        self.last_padding_x_used = pad_x;
        let content_width = width.saturating_sub(2 * pad_x).max(1);
        self.last_content_width = content_width;
        let layout_width = if pad_x == 0 {
            content_width.saturating_sub(1).max(1)
        } else {
            content_width
        };

        let rows_all = self.layout_rows(layout_width);
        let (cursor_row, _cursor_col_v) = self.cursor_visual(&rows_all);
        let visible_count = self.max_visible_lines();
        if cursor_row < self.scroll_offset {
            self.scroll_offset = cursor_row;
        } else if cursor_row >= self.scroll_offset + visible_count {
            self.scroll_offset = cursor_row - visible_count + 1;
        }
        let max_offset = rows_all.len().saturating_sub(visible_count);
        if self.scroll_offset > max_offset {
            self.scroll_offset = max_offset;
        }
        let scrolled_up = self.scroll_offset; // linhas visuais acima da janela
        let total_rows = rows_all.len();
        let scrolled_down = total_rows.saturating_sub(self.scroll_offset + visible_count);

        let border_fn = self.border_color_fn();
        let mut lines: Vec<String> = Vec::new();
        let content_row_offset = if self.borderless { 0 } else { 1 };
        self.last_content_row_offset = content_row_offset;

        if !self.borderless {
            if scrolled_up > 0 {
                lines.push(self.create_scroll_border(&format!("↑ {} more", scrolled_up), width));
            } else {
                lines.push((border_fn)(&"─".repeat(width)));
            }
        }

        let visible_rows: Vec<&VisualRow> = rows_all
            .iter()
            .skip(self.scroll_offset)
            .take(visible_count)
            .collect();
        let is_empty_buffer = self.lines.len() == 1 && self.lines[0].is_empty();
        for (vi, row) in visible_rows.iter().enumerate() {
            let visual_idx = self.scroll_offset + vi;
            let is_cursor_row = visual_idx == cursor_row;
            let mut content: String = row.chunk.text.clone();
            if is_cursor_row {
                content = self.render_cursor_into(&content, row, is_empty_buffer, content_width);
            } else {
                let vw = utils::visible_width(&content);
                if vw < content_width {
                    content.push_str(&" ".repeat(content_width - vw));
                }
            }
            lines.push(format!(
                "{}{}{}",
                " ".repeat(pad_x),
                content,
                " ".repeat(pad_x)
            ));
        }

        if !self.borderless {
            if scrolled_down > 0 {
                lines.push(self.create_scroll_border(&format!("↓ {} more", scrolled_down), width));
            } else {
                lines.push((border_fn)(&"─".repeat(width)));
            }
        }

        // Autocomplete abaixo do editor.
        self.last_autocomplete_lines = 0;
        if let Some(state) = &mut self.autocomplete {
            let mut list_lines = state.list.render(content_width);
            self.last_autocomplete_lines = list_lines.len();
            for l in &mut list_lines {
                let w = utils::visible_width(l);
                let padded = format!("{}{}", " ".repeat(pad_x), l);
                let _ = w;
                let vw = utils::visible_width(&padded);
                *l = if vw < width {
                    format!("{}{}", padded, " ".repeat(width - vw))
                } else {
                    padded
                };
            }
            lines.extend(list_lines);
        }

        self.last_visual_rows = rows_all;
        self.last_editor_lines = lines.len();
        lines
    }

    fn handle_input(&mut self, data: &str, ctx: &InputContext) {
        let kb = ctx.kb.clone();

        // 1) Jump mode pendente.
        if self.jump_mode.is_some() {
            if kb.matches(data, "tui.editor.jumpForward")
                && self.jump_mode == Some(JumpDir::Forward)
                || kb.matches(data, "tui.editor.jumpBackward")
                    && self.jump_mode == Some(JumpDir::Backward)
            {
                self.jump_mode = None;
                return;
            }
            let printable = crate::pi_tui::keys::decode_printable_key(data).or_else(|| {
                let mut cs = data.chars();
                match (cs.next(), cs.next()) {
                    (Some(c), None) if (c as u32) >= 32 && c != '\u{7f}' => Some(c.to_string()),
                    _ => None,
                }
            });
            let dir = self.jump_mode.take();
            if let Some(text) = printable {
                self.perform_jump(&text, dir == Some(JumpDir::Forward));
                return;
            }
            // Controle cancela e cai para o fluxo normal.
            self.jump_mode = None;
        }

        // 2) Bracketed paste.
        if self.handle_paste_accumulated(data, ctx) {
            return;
        }

        // 3) Copy (ctrl+c) passa para o pai.
        if kb.matches(data, "tui.input.copy") {
            return;
        }

        // 4) Undo.
        if kb.matches(data, "tui.editor.undo") {
            self.undo();
            return;
        }

        // 5) Autocomplete aberto.
        if self.autocomplete.is_some() {
            if kb.matches(data, "tui.select.cancel") {
                self.cancel_autocomplete();
                return;
            }
            if kb.matches(data, "tui.select.up")
                || kb.matches(data, "tui.select.down")
                || kb.matches(data, "tui.select.pageUp")
                || kb.matches(data, "tui.select.pageDown")
            {
                if let Some(state) = &mut self.autocomplete {
                    state.list.handle_input(data, ctx);
                }
                return;
            }
            if kb.matches(data, "tui.input.tab") {
                if let Some(item) = self.selected_autocomplete_item() {
                    let prefix = self
                        .autocomplete
                        .as_ref()
                        .map(|s| s.prefix.clone())
                        .unwrap_or_default();
                    self.apply_completion_item(&item, &prefix);
                }
                return;
            }
            if kb.matches(data, "tui.input.submit") {
                if let Some(item) = self.selected_autocomplete_item() {
                    let prefix = self
                        .autocomplete
                        .as_ref()
                        .map(|s| s.prefix.clone())
                        .unwrap_or_default();
                    let inline_skill = item
                        .data
                        .get("inlineSkill")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false);
                    let before = self.line_before_cursor();
                    let slash_context =
                        prefix.starts_with('/') && self.in_slash_name_context(&before);
                    self.apply_completion_item(&item, &prefix);
                    if slash_context && !inline_skill && !self.disable_submit {
                        self.submit_value();
                    }
                }
                return;
            }
        }

        // 6) Tab sem menu.
        if kb.matches(data, "tui.input.tab") {
            self.handle_tab_completion();
            return;
        }

        // 7) Deletes.
        if kb.matches(data, "tui.editor.deleteToLineEnd") {
            let line = self.current_line();
            if self.cursor_col < line.len() {
                let end = line.len();
                let cur = self.cursor_col;
                self.kill_range(self.cursor_line, cur, end, false);
            } else if self.cursor_line + 1 < self.lines.len() {
                self.merge_line_with_previous(self.cursor_line + 1, true, false);
            }
            return;
        }
        if kb.matches(data, "tui.editor.deleteToLineStart") {
            let cur = self.cursor_col;
            if cur > 0 {
                self.kill_range(self.cursor_line, 0, cur, true);
            } else if self.cursor_line > 0 {
                self.merge_line_with_previous(self.cursor_line, true, true);
            }
            return;
        }
        if kb.matches(data, "tui.editor.deleteWordBackward") {
            if self.cursor_col == 0 {
                if self.cursor_line > 0 {
                    self.merge_line_with_previous(self.cursor_line, true, true);
                }
            } else {
                let line = self.current_line();
                let opts = self.word_nav_opts();
                let target = find_word_backward(&line, self.cursor_col, Some(&opts));
                let cur = self.cursor_col;
                self.kill_range(self.cursor_line, target, cur, true);
            }
            self.after_delete_autocomplete();
            return;
        }
        if kb.matches(data, "tui.editor.deleteWordForward") {
            let line = self.current_line();
            if self.cursor_col >= line.len() {
                if self.cursor_line + 1 < self.lines.len() {
                    self.merge_line_with_previous(self.cursor_line + 1, true, false);
                }
            } else {
                let opts = self.word_nav_opts();
                let target = find_word_forward(&line, self.cursor_col, Some(&opts));
                let cur = self.cursor_col;
                self.kill_range(self.cursor_line, cur, target, false);
            }
            self.after_delete_autocomplete();
            return;
        }
        if kb.matches(data, "tui.editor.deleteCharBackward")
            || crate::pi_tui::keys::matches_key(data, "shift+backspace")
        {
            self.backspace(false);
            return;
        }
        if kb.matches(data, "tui.editor.deleteCharForward")
            || crate::pi_tui::keys::matches_key(data, "shift+delete")
        {
            self.delete_forward();
            return;
        }

        // 8) Yank / yank-pop.
        if kb.matches(data, "tui.editor.yank") {
            self.yank(false);
            return;
        }
        if kb.matches(data, "tui.editor.yankPop") {
            self.yank(true);
            return;
        }

        // 9) Histórico (keys dedicadas, default nenhuma).
        if kb.matches(data, "tui.editor.historyPrevious") {
            self.navigate_history(-1);
            return;
        }
        if kb.matches(data, "tui.editor.historyNext") {
            self.navigate_history(1);
            return;
        }

        // 10) Início/fim e palavra.
        if kb.matches(data, "tui.editor.cursorLineStart") {
            self.cursor_col = 0;
            self.touch();
            return;
        }
        if kb.matches(data, "tui.editor.cursorLineEnd") {
            self.cursor_col = self.current_line().len();
            self.touch();
            return;
        }
        if kb.matches(data, "tui.editor.cursorWordLeft") {
            let line = self.current_line();
            let opts = self.word_nav_opts();
            self.cursor_col = find_word_backward(&line, self.cursor_col, Some(&opts));
            self.touch();
            return;
        }
        if kb.matches(data, "tui.editor.cursorWordRight") {
            let line = self.current_line();
            let opts = self.word_nav_opts();
            self.cursor_col = find_word_forward(&line, self.cursor_col, Some(&opts));
            self.touch();
            return;
        }

        // 11) Newline.
        let is_newline_key = kb.matches(data, "tui.input.newLine")
            || data == "\x1b\r"
            || data == "\x1b[13;2~"
            || (data.len() > 1 && data.contains("\x1b\r"))
            || (data.len() > 1 && data.contains('\n'))
            || data == "\n";
        if is_newline_key {
            // Caso especial \: enter com shouldSubmitOnBackslashEnter.
            let plain_enter = kb.matches(data, "tui.input.submit");
            if plain_enter
                && self.should_submit_on_backslash_enter(&kb)
                && self.char_before_cursor() == Some('\\')
            {
                self.backspace(false);
                if !self.disable_submit {
                    self.submit_value();
                }
                return;
            }
            self.insert_newline();
            return;
        }

        // 12) Submit.
        if kb.matches(data, "tui.input.submit") {
            if self.disable_submit {
                return;
            }
            let now = Instant::now();
            if self.char_before_cursor() == Some('\\')
                && !self.should_submit_on_backslash_enter(&kb)
            {
                // workaround shift+enter -> \: apaga e insere newline
                self.backspace(false);
                self.insert_newline();
                return;
            }
            if !self.disable_paste_burst
                && self
                    .paste_burst
                    .should_insert_newline_instead_of_submit(now)
            {
                self.paste_burst.extend_window(now);
                self.insert_newline();
                return;
            }
            self.submit_value();
            return;
        }

        // 13) Cursor up/down/left/right/página.
        if kb.matches(data, "tui.editor.cursorUp") {
            self.cursor_up();
            return;
        }
        if kb.matches(data, "tui.editor.cursorDown") {
            self.cursor_down();
            return;
        }
        if kb.matches(data, "tui.editor.cursorLeft") {
            self.cursor_left();
            return;
        }
        if kb.matches(data, "tui.editor.cursorRight") {
            self.cursor_right();
            return;
        }
        if kb.matches(data, "tui.editor.pageUp") {
            self.page_move(-1);
            return;
        }
        if kb.matches(data, "tui.editor.pageDown") {
            self.page_move(1);
            return;
        }

        // 14) Jump triggers.
        if kb.matches(data, "tui.editor.jumpForward") {
            self.jump_mode = Some(JumpDir::Forward);
            return;
        }
        if kb.matches(data, "tui.editor.jumpBackward") {
            self.jump_mode = Some(JumpDir::Backward);
            return;
        }

        // 15) shift+space / printable.
        if crate::pi_tui::keys::matches_key(data, "shift+space") {
            self.insert_character(" ");
            return;
        }
        if let Some(text) = crate::pi_tui::keys::decode_printable_key(data) {
            if !self.disable_paste_burst {
                self.paste_burst.on_plain_char(Instant::now());
            }
            self.insert_character(&text);
            return;
        }
        let mut chars = data.chars();
        if let (Some(c), None) = (chars.next(), chars.next()) {
            if (c as u32) >= 32 && c != '\u{7f}' {
                if !self.disable_paste_burst {
                    self.paste_burst.on_plain_char(Instant::now());
                }
                let s = c.to_string();
                self.insert_character(&s);
            }
        }
    }

    fn handle_mouse(&mut self, event: &TuiMouseEvent) -> Option<TuiMouseEventResult> {
        // Região do autocomplete.
        if self.autocomplete.is_some()
            && event.y
                >= self
                    .last_editor_lines
                    .saturating_sub(self.autocomplete_lines_count())
        {
            let mut local = event.clone();
            local.y -= self.last_editor_lines - self.autocomplete_lines_count();
            if let Some(state) = &mut self.autocomplete {
                let mut result = state.list.handle_mouse(&local)?;
                result.focus = true;
                return Some(result);
            }
            return None;
        }
        if event.typ != TuiMouseEventType::Click
            || event.button != crate::pi_tui::tui::TuiMouseButton::Left
        {
            return None;
        }
        let content_row = event.y.checked_sub(self.last_content_row_offset)?;
        let row = self
            .last_visual_rows
            .get(self.scroll_offset + content_row)?;
        let line_idx = row.line_idx;
        let chunk = &row.chunk;
        let col = event.x.saturating_sub(self.last_padding_x_used);
        let mut acc = 0usize;
        let mut byte = chunk.end_index;
        for (off, g) in chunk.text.grapheme_indices(true) {
            let gw = utils::grapheme_width(g);
            if acc + gw > col {
                byte = chunk.start_index + off;
                break;
            }
            acc += gw;
            byte = chunk.start_index + off + g.len();
        }
        if col >= acc {
            if row.is_last_in_line {
                byte = chunk.end_index;
            } else {
                // Snap para o início do último grafema do chunk.
                let line = self.lines[line_idx].clone();
                byte = self.prev_unit_boundary(&line, chunk.end_index);
            }
        }
        self.exit_history();
        self.cursor_line = line_idx;
        self.cursor_col = byte.min(self.lines[line_idx].len());
        self.touch();
        Some(TuiMouseEventResult {
            handled: true,
            focus: false,
            render: Some(true),
            ..Default::default()
        })
    }

    fn invalidate(&mut self) {}

    fn tick(&mut self, now: Instant, _ctx: &InputContext) -> bool {
        if let Some(pending) = &self.pending_request {
            if now >= pending.fire_at {
                let pending = self.pending_request.take().unwrap();
                self.apply_autocomplete_request(
                    pending.snapshot_lines,
                    pending.snapshot_line,
                    pending.snapshot_col,
                    pending.force,
                    pending.explicit_tab,
                );
                return true;
            }
        }
        false
    }

    fn is_focused(&self) -> bool {
        self.focused
    }

    fn set_focused(&mut self, focused: bool) {
        self.focused = focused;
    }

    fn captures_viewport_input(&self) -> bool {
        self.autocomplete.is_some()
    }

    fn intrinsic_height(&mut self, width: usize) -> usize {
        self.render(width).len()
    }
}

impl Editor {
    fn autocomplete_lines_count(&self) -> usize {
        self.last_autocomplete_lines
    }

    fn render_cursor_into(
        &mut self,
        content: &str,
        row: &VisualRow,
        is_empty_buffer: bool,
        content_width: usize,
    ) -> String {
        let marker = if self.focused { CURSOR_MARKER } else { "" };
        let line_idx = row.line_idx;
        let line_text = self.lines[line_idx].clone();
        let _ = &line_text;
        let offset = self
            .cursor_col
            .saturating_sub(row.chunk.start_index)
            .min(content.len());
        let (before, cursor_g, after) =
            if self.cursor_col < row.chunk.end_index || row.chunk.text.is_empty() {
                if self.cursor_col >= self.lines[line_idx].len() && row.is_last_in_line {
                    (content.to_string(), " ".to_string(), String::new())
                } else {
                    let end = utils::next_grapheme_boundary(content, offset.min(content.len()));
                    (
                        content[..offset.min(content.len())].to_string(),
                        if offset < content.len() {
                            content[offset..end].to_string()
                        } else {
                            " ".to_string()
                        },
                        if offset < content.len() {
                            content[end..].to_string()
                        } else {
                            String::new()
                        },
                    )
                }
            } else {
                (content.to_string(), " ".to_string(), String::new())
            };
        let mut result = format!(
            "{}{}{}{}",
            before,
            marker,
            render_fake_cursor(&cursor_g),
            after
        );
        if is_empty_buffer {
            let ph = utils::truncate_to_width(
                &self.placeholder,
                content_width.saturating_sub(2),
                "",
                false,
            );
            let styled = (self.theme.placeholder_color)(&format!(" {}", ph));
            result.push_str(&styled);
        }
        // Padding até content_width (a menos que o fake cursor tenha estourado).
        let vw = utils::visible_width(&result);
        if vw < content_width {
            result.push_str(&" ".repeat(content_width - vw));
        }
        result
    }

    fn char_before_cursor(&self) -> Option<char> {
        let line = self.current_line();
        line[..self.cursor_col].chars().last()
    }

    fn insert_newline(&mut self) {
        self.push_undo();
        self.exit_history();
        self.insert_plain("\n");
        self.last_action = LastAction::None;
        self.preferred_visual_col = None;
        self.fire_on_change();
        if self.autocomplete.is_some() {
            self.cancel_autocomplete();
        }
    }

    fn backspace(&mut self, _from_submit: bool) {
        if self.cursor_col == 0 {
            if self.cursor_line > 0 {
                self.merge_line_with_previous(self.cursor_line, false, false);
            }
            return;
        }
        self.push_undo();
        self.exit_history();
        let line = self.current_line();
        if let Some((s, e, id)) = self.marker_ending_at(&line, self.cursor_col) {
            self.delete_range_bytes(self.cursor_line, s, e);
            self.cursor_col = s;
            self.delete_paste_marker(id);
        } else {
            let start = utils::prev_grapheme_boundary(&line, self.cursor_col);
            let cur = self.cursor_col;
            self.delete_range_bytes(self.cursor_line, start, cur);
            self.cursor_col = start;
        }
        self.last_action = LastAction::None;
        self.preferred_visual_col = None;
        self.fire_on_change();
        self.after_delete_autocomplete();
    }

    fn delete_forward(&mut self) {
        let line = self.current_line();
        if self.cursor_col >= line.len() {
            if self.cursor_line + 1 < self.lines.len() {
                self.push_undo();
                self.exit_history();
                let next = self.lines.remove(self.cursor_line + 1);
                self.lines[self.cursor_line].push_str(&next);
                self.last_action = LastAction::None;
                self.fire_on_change();
                self.after_delete_autocomplete();
            }
            return;
        }
        self.push_undo();
        self.exit_history();
        if let Some((s, e, id)) = self.marker_starting_at(&line, self.cursor_col) {
            self.delete_range_bytes(self.cursor_line, s, e);
            self.delete_paste_marker(id);
        } else {
            let end = utils::next_grapheme_boundary(&line, self.cursor_col);
            self.delete_range_bytes(self.cursor_line, self.cursor_col, end);
        }
        self.last_action = LastAction::None;
        self.fire_on_change();
        self.after_delete_autocomplete();
    }

    fn yank(&mut self, pop: bool) {
        if pop {
            if self.last_action != LastAction::Yank || self.kill_ring.len() <= 1 {
                return;
            }
            let Some((sl, sc, el, ec)) = self.last_yank_range else {
                return;
            };
            self.push_undo();
            self.exit_history();
            if sl < self.lines.len() && el < self.lines.len() {
                if sl == el {
                    let line_len = self.lines[sl].len();
                    let (s2, e2) = (sc.min(line_len), ec.min(line_len));
                    if s2 < e2 {
                        self.delete_range_bytes(sl, s2, e2);
                    }
                    self.cursor_line = sl;
                    self.cursor_col = s2;
                } else {
                    let first = self.lines[sl][..sc.min(self.lines[sl].len())].to_string();
                    let last = self.lines[el][ec.min(self.lines[el].len())..].to_string();
                    let joined = format!("{}{}", first, last);
                    self.lines.splice(sl..=el, std::iter::once(joined));
                    self.cursor_line = sl;
                    self.cursor_col = sc;
                }
            }
            self.kill_ring.rotate();
        }
        let Some(text) = self.kill_ring.peek().map(|s| s.to_string()) else {
            return;
        };
        if !pop {
            self.push_undo();
            self.exit_history();
        }
        let start_line = self.cursor_line;
        let start_col = self.cursor_col;
        self.insert_plain(&text);
        self.last_yank_range = Some((start_line, start_col, self.cursor_line, self.cursor_col));
        self.last_action = LastAction::Yank;
        self.fire_on_change();
    }

    fn cursor_left(&mut self) {
        let line = self.current_line();
        if self.cursor_col > 0 {
            self.cursor_col = self.prev_unit_boundary(&line, self.cursor_col);
        } else if self.cursor_line > 0 {
            self.cursor_line -= 1;
            self.cursor_col = self.lines[self.cursor_line].len();
        }
        self.touch();
    }

    fn cursor_right(&mut self) {
        let line = self.current_line();
        if self.cursor_col < line.len() {
            self.cursor_col = self.next_unit_boundary(&line, self.cursor_col);
        } else if self.cursor_line + 1 < self.lines.len() {
            self.cursor_line += 1;
            self.cursor_col = 0;
        }
        self.touch();
    }

    fn layout_width_now(&self) -> usize {
        let w = self.last_width.max(1);
        let pad_x = self.padding_x.min((w.saturating_sub(1)) / 2);
        let content_width = w.saturating_sub(2 * pad_x).max(1);
        if pad_x == 0 {
            content_width.saturating_sub(1).max(1)
        } else {
            content_width
        }
    }

    fn cursor_up(&mut self) {
        if self.cursor_line == 0 && self.cursor_col == 0 {
            self.navigate_history(-1);
            return;
        }
        let rows = self.layout_rows(self.layout_width_now());
        let (row_idx, col) = self.cursor_visual(&rows);
        let target_col = self.preferred_visual_col.unwrap_or(col);
        let current_line_first_row = rows
            .iter()
            .position(|r| r.line_idx == self.cursor_line)
            .unwrap_or(0);
        if row_idx == current_line_first_row {
            self.cursor_col = 0;
            self.preferred_visual_col = Some(target_col);
            self.touch_preserve_pref();
            return;
        }
        self.preferred_visual_col = Some(target_col);
        self.set_cursor_from_visual(&rows, row_idx - 1, target_col);
        self.last_action = LastAction::None;
    }

    fn cursor_down(&mut self) {
        let rows = self.layout_rows(self.layout_width_now());
        let (row_idx, col) = self.cursor_visual(&rows);
        let target_col = self.preferred_visual_col.unwrap_or(col);
        let last_row_of_line = rows
            .iter()
            .rposition(|r| r.line_idx == self.cursor_line)
            .unwrap_or(0);
        let is_last_visual = row_idx == rows.len().saturating_sub(1);
        if self.history_index >= 0 && row_idx == last_row_of_line {
            self.navigate_history(1);
            return;
        }
        if is_last_visual {
            self.cursor_col = self.current_line().len();
            self.preferred_visual_col = Some(target_col);
            self.last_action = LastAction::None;
            return;
        }
        self.preferred_visual_col = Some(target_col);
        self.set_cursor_from_visual(&rows, row_idx + 1, target_col);
        self.last_action = LastAction::None;
    }

    fn page_move(&mut self, dir: i32) {
        let rows = self.layout_rows(self.layout_width_now());
        let (row_idx, col) = self.cursor_visual(&rows);
        let target_col = self.preferred_visual_col.unwrap_or(col);
        let amount = self.max_visible_lines() as i64;
        let target = (row_idx as i64 + amount * dir as i64)
            .clamp(0, rows.len().saturating_sub(1) as i64) as usize;
        self.preferred_visual_col = Some(target_col);
        if !rows.is_empty() {
            self.set_cursor_from_visual(&rows, target, target_col);
        }
        self.last_action = LastAction::None;
    }

    fn touch_preserve_pref(&mut self) {
        self.last_action = LastAction::None;
        self.last_yank_range = None;
    }

    fn handle_tab_completion(&mut self) {
        if self.provider.is_none() {
            return;
        }
        let before = self.line_before_cursor();
        if self.in_slash_name_context(&before) {
            self.request_autocomplete(false, true);
            return;
        }
        let ctx = AutocompleteContext {
            lines: self.lines.clone(),
            cursor_line: self.cursor_line,
            cursor_col: self.cursor_col,
        };
        let should = self
            .provider
            .clone()
            .is_some_and(|p| p.borrow().should_trigger_file_completion(&ctx));
        if should {
            self.request_autocomplete(true, true);
        }
    }

    fn perform_jump(&mut self, text: &str, forward: bool) {
        let flat = self.lines.join("\n");
        let cursor_offset: usize = self.lines[..self.cursor_line]
            .iter()
            .map(|l| l.len() + 1)
            .sum::<usize>()
            + self.cursor_col;
        let ch_len = text.len();
        let target = if forward {
            flat[cursor_offset + ch_len..]
                .find(text)
                .map(|i| cursor_offset + ch_len + i)
        } else {
            flat[..cursor_offset].rfind(text)
        };
        if let Some(off) = target {
            // Converte offset plano -> (linha, col)
            let mut remaining = off;
            let mut line_idx = 0usize;
            while line_idx + 1 < self.lines.len() && remaining > self.lines[line_idx].len() {
                remaining -= self.lines[line_idx].len() + 1;
                line_idx += 1;
            }
            self.cursor_line = line_idx;
            self.cursor_col = snap_cursor(
                &self.lines[line_idx],
                remaining.min(self.lines[line_idx].len()),
            );
            self.touch();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pi_tui::keybindings::KeybindingsManager;
    use std::cell::RefCell as StdRefCell;

    fn test_editor() -> Editor {
        crate::pi_tui::keys::set_kitty_protocol_active(false);
        Editor::new(
            EditorTheme::default(),
            EditorOptions {
                borderless: true,
                ..Default::default()
            },
        )
    }

    fn ctx() -> InputContext {
        InputContext {
            kb: Rc::new(KeybindingsManager::new()),
            request_render: Rc::new(|_| {}),
        }
    }

    #[test]
    fn typing_submit_and_history() {
        let mut ed = test_editor();
        let submitted: Rc<StdRefCell<Option<String>>> = Rc::new(StdRefCell::new(None));
        let cloned = submitted.clone();
        ed.on_submit = Some(Rc::new(move |t| *cloned.borrow_mut() = Some(t)));
        let c = ctx();
        for ch in "hello".chars() {
            ed.handle_input(&ch.to_string(), &c);
        }
        assert_eq!(ed.get_text(), "hello");
        ed.handle_input("\r", &c);
        assert_eq!(submitted.borrow().as_deref(), Some("hello"));
        assert_eq!(ed.get_text(), "");
    }

    fn type_text(ed: &mut Editor, c: &InputContext, text: &str) {
        for ch in text.chars() {
            ed.handle_input(&ch.to_string(), c);
        }
    }

    #[test]
    fn newline_and_word_wrap() {
        let mut ed = test_editor();
        let c = ctx();
        type_text(&mut ed, &c, "ab");
        ed.handle_input("\n", &c);
        type_text(&mut ed, &c, "cd");
        assert_eq!(ed.get_text(), "ab\ncd");
        let chunks = word_wrap_line("hello world foo", 5);
        assert_eq!(chunks.len(), 3);
    }

    #[test]
    fn kill_and_yank() {
        let mut ed = test_editor();
        let c = ctx();
        type_text(&mut ed, &c, "hello world");
        ed.handle_input("\x17", &c); // ctrl+w
        assert_eq!(ed.get_text(), "hello ");
        ed.handle_input("\x19", &c); // ctrl+y
        assert_eq!(ed.get_text(), "hello world");
        ed.handle_input("\x15", &c); // ctrl+u prepend-accumulate? (kill line start)
        assert_eq!(ed.get_text(), "");
        ed.handle_input("\x19", &c);
        assert_eq!(ed.get_text(), "hello world");
    }

    #[test]
    fn undo_coalescing() {
        let mut ed = test_editor();
        let c = ctx();
        for ch in "ab cd".chars() {
            ed.handle_input(&ch.to_string(), &c);
        }
        assert_eq!(ed.get_text(), "ab cd");
        ed.handle_input("\x1f", &c); // ctrl+- (undo)
                                     // Fish-style: desfaz espaço + palavra seguinte.
        assert_eq!(ed.get_text(), "ab");
    }

    #[test]
    fn render_borders_and_cursor() {
        let mut ed = Editor::new(EditorTheme::default(), EditorOptions::default());
        ed.focused = true;
        let c = ctx();
        ed.handle_input("hi", &c);
        let lines = ed.render(6);
        assert!(lines[0].starts_with("─"), "{lines:?}");
        assert!(
            lines.iter().any(|l| l.contains("\x1b_pi:c\x07")),
            "{lines:?}"
        );
    }
}
