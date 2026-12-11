//! Port de `components/truncated-text.ts`.

use crate::pi_tui::tui::Component;
use crate::pi_tui::utils;

pub struct TruncatedText {
    text: String,
    padding_x: usize,
    padding_y: usize,
}

impl TruncatedText {
    pub fn new(text: &str, padding_x: usize, padding_y: usize) -> Self {
        Self {
            text: text.to_string(),
            padding_x,
            padding_y,
        }
    }
}

impl Component for TruncatedText {
    fn render(&mut self, width: usize) -> Vec<String> {
        let blank = " ".repeat(width);
        let mut lines: Vec<String> = Vec::new();
        for _ in 0..self.padding_y {
            lines.push(blank.clone());
        }
        let first_line = self.text.lines().next().unwrap_or("");
        let content_width = width.saturating_sub(2 * self.padding_x).max(1);
        let truncated = utils::truncate_to_width(first_line, content_width, "...", false);
        let tw = utils::visible_width(&truncated);
        let mut line = format!("{}{}", " ".repeat(self.padding_x), truncated);
        let vw = utils::visible_width(&line);
        if vw < width {
            line.push_str(&" ".repeat(width - vw));
        }
        let _ = tw;
        lines.push(line);
        for _ in 0..self.padding_y {
            lines.push(blank.clone());
        }
        lines
    }
}
