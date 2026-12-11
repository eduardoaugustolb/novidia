//! Port de `components/text.ts`.

use super::ThemeFn;
use crate::pi_tui::tui::{Component, InputContext, TuiMouseEvent, TuiMouseEventResult};
use crate::pi_tui::utils;
use std::time::Instant;

pub struct Text {
    text: String,
    padding_x: usize,
    padding_y: usize,
    custom_bg_fn: Option<ThemeFn>,
    cache: Option<(String, usize, Vec<String>)>,
}

impl Text {
    pub fn new(text: &str, padding_x: usize, padding_y: usize) -> Self {
        Self {
            text: text.to_string(),
            padding_x,
            padding_y,
            custom_bg_fn: None,
            cache: None,
        }
    }

    pub fn with_bg(text: &str, padding_x: usize, padding_y: usize, bg: ThemeFn) -> Self {
        Self {
            text: text.to_string(),
            padding_x,
            padding_y,
            custom_bg_fn: Some(bg),
            cache: None,
        }
    }

    pub fn set_text(&mut self, text: &str) {
        if self.text == text {
            return;
        }
        self.text = text.to_string();
        self.cache = None;
    }

    pub fn get_text(&self) -> &str {
        &self.text
    }

    pub fn set_custom_bg_fn(&mut self, bg: Option<ThemeFn>) {
        self.custom_bg_fn = bg;
        self.cache = None;
    }

    pub fn set_padding_x(&mut self, padding_x: usize) {
        self.padding_x = padding_x;
        self.cache = None;
    }
}

impl Component for Text {
    fn render(&mut self, width: usize) -> Vec<String> {
        if self.text.trim().is_empty() {
            return vec![];
        }
        if let Some((cached_text, cached_width, lines)) = &self.cache {
            if *cached_text == self.text && *cached_width == width {
                return lines.clone();
            }
        }
        let expanded = self.text.replace('\t', "   ");
        let pad_x = if width == 0 {
            0
        } else {
            self.padding_x.min((width - 1) / 2)
        };
        let content_width = width.saturating_sub(2 * pad_x).max(1);
        let wrapped = utils::wrap_text_with_ansi(&expanded, content_width);
        let blank = " ".repeat(width);
        let mut lines: Vec<String> = Vec::new();
        for _ in 0..self.padding_y {
            lines.push(blank.clone());
        }
        for line in &wrapped {
            let content_w = utils::visible_width(line);
            let padded_content = format!(
                "{}{}{}",
                " ".repeat(pad_x),
                line,
                " ".repeat(content_width.saturating_sub(content_w))
            );
            let full = format!("{}{}", padded_content, " ".repeat(pad_x));
            if let Some(bg) = &self.custom_bg_fn {
                lines.push(utils::apply_background_to_line(&full, width, &|s: &str| {
                    bg(s)
                }));
            } else {
                lines.push(full);
            }
        }
        for _ in 0..self.padding_y {
            lines.push(blank.clone());
        }
        self.cache = Some((self.text.clone(), width, lines.clone()));
        lines
    }

    fn handle_input(&mut self, _data: &str, _ctx: &InputContext) {}
    fn handle_mouse(&mut self, _event: &TuiMouseEvent) -> Option<TuiMouseEventResult> {
        None
    }
    fn invalidate(&mut self) {
        self.cache = None;
    }
    fn tick(&mut self, _now: Instant, _ctx: &InputContext) -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_padded_and_blank() {
        let mut t = Text::new("hello", 1, 1);
        let lines = t.render(10);
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[1], " hello    ");
        let mut empty = Text::new("   ", 1, 1);
        assert!(empty.render(10).is_empty());
    }
}
