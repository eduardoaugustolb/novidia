//! Port de `components/settings-list.ts`.

use super::input::{Input, InputOptions};
use super::ThemeFn;
use crate::pi_tui::fuzzy::fuzzy_filter;
use crate::pi_tui::keybindings::KeybindingsManager;
use crate::pi_tui::tui::{
    Component, InputContext, TuiMouseEvent, TuiMouseEventResult, TuiMouseEventType,
};
use crate::pi_tui::utils;
use std::cell::RefCell;
use std::rc::Rc;
use std::time::Instant;

pub type SettingsThemeLabelFn = Rc<dyn Fn(&str, bool) -> String>;
pub type SettingsChangeFn = Rc<dyn Fn(&str, &str)>;
pub type SubmenuResultSlot = Rc<RefCell<Option<(Option<String>, Option<String>)>>>;
pub type SubmenuDone = Rc<dyn Fn(Option<String>, Option<String>)>;
pub type SubmenuFactory = Rc<dyn Fn(String, SubmenuDone) -> Box<dyn Component>>;

#[derive(Clone)]
pub struct SettingItem {
    pub id: String,
    pub label: String,
    pub description: Option<String>,
    pub current_value: String,
    pub values: Vec<String>,
    pub submenu: Option<SubmenuFactory>,
}

impl SettingItem {
    pub fn new(id: &str, label: &str, current_value: &str) -> Self {
        Self {
            id: id.to_string(),
            label: label.to_string(),
            description: None,
            current_value: current_value.to_string(),
            values: vec![],
            submenu: None,
        }
    }
}

#[derive(Clone)]
pub struct SettingsListTheme {
    pub label: SettingsThemeLabelFn,
    pub value: SettingsThemeLabelFn,
    pub description: ThemeFn,
    pub cursor: String,
    pub hint: ThemeFn,
}

impl Default for SettingsListTheme {
    fn default() -> Self {
        Self {
            label: Rc::new(|s, _| s.to_string()),
            value: Rc::new(|s, _| s.to_string()),
            description: Rc::new(|s| s.to_string()),
            cursor: "→ ".to_string(),
            hint: Rc::new(|s| s.to_string()),
        }
    }
}

pub struct SettingsList {
    items: Vec<SettingItem>,
    max_visible: usize,
    theme: SettingsListTheme,
    on_change: SettingsChangeFn,
    on_cancel: Rc<dyn Fn()>,
    enable_search: bool,
    kb: Rc<KeybindingsManager>,
    search_input: Option<Box<Input>>,
    filtered: Vec<usize>,
    selected_index: usize,
    submenu: Option<Box<dyn Component>>,
    submenu_item_id: Option<String>,
    pending_submenu_result: SubmenuResultSlot,
    pub focused: bool,
    last_start: usize,
}

impl SettingsList {
    pub fn new(
        items: Vec<SettingItem>,
        max_visible: usize,
        theme: SettingsListTheme,
        on_change: SettingsChangeFn,
        on_cancel: Rc<dyn Fn()>,
        enable_search: bool,
        kb: Rc<KeybindingsManager>,
    ) -> Self {
        let filtered: Vec<usize> = (0..items.len()).collect();
        let search_input = if enable_search {
            Some(Box::new(Input::new(InputOptions {
                prompt: "> ".to_string(),
                placeholder: String::new(),
                placeholder_style: Rc::new(|s: &str| s.to_string()),
            })))
        } else {
            None
        };
        Self {
            items,
            max_visible: if max_visible == 0 { 5 } else { max_visible },
            theme,
            on_change,
            on_cancel,
            enable_search,
            kb,
            search_input,
            filtered,
            selected_index: 0,
            submenu: None,
            submenu_item_id: None,
            pending_submenu_result: Rc::new(RefCell::new(None)),
            focused: false,
            last_start: 0,
        }
    }

    pub fn update_value(&mut self, id: &str, value: &str) {
        if let Some(item) = self.items.iter_mut().find(|i| i.id == id) {
            item.current_value = value.to_string();
        }
    }

    pub fn select_item(&mut self, id: &str) {
        if let Some(pos) = self.filtered.iter().position(|&i| self.items[i].id == id) {
            self.selected_index = pos;
        }
    }

    pub fn get_selected_item(&self) -> Option<SettingItem> {
        self.filtered
            .get(self.selected_index)
            .map(|&i| self.items[i].clone())
    }

    fn visible_range(&self) -> (usize, usize) {
        let len = self.filtered.len();
        if len == 0 {
            return (0, 0);
        }
        let start = (self.selected_index.saturating_sub(self.max_visible / 2))
            .min(len.saturating_sub(self.max_visible));
        (start, (start + self.max_visible).min(len))
    }

    fn move_selection(&mut self, delta: i64) {
        if self.filtered.is_empty() {
            return;
        }
        let len = self.filtered.len() as i64;
        self.selected_index = (self.selected_index as i64 + delta).rem_euclid(len) as usize;
    }

    fn activate_selected(&mut self, ctx: &InputContext) {
        let Some(item) = self.get_selected_item() else {
            return;
        };
        if let Some(factory) = &item.submenu {
            let _ = ctx;
            let factory = factory.clone();
            let slot = self.pending_submenu_result.clone();
            let done: SubmenuDone = Rc::new(move |value, navigate_to| {
                *slot.borrow_mut() = Some((value, navigate_to));
            });
            self.submenu = Some(factory(item.current_value.clone(), done));
            self.submenu_item_id = Some(item.id.clone());
            return;
        }
        if !item.values.is_empty() {
            let idx = item
                .values
                .iter()
                .position(|v| *v == item.current_value)
                .map(|i| i as i64)
                .unwrap_or(-1);
            let next = &item.values[((idx + 1) as usize) % item.values.len()];
            self.update_value(&item.id, next);
            (self.on_change)(&item.id, next);
        }
    }

    fn close_submenu_with(&mut self, value: Option<String>, navigate_to: Option<String>) {
        let item_id = self.submenu_item_id.take();
        self.submenu = None;
        if let (Some(id), Some(v)) = (&item_id, &value) {
            self.update_value(id, v);
            (self.on_change)(id, v);
        }
        if let Some(target) = navigate_to {
            self.select_item(&target);
            if let Some(item) = self.get_selected_item() {
                if item.submenu.is_some() {
                    // Reabre o submenu do novo item.
                    if let Some(factory) = &item.submenu {
                        let factory = factory.clone();
                        let slot = self.pending_submenu_result.clone();
                        let done: SubmenuDone = Rc::new(move |v, n| {
                            *slot.borrow_mut() = Some((v, n));
                        });
                        self.submenu = Some(factory(item.current_value.clone(), done));
                        self.submenu_item_id = Some(item.id.clone());
                    }
                }
            }
        } else if let Some(id) = item_id {
            self.select_item(&id);
        }
    }

    fn add_hint_line(&self, lines: &mut Vec<String>, width: usize) {
        let mut confirm_keys = self.kb.get_keys("tui.select.confirm");
        confirm_keys.push("space".to_string());
        let cancel_keys = self.kb.get_keys("tui.select.cancel");
        let prefix = if self.enable_search {
            "  Type to search · "
        } else {
            "  "
        };
        let text = format!(
            "{}{} to change · {} to cancel",
            prefix,
            confirm_keys.join("/"),
            cancel_keys.join("/")
        );
        let truncated = utils::truncate_to_width(&text, width, "...", false);
        lines.push(String::new());
        lines.push((self.theme.hint)(&truncated));
    }
}

impl SettingsList {
    fn apply_pending_submenu(&mut self) -> bool {
        let taken = self.pending_submenu_result.borrow_mut().take();
        match taken {
            Some((value, navigate)) => {
                self.close_submenu_with(value, navigate);
                true
            }
            None => false,
        }
    }
}

impl Component for SettingsList {
    fn tick(&mut self, _now: Instant, _ctx: &InputContext) -> bool {
        self.apply_pending_submenu()
    }

    fn render(&mut self, width: usize) -> Vec<String> {
        self.apply_pending_submenu();
        if let Some(sub) = &mut self.submenu {
            return sub.render(width);
        }
        let mut lines: Vec<String> = Vec::new();
        let search_rows = if self.enable_search { 2 } else { 0 };
        if self.enable_search {
            if let Some(input) = &mut self.search_input {
                lines.extend(input.render(width));
            }
            lines.push(String::new());
        }
        if self.items.is_empty() {
            lines.push((self.theme.hint)("  No settings available"));
            return lines;
        }
        if self.filtered.is_empty() {
            let text = (self.theme.hint)("  No matching settings");
            lines.push(utils::truncate_to_width(&text, width, "...", false));
            self.add_hint_line(&mut lines, width);
            return lines;
        }
        let _ = search_rows;
        let max_label_width = self
            .items
            .iter()
            .map(|i| utils::visible_width(&i.label))
            .max()
            .unwrap_or(0)
            .min(36);
        let (start, end) = self.visible_range();
        self.last_start = start;
        for vi in start..end {
            let item = self.items[self.filtered[vi]].clone();
            let selected = vi == self.selected_index;
            let prefix = if selected {
                self.theme.cursor.clone()
            } else {
                "  ".to_string()
            };
            let prefix_w = utils::visible_width(&prefix);
            let label_text = format!(
                "{}{}",
                item.label,
                " ".repeat(max_label_width.saturating_sub(utils::visible_width(&item.label)))
            );
            let label_part = (self.theme.label)(&label_text, selected);
            let value_max = width.saturating_sub(prefix_w + max_label_width + 2 + 2);
            let value_trunc =
                utils::truncate_to_width(&item.current_value, value_max.max(1), "", false);
            let value_part = (self.theme.value)(&value_trunc, selected);
            let plain = format!("{}{}  {}", prefix, label_part, value_part);
            lines.push(utils::truncate_to_width(&plain, width, "...", false));
        }
        if start > 0 || end < self.filtered.len() {
            let text = format!("  ({}/{})", self.selected_index + 1, self.filtered.len());
            lines.push((self.theme.hint)(&utils::truncate_to_width(
                &text, width, "...", false,
            )));
        }
        if let Some(item) = self.get_selected_item() {
            if let Some(desc) = &item.description {
                if !desc.is_empty() {
                    lines.push(String::new());
                    for line in utils::wrap_text_with_ansi(desc, width.saturating_sub(4).max(1)) {
                        lines.push((self.theme.description)(&format!("  {}", line)));
                    }
                }
            }
        }
        self.add_hint_line(&mut lines, width);
        lines
    }

    fn handle_input(&mut self, data: &str, ctx: &InputContext) {
        if self.submenu.is_some() {
            if let Some(sub) = &mut self.submenu {
                sub.handle_input(data, ctx);
            }
            return;
        }
        let kb = &ctx.kb;
        if kb.matches(data, "tui.select.up") {
            self.move_selection(-1);
            return;
        }
        if kb.matches(data, "tui.select.down") {
            self.move_selection(1);
            return;
        }
        if let Some(idx) = kb.get_select_page_index(
            data,
            self.selected_index,
            self.filtered.len(),
            self.max_visible,
        ) {
            self.selected_index = idx;
            return;
        }
        if kb.matches(data, "tui.select.cancel") {
            (self.on_cancel)();
            return;
        }
        let is_space = data == " ";
        let search_query = self
            .search_input
            .as_ref()
            .map(|i| i.get_value().to_string())
            .unwrap_or_default();
        let activate_key = kb.matches(data, "tui.select.confirm")
            || (is_space && (!self.enable_search || search_query.is_empty()));
        if activate_key {
            self.activate_selected(ctx);
            return;
        }
        if self.enable_search {
            let before = search_query;
            if let Some(input) = &mut self.search_input {
                input.handle_input(data, ctx);
            }
            let after = self
                .search_input
                .as_ref()
                .map(|i| i.get_value().to_string())
                .unwrap_or_default();
            if after != before {
                let matched =
                    fuzzy_filter(&self.items, &after, &|it: &SettingItem| it.label.clone());
                self.filtered = matched
                    .iter()
                    .filter_map(|m| self.items.iter().position(|it| it.id == m.id))
                    .collect();
                self.selected_index = 0;
            }
        }
    }

    fn handle_mouse(&mut self, event: &TuiMouseEvent) -> Option<TuiMouseEventResult> {
        if self.submenu.is_some() {
            return self.submenu.as_mut().and_then(|s| s.handle_mouse(event));
        }
        let search_rows = if self.enable_search { 2 } else { 0 };
        if self.enable_search && event.y == 0 {
            if let Some(input) = &mut self.search_input {
                return input.handle_mouse(event);
            }
            return None;
        }
        if self.enable_search && event.y == 1 {
            return None;
        }
        let row = event.y.saturating_sub(search_rows);
        match event.typ {
            TuiMouseEventType::Wheel => {
                let delta = event.wheel_delta.unwrap_or(0);
                if delta == 0 || self.filtered.is_empty() {
                    return None;
                }
                let before = self.selected_index;
                self.move_selection(if delta > 0 { 1 } else { -1 });
                Some(TuiMouseEventResult {
                    handled: true,
                    render: Some(self.selected_index != before),
                    ..Default::default()
                })
            }
            TuiMouseEventType::Press => {
                if let Some(idx) = self.item_at_row(row) {
                    self.selected_index = idx;
                    return Some(TuiMouseEventResult {
                        handled: true,
                        render: Some(true),
                        ..Default::default()
                    });
                }
                None
            }
            TuiMouseEventType::Click => {
                if let Some(idx) = self.item_at_row(row) {
                    self.selected_index = idx;
                    let ctx = InputContext {
                        kb: self.kb.clone(),
                        request_render: Rc::new(|_| {}),
                    };
                    self.activate_selected(&ctx);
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

    fn invalidate(&mut self) {
        if let Some(sub) = &mut self.submenu {
            sub.invalidate();
        }
    }

    fn is_focused(&self) -> bool {
        self.focused
    }

    fn set_focused(&mut self, focused: bool) {
        self.focused = focused;
        if let Some(input) = &mut self.search_input {
            input.set_focused(focused);
        }
    }

    fn children_mut(&mut self) -> Vec<&mut dyn Component> {
        let mut out: Vec<&mut dyn Component> = Vec::new();
        if let Some(input) = &mut self.search_input {
            out.push(&mut **input);
        }
        if let Some(sub) = &mut self.submenu {
            out.push(&mut **sub);
        }
        out
    }

    fn children_ref(&self) -> Vec<&dyn Component> {
        let mut out: Vec<&dyn Component> = Vec::new();
        if let Some(input) = &self.search_input {
            out.push(&**input);
        }
        if let Some(sub) = &self.submenu {
            out.push(&**sub);
        }
        out
    }
}

impl SettingsList {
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
    use std::cell::RefCell;

    #[test]
    fn cycles_values_on_enter() {
        crate::pi_tui::keys::set_kitty_protocol_active(false);
        let changed: Rc<RefCell<Vec<(String, String)>>> = Rc::new(RefCell::new(vec![]));
        let cloned = changed.clone();
        let mut item = SettingItem::new("mode", "Mode", "a");
        item.values = vec!["a".into(), "b".into(), "c".into()];
        let kb = Rc::new(KeybindingsManager::new());
        let mut list = SettingsList::new(
            vec![item],
            5,
            SettingsListTheme::default(),
            Rc::new(move |id, v| cloned.borrow_mut().push((id.to_string(), v.to_string()))),
            Rc::new(|| {}),
            false,
            kb.clone(),
        );
        let lines = list.render(40);
        assert!(lines.iter().any(|l| l.contains("Mode")), "{lines:?}");
        assert!(lines.iter().any(|l| l.contains("to change")), "{lines:?}");
        let ctx = InputContext {
            kb: kb.clone(),
            request_render: Rc::new(|_| {}),
        };
        list.handle_input("\r", &ctx);
        assert_eq!(changed.borrow().len(), 1);
        assert_eq!(changed.borrow()[0].1, "b");
    }
}
