//! Port de `components/select-list.ts`.

use super::{identity_fn, ThemeFn};
use crate::pi_tui::tui::{
    Component, InputContext, TuiMouseEvent, TuiMouseEventResult, TuiMouseEventType,
};
use crate::pi_tui::utils;
use std::rc::Rc;

#[derive(Debug, Clone, Default)]
pub struct SelectItem {
    pub value: String,
    pub label: String,
    pub description: Option<String>,
    /// `data?: Record<string, unknown>` no TS.
    pub data: serde_json::Value,
}

impl SelectItem {
    pub fn new(value: &str) -> Self {
        Self {
            value: value.to_string(),
            ..Default::default()
        }
    }
    pub fn labeled(value: &str, label: &str) -> Self {
        Self {
            value: value.to_string(),
            label: label.to_string(),
            ..Default::default()
        }
    }
    pub fn display_value(&self) -> &str {
        if self.label.is_empty() {
            &self.value
        } else {
            &self.label
        }
    }
}

#[derive(Clone)]
pub struct SelectListTheme {
    pub selected_prefix: ThemeFn,
    pub selected_text: ThemeFn,
    pub description: ThemeFn,
    pub scroll_info: ThemeFn,
    pub no_match: ThemeFn,
}

impl Default for SelectListTheme {
    fn default() -> Self {
        Self {
            selected_prefix: identity_fn(),
            selected_text: identity_fn(),
            description: identity_fn(),
            scroll_info: identity_fn(),
            no_match: identity_fn(),
        }
    }
}

#[derive(Clone)]
pub struct TruncatePrimaryContext {
    pub text: String,
    pub max_width: usize,
    pub column_width: usize,
    pub item: SelectItem,
    pub is_selected: bool,
}

pub type TruncatePrimaryFn = Rc<dyn Fn(&TruncatePrimaryContext) -> String>;
pub type SelectItemCallbackFn = Rc<dyn Fn(&SelectItem)>;
pub type CancelCallbackFn = Rc<dyn Fn()>;

#[derive(Clone, Default)]
pub struct SelectListLayoutOptions {
    pub min_primary_column_width: Option<usize>,
    pub max_primary_column_width: Option<usize>,
    pub truncate_primary: Option<TruncatePrimaryFn>,
}

const MIN_DESCRIPTION_WIDTH: usize = 10;
const PRIMARY_COLUMN_GAP: usize = 2;

pub struct SelectList {
    items: Vec<SelectItem>,
    filtered: Vec<usize>,
    max_visible: usize,
    theme: SelectListTheme,
    layout: SelectListLayoutOptions,
    selected_index: usize,
    pub focused: bool,
    pub on_select: Option<SelectItemCallbackFn>,
    pub on_cancel: Option<CancelCallbackFn>,
    pub on_selection_change: Option<SelectItemCallbackFn>,
    last_start: usize,
}

impl SelectList {
    pub fn new(
        items: Vec<SelectItem>,
        max_visible: usize,
        theme: SelectListTheme,
        layout: SelectListLayoutOptions,
    ) -> Self {
        let filtered: Vec<usize> = (0..items.len()).collect();
        Self {
            items,
            filtered,
            max_visible: if max_visible == 0 { 5 } else { max_visible },
            theme,
            layout,
            selected_index: 0,
            focused: false,
            on_select: None,
            on_cancel: None,
            on_selection_change: None,
            last_start: 0,
        }
    }

    pub fn set_filter(&mut self, filter: &str) {
        let f = filter.to_lowercase();
        self.filtered = self
            .items
            .iter()
            .enumerate()
            .filter(|(_, item)| f.is_empty() || item.value.to_lowercase().starts_with(&f))
            .map(|(i, _)| i)
            .collect();
        self.selected_index = 0;
        self.fire_selection_change();
    }

    pub fn set_items(&mut self, items: Vec<SelectItem>) {
        self.items = items;
        self.filtered = (0..self.items.len()).collect();
        if self.selected_index >= self.filtered.len() {
            self.selected_index = self.filtered.len().saturating_sub(1);
        }
    }

    pub fn set_selected_index(&mut self, index: usize) {
        if self.filtered.is_empty() {
            self.selected_index = 0;
            return;
        }
        self.selected_index = index.min(self.filtered.len() - 1);
        self.fire_selection_change();
    }

    pub fn get_selected_index(&self) -> usize {
        self.selected_index
    }

    pub fn get_selected_item(&self) -> Option<SelectItem> {
        self.filtered
            .get(self.selected_index)
            .map(|&i| self.items[i].clone())
    }

    /// Itens atualmente filtrados (ordem de exibição lógica).
    pub fn filtered_items(&self) -> Vec<SelectItem> {
        self.filtered
            .iter()
            .map(|&i| self.items[i].clone())
            .collect()
    }

    fn fire_selection_change(&self) {
        if let (Some(cb), Some(item)) = (&self.on_selection_change, self.get_selected_item()) {
            cb(&item);
        }
    }

    fn move_selection(&mut self, delta: i32) {
        if self.filtered.is_empty() {
            return;
        }
        let len = self.filtered.len() as i64;
        let next = ((self.selected_index as i64 + delta as i64).rem_euclid(len)) as usize;
        self.selected_index = next;
        self.fire_selection_change();
    }

    fn visible_range(&self) -> (usize, usize) {
        let len = self.filtered.len();
        if len == 0 {
            return (0, 0);
        }
        let max = self.max_visible;
        let start = (self.selected_index.saturating_sub(max / 2)).min(len.saturating_sub(max));
        let end = (start + max).min(len);
        (start, end)
    }

    fn primary_column_width(&self) -> usize {
        let widest = self
            .filtered
            .iter()
            .map(|&i| utils::visible_width(self.items[i].display_value()) + 2)
            .max()
            .unwrap_or(0);
        let lo = self
            .layout
            .min_primary_column_width
            .or(self.layout.max_primary_column_width)
            .unwrap_or(32);
        let hi = self.layout.max_primary_column_width.unwrap_or(lo);
        widest.clamp(lo.min(hi), hi.max(lo))
    }

    fn truncate_primary(
        &self,
        item: &SelectItem,
        display: &str,
        max_width: usize,
        column_width: usize,
        is_selected: bool,
    ) -> String {
        let base = if let Some(f) = &self.layout.truncate_primary {
            let ctx = TruncatePrimaryContext {
                text: display.to_string(),
                max_width,
                column_width,
                item: item.clone(),
                is_selected,
            };
            f(&ctx)
        } else {
            display.to_string()
        };
        utils::truncate_to_width(&base, max_width, "...", false)
    }
}

impl Component for SelectList {
    fn render(&mut self, width: usize) -> Vec<String> {
        if self.filtered.is_empty() {
            return vec![(self.theme.no_match)("  No matching commands")];
        }
        let (start, end) = self.visible_range();
        self.last_start = start;
        let col_w = self.primary_column_width();
        let mut lines: Vec<String> = Vec::new();
        for vi in start..end {
            let item = self.items[self.filtered[vi]].clone();
            let is_selected = vi == self.selected_index;
            let prefix = if is_selected { "→ " } else { "  " };
            let display = item.display_value().to_string();
            let desc_raw = item.description.clone().unwrap_or_default();
            let desc = desc_raw.replace(['\n', '\r'], " ").trim().to_string();
            let remaining = width.saturating_sub(2 + col_w + PRIMARY_COLUMN_GAP);
            let two_column = !desc.is_empty() && width > 40 && remaining > MIN_DESCRIPTION_WIDTH;
            let primary = if two_column {
                let max_w = col_w.saturating_sub(PRIMARY_COLUMN_GAP);
                self.truncate_primary(&item, &display, max_w, col_w, is_selected)
            } else {
                let max_w = width.saturating_sub(2 + 2);
                self.truncate_primary(&item, &display, max_w, col_w, is_selected)
            };
            let line = if two_column {
                let desc_max = width.saturating_sub(2 + col_w + PRIMARY_COLUMN_GAP);
                let desc_trunc = utils::truncate_to_width(&desc, desc_max, "", false);
                let primary_w = utils::visible_width(&primary);
                let spacing_len = col_w.saturating_sub(primary_w).max(PRIMARY_COLUMN_GAP);
                let spacing = " ".repeat(spacing_len);
                if is_selected {
                    (self.theme.selected_text)(&format!(
                        "{}{}{}{}",
                        prefix, primary, spacing, desc_trunc
                    ))
                } else {
                    format!(
                        "{}{}{}",
                        prefix,
                        primary,
                        (self.theme.description)(&format!("{}{}", spacing, desc_trunc))
                    )
                }
            } else if is_selected {
                (self.theme.selected_text)(&format!("{}{}", prefix, primary))
            } else {
                format!("{}{}", prefix, primary)
            };
            lines.push(line);
        }
        if start > 0 || end < self.filtered.len() {
            let text = format!("  ({}/{})", self.selected_index + 1, self.filtered.len());
            let truncated = utils::truncate_to_width(&text, width.saturating_sub(2), "", false);
            lines.push((self.theme.scroll_info)(&truncated));
        }
        lines
    }

    fn handle_input(&mut self, data: &str, ctx: &InputContext) {
        let kb = &ctx.kb;
        if kb.matches(data, "tui.select.up") {
            self.move_selection(-1);
        } else if kb.matches(data, "tui.select.down") {
            self.move_selection(1);
        } else if let Some(idx) = kb.get_select_page_index(
            data,
            self.selected_index,
            self.filtered.len(),
            self.max_visible,
        ) {
            self.set_selected_index(idx);
        } else if kb.matches(data, "tui.select.confirm") {
            if let Some(item) = self.get_selected_item() {
                if let Some(cb) = &self.on_select {
                    cb(&item);
                }
            }
        } else if kb.matches(data, "tui.select.cancel") {
            if let Some(cb) = &self.on_cancel {
                cb();
            }
        }
    }

    fn handle_mouse(&mut self, event: &TuiMouseEvent) -> Option<TuiMouseEventResult> {
        match event.typ {
            TuiMouseEventType::Wheel => {
                let delta = event.wheel_delta.unwrap_or(0);
                if delta == 0 || self.filtered.is_empty() {
                    return None;
                }
                let before = self.selected_index;
                self.move_selection(if delta > 0 { 1 } else { -1 });
                let changed = self.selected_index != before;
                Some(TuiMouseEventResult {
                    handled: true,
                    render: Some(changed),
                    ..Default::default()
                })
            }
            TuiMouseEventType::Press => {
                if let Some(idx) = self.item_at_row(event.y) {
                    self.set_selected_index(idx);
                    return Some(TuiMouseEventResult {
                        handled: true,
                        render: Some(true),
                        ..Default::default()
                    });
                }
                None
            }
            TuiMouseEventType::Click => {
                if let Some(idx) = self.item_at_row(event.y) {
                    self.set_selected_index(idx);
                    if let Some(item) = self.get_selected_item() {
                        if let Some(cb) = &self.on_select {
                            cb(&item);
                        }
                    }
                    return Some(TuiMouseEventResult {
                        handled: true,
                        render: Some(true),
                        ..Default::default()
                    });
                }
                None
            }
            _ => None,
        }
    }

    fn invalidate(&mut self) {}

    fn is_focused(&self) -> bool {
        self.focused
    }

    fn set_focused(&mut self, focused: bool) {
        self.focused = focused;
    }

    fn captures_viewport_input(&self) -> bool {
        true
    }
}

impl SelectList {
    fn item_at_row(&self, row: usize) -> Option<usize> {
        let idx = self.last_start + row;
        if idx < self.filtered.len() {
            Some(idx)
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pi_tui::components::text::Text;

    #[test]
    fn renders_selected_and_scroll_info() {
        let items = (0..8)
            .map(|i| SelectItem::new(&format!("item{i}")))
            .collect();
        let mut list = SelectList::new(
            items,
            3,
            SelectListTheme::default(),
            SelectListLayoutOptions::default(),
        );
        list.set_selected_index(4);
        let mut probe = Text::new("", 0, 0);
        let _ = probe.render(20);
        let lines = list.render(20);
        assert!(lines.iter().any(|l| l.contains("→")), "{lines:?}");
        assert!(lines.iter().any(|l| l.contains("(5/8)")), "{lines:?}");
        assert_eq!(list.get_selected_item().unwrap().value, "item4");
    }

    #[test]
    fn filter_by_value_prefix() {
        let items = vec![
            SelectItem::labeled("alpha", "Alpha"),
            SelectItem::labeled("beta", "Beta"),
        ];
        let mut list = SelectList::new(
            items,
            5,
            SelectListTheme::default(),
            SelectListLayoutOptions::default(),
        );
        list.set_filter("alp");
        assert_eq!(list.get_selected_item().unwrap().value, "alpha");
        list.set_filter("Bet"); // value-based, case-insensitive
        assert_eq!(list.get_selected_item().unwrap().value, "beta");
        list.set_filter("gamma");
        assert!(list.get_selected_item().is_none());
    }
}
