//! Port de `pi-tui/alt-screen-search.ts`: índice de busca sobre o corpus do
//! transcript e componente de busca (input + contador + botões de navegação).

use super::components::input::{Input, InputOptions};
use super::keybindings::KeybindingsManager;
use super::tui::{
    Component, InputContext, TuiMouseButton, TuiMouseEvent, TuiMouseEventResult, TuiMouseEventType,
};
use super::utils;
use std::rc::Rc;

#[derive(Debug, Clone)]
pub struct AltScreenSearchSegment {
    pub row: usize,
    pub start_col: usize,
    pub end_col: usize,
}

#[derive(Debug, Clone)]
pub struct AltScreenSearchMatch {
    pub segments: Vec<AltScreenSearchSegment>,
}

pub fn get_alt_screen_search_match_key(m: &AltScreenSearchMatch) -> String {
    match (m.segments.first(), m.segments.last()) {
        (Some(f), Some(l)) => format!("{}:{}:{}:{}", f.row, f.start_col, l.row, l.end_col),
        _ => String::new(),
    }
}

#[derive(Clone)]
struct CorpusRun {
    corpus_start: usize, // índices de caracteres no corpus
    text: String,
    row: usize,
    start_col: usize,        // coluna visível na linha
    col_offsets: Vec<usize>, // coluna visível por índice de caractere (+ final)
}

pub struct AltScreenSearchIndex {
    cached_lines: Vec<String>,
    corpus_runs: Vec<CorpusRun>,
    corpus_lower: String,
    cached_query: String,
    cached_matches: Vec<AltScreenSearchMatch>,
}

impl Default for AltScreenSearchIndex {
    fn default() -> Self {
        Self::new()
    }
}

impl AltScreenSearchIndex {
    pub fn new() -> Self {
        Self {
            cached_lines: Vec::new(),
            corpus_runs: Vec::new(),
            corpus_lower: String::new(),
            cached_query: String::new(),
            cached_matches: Vec::new(),
        }
    }

    fn rebuild_if_changed(&mut self, lines: &[String]) {
        if lines == self.cached_lines.as_slice() {
            return;
        }
        self.cached_lines = lines.to_vec();
        let mut runs: Vec<CorpusRun> = Vec::new();
        let mut corpus = String::new();
        let mut corpus_char_len = 0usize;
        for (row, raw_line) in lines.iter().enumerate() {
            let stripped = utils::strip_terminal_sequences(raw_line);
            let mut col = 0usize;
            let mut run_text = String::new();
            let mut run_start_col = 0usize;
            let mut col_offsets: Vec<usize> = Vec::new();
            for g in utils::graphemes(&stripped) {
                let is_space = g.chars().all(|c| c.is_whitespace());
                let gw = utils::grapheme_width(g);
                if is_space {
                    if !run_text.is_empty() {
                        if !corpus.is_empty() {
                            corpus.push(' ');
                            corpus_char_len += 1;
                        }
                        let start = corpus_char_len;
                        corpus.push_str(&run_text);
                        corpus_char_len += run_text.chars().count();
                        col_offsets.push(run_start_col + utils::visible_width(&run_text));
                        runs.push(CorpusRun {
                            corpus_start: start,
                            text: std::mem::take(&mut run_text),
                            row,
                            start_col: run_start_col,
                            col_offsets: std::mem::take(&mut col_offsets),
                        });
                    }
                    col += gw;
                    run_start_col = col;
                    continue;
                }
                if run_text.is_empty() {
                    run_start_col = col;
                    col_offsets.clear();
                    col_offsets.push(col);
                }
                run_text.push_str(g);
                col += gw;
                col_offsets.push(col);
            }
            if !run_text.is_empty() {
                if !corpus.is_empty() {
                    corpus.push(' ');
                    corpus_char_len += 1;
                }
                let start = corpus_char_len;
                corpus.push_str(&run_text);
                corpus_char_len += run_text.chars().count();
                col_offsets.push(run_start_col + utils::visible_width(&run_text));
                runs.push(CorpusRun {
                    corpus_start: start,
                    text: run_text,
                    row,
                    start_col: run_start_col,
                    col_offsets,
                });
            }
        }
        self.corpus_runs = runs;
        self.corpus_lower = corpus.to_lowercase();
    }

    fn corpus_for(&mut self, lines: &[String]) -> (String, Vec<CorpusRun>) {
        self.rebuild_if_changed(lines);
        (self.corpus_lower.clone(), self.corpus_runs.clone())
    }

    pub fn search(&mut self, lines: &[String], query: &str) -> Vec<AltScreenSearchMatch> {
        let normalized = normalize_query(query);
        if normalized.is_empty() {
            self.cached_query = normalized;
            self.cached_matches = Vec::new();
            return Vec::new();
        }
        let lines_changed = lines != self.cached_lines.as_slice();
        if !lines_changed && self.cached_query == normalized {
            return self.cached_matches.clone();
        }
        let (corpus_lower, runs) = self.corpus_for(lines);
        let q_lower = normalized.to_lowercase();
        let matches = find_matches_in_corpus(&corpus_lower, &runs, &q_lower);
        self.cached_query = normalized;
        self.cached_matches = matches.clone();
        matches
    }
}

pub fn normalize_query(query: &str) -> String {
    query.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn find_matches_in_corpus(
    corpus_lower: &str,
    runs: &[CorpusRun],
    query_lower: &str,
) -> Vec<AltScreenSearchMatch> {
    let corpus_chars: Vec<char> = corpus_lower.chars().collect();
    let query_chars: Vec<char> = query_lower.chars().collect();
    if query_chars.is_empty() || query_chars.len() > corpus_chars.len() {
        return vec![];
    }
    let mut matches = Vec::new();
    let mut start = 0usize;
    while start + query_chars.len() <= corpus_chars.len() {
        if corpus_chars[start..start + query_chars.len()] == query_chars[..] {
            let end = start + query_chars.len();
            let segments = segments_for_range(runs, start, end);
            if !segments.is_empty() {
                matches.push(AltScreenSearchMatch { segments });
            }
            start += query_chars.len().max(1);
        } else {
            start += 1;
        }
    }
    matches
}

fn segments_for_range(
    runs: &[CorpusRun],
    char_start: usize,
    char_end: usize,
) -> Vec<AltScreenSearchSegment> {
    let mut segments: Vec<AltScreenSearchSegment> = Vec::new();
    for run in runs {
        let run_start = run.corpus_start;
        let run_end = run.corpus_start + run.text.chars().count();
        if char_end <= run_start || char_start >= run_end {
            continue;
        }
        let local_start = char_start.saturating_sub(run_start);
        let local_end = char_end.min(run_end) - run_start;
        let start_col = col_at(run, local_start);
        let end_col = col_at(run, local_end);
        // Mescla com o segmento anterior se mesma linha e contínuo.
        if let Some(last) = segments.last_mut() {
            if last.row == run.row && last.end_col == start_col {
                last.end_col = end_col;
                continue;
            }
        }
        segments.push(AltScreenSearchSegment {
            row: run.row,
            start_col,
            end_col,
        });
    }
    segments
}

fn col_at(run: &CorpusRun, char_idx: usize) -> usize {
    if char_idx >= run.col_offsets.len() {
        return *run.col_offsets.last().unwrap_or(&run.start_col);
    }
    run.col_offsets[char_idx]
}

pub fn find_alt_screen_search_matches(lines: &[String], query: &str) -> Vec<AltScreenSearchMatch> {
    let mut index = AltScreenSearchIndex::new();
    index.search(lines, query)
}

pub struct AltScreenSearchResult {
    pub matches: Vec<AltScreenSearchMatch>,
}

// ---------------------------------------------------------------------------
// Componente
// ---------------------------------------------------------------------------

pub type SearchNavStyleFn = Rc<dyn Fn(&str, bool) -> String>;

pub type QueryChangeFn = Rc<dyn Fn(&str)>;

pub struct AltScreenSearchComponent {
    input: Input,
    nav_style: SearchNavStyleFn,
    kb: Rc<KeybindingsManager>,
    // (selected_index+1, count) ou None para vazio
    result: Option<(usize, usize)>,
    query: String,
    pub on_query_change: Option<QueryChangeFn>,
    pub on_navigate: Option<Rc<dyn Fn(i32)>>,
    pub previous_button: (usize, usize),
    pub next_button: (usize, usize),
    hovered_dir: i32,
    last_width: usize,
}

fn format_nav_label(kb: &KeybindingsManager, action: &str, arrow: &str) -> String {
    let keys = kb.get_keys(action);
    let Some(first) = keys.first() else {
        return format!("{} Unbound", arrow);
    };
    if first == "up" && arrow == "↑" {
        return "↑ Previous".to_string();
    }
    if first == "down" && arrow == "↓" {
        return "↓ Next".to_string();
    }
    let formatted = format_key_label(first);
    format!("{} {}", arrow, formatted)
}

fn format_key_label(key: &str) -> String {
    let darwin = cfg!(target_os = "macos");
    key.split('+')
        .map(|part| {
            if darwin && part == "alt" {
                "Option".to_string()
            } else {
                let mut chars = part.chars();
                match chars.next() {
                    Some(c0) => c0.to_uppercase().collect::<String>() + chars.as_str(),
                    None => String::new(),
                }
            }
        })
        .collect::<Vec<_>>()
        .join("+")
}

impl AltScreenSearchComponent {
    pub fn new(
        on_query_change: QueryChangeFn,
        nav_style: SearchNavStyleFn,
        kb: Rc<KeybindingsManager>,
    ) -> Self {
        let mut input = Input::new(InputOptions {
            prompt: " ".to_string(),
            placeholder: "Find in transcript".to_string(),
            placeholder_style: Rc::new(|t: &str| format!("\x1b[2m{}\x1b[22m", t)),
        });
        input.focused = true;
        let query_cb = on_query_change.clone();
        // O Input deste componente não tem on_change; o alt-screen consulta
        // get_query() após cada input entregue (ver TuiAltScreen).
        let _ = query_cb;
        Self {
            input,
            nav_style,
            kb,
            result: None,
            query: String::new(),
            on_query_change: Some(on_query_change),
            on_navigate: None,
            previous_button: (0, 0),
            next_button: (0, 0),
            hovered_dir: 0,
            last_width: 0,
        }
    }

    pub fn set_result(&mut self, selected: Option<usize>, count: usize) {
        self.result = if count == 0 {
            None
        } else {
            Some((selected.unwrap_or(0) + 1, count))
        };
    }

    pub fn get_query(&self) -> &str {
        self.input.get_value()
    }

    pub fn set_query(&mut self, query: &str) {
        self.input.set_value(query);
        self.query = query.to_string();
    }

    pub fn result_text(&self) -> String {
        if self.query.is_empty() {
            return String::new();
        }
        match self.result {
            Some((sel, count)) => format!("{}/{}", sel, count),
            None => "No matches".to_string(),
        }
    }

    fn nav_labels(&self) -> (String, String) {
        (
            format_nav_label(&self.kb, "tui.altScreen.searchPrevious", "↑"),
            format_nav_label(&self.kb, "tui.altScreen.searchNext", "↓"),
        )
    }
}

impl Component for AltScreenSearchComponent {
    fn render(&mut self, width: usize) -> Vec<String> {
        self.last_width = width;
        if width <= 2 {
            return vec!["┌".to_string(), "│".to_string(), "└".to_string()];
        }
        let inner = width - 2;
        // Linha 1: input + resultado
        let result_text = self.result_text();
        let result_display = if result_text.is_empty() {
            String::new()
        } else {
            format!(" {} ", result_text)
        };
        let result_w = utils::visible_width(&result_display);
        let input_w = inner.saturating_sub(result_w).max(1);
        let input_line = self
            .input
            .render(input_w)
            .into_iter()
            .next()
            .unwrap_or_default();
        let input_vw = utils::visible_width(&input_line);
        let result_styled = if result_display.is_empty() {
            String::new()
        } else {
            format!("\x1b[2m{}\x1b[22m", result_display)
        };
        let row1 = format!(
            "│{}{}{}│",
            input_line,
            " ".repeat(input_w.saturating_sub(input_vw)),
            result_styled
        );

        // Linha 2: navegação
        let (prev_label, next_label) = self.nav_labels();
        let prev_styled = (self.nav_style)(&prev_label, self.hovered_dir < 0);
        let next_styled = (self.nav_style)(&next_label, self.hovered_dir > 0);
        let full_nav = format!(" {} · {} ", prev_styled, next_styled);
        let full_w = utils::visible_width(&full_nav);
        let collapsed = " ↑ · ↓ ".to_string();
        let collapsed_w = utils::visible_width(&collapsed);
        let (nav_content, nav_w) = if full_w < inner {
            (full_nav, full_w)
        } else if collapsed_w < inner {
            (collapsed.clone(), collapsed_w)
        } else {
            (String::new(), 0)
        };
        // Rastreia botões (colunas visíveis dentro da linha completa, com borda).
        let prev_visible = utils::visible_width(&prev_label);
        let next_visible = utils::visible_width(&next_label);
        if full_w < inner {
            self.previous_button = (2, 2 + prev_visible);
            self.next_button = (2 + prev_visible + 3, 2 + prev_visible + 3 + next_visible);
        } else if collapsed_w < inner {
            self.previous_button = (2, 3);
            self.next_button = (6, 7);
        } else {
            self.previous_button = (0, 0);
            self.next_button = (0, 0);
        }
        let fill = inner.saturating_sub(nav_w + 1);
        let row2 = format!("│{}{}─│", nav_content, "─".repeat(fill));

        vec![
            format!("┌{}┐", "─".repeat(inner)),
            row1,
            row2,
            format!("└{}┘", "─".repeat(inner)),
        ]
    }

    fn handle_input(&mut self, data: &str, ctx: &InputContext) {
        self.input.handle_input(data, ctx);
        let new_query = self.input.get_value().to_string();
        if new_query != self.query {
            self.query = new_query.clone();
            if let Some(cb) = &self.on_query_change {
                cb(&new_query);
            }
        }
    }

    fn handle_mouse(&mut self, event: &TuiMouseEvent) -> Option<TuiMouseEventResult> {
        if event.y == 1 {
            let mut local = event.clone();
            local.x = event.x.saturating_sub(1);
            local.width = event.width.saturating_sub(2);
            return self.input.handle_mouse(&local);
        }
        if event.y == 2 {
            let hovered = if event.x >= self.previous_button.0 && event.x < self.previous_button.1 {
                -1
            } else if event.x >= self.next_button.0 && event.x < self.next_button.1 {
                1
            } else {
                0
            };
            if event.typ == TuiMouseEventType::Move {
                self.hovered_dir = hovered;
                return Some(TuiMouseEventResult {
                    handled: true,
                    render: Some(true),
                    ..Default::default()
                });
            }
            if event.typ == TuiMouseEventType::Press
                && event.button == TuiMouseButton::Left
                && hovered != 0
            {
                if let Some(cb) = &self.on_navigate {
                    cb(hovered);
                }
                return Some(TuiMouseEventResult {
                    handled: true,
                    render: Some(true),
                    ..Default::default()
                });
            }
        }
        None
    }

    fn invalidate(&mut self) {
        self.input.invalidate();
    }

    fn is_focused(&self) -> bool {
        true
    }

    fn children_mut(&mut self) -> Vec<&mut dyn Component> {
        vec![&mut self.input as &mut dyn Component]
    }

    fn children_ref(&self) -> Vec<&dyn Component> {
        vec![&self.input as &dyn Component]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn corpus_search_spans_lines() {
        let lines = vec!["hello world".to_string(), "world again".to_string()];
        let matches = find_alt_screen_search_matches(&lines, "world");
        assert_eq!(matches.len(), 2);
        assert_eq!(matches[0].segments[0].row, 0);
        assert_eq!(matches[1].segments[0].row, 1);

        let spanning = find_alt_screen_search_matches(&lines, "world world");
        assert_eq!(spanning.len(), 1);
        assert_eq!(spanning[0].segments.len(), 2);
    }

    #[test]
    fn component_renders_frame() {
        let kb = Rc::new(KeybindingsManager::new());
        let mut comp =
            AltScreenSearchComponent::new(Rc::new(|_| {}), Rc::new(|t, _| t.to_string()), kb);
        comp.set_result(Some(1), 5);
        comp.set_query("foo");
        let lines = comp.render(44);
        assert_eq!(lines.len(), 4);
        assert!(lines[0].starts_with("┌"), "{lines:?}");
        assert!(lines[1].contains("2/5"), "{lines:?}");
        assert!(lines[2].contains("Previous"), "{lines:?}");
    }
}
