//! Port de `pi-tui/editor-component.ts`: interface para editors customizáveis.

use crate::pi_tui::tui::Component;
use serde_json::Value;

pub trait EditorComponent: Component {
    fn get_text(&self) -> String;
    fn set_text(&mut self, text: &str);
    fn on_submit(&self) -> Option<String> {
        None
    }
    fn add_to_history(&mut self, _text: &str) {}
    fn insert_text_at_cursor(&mut self, _text: &str) {}
    fn get_expanded_text(&self) -> Option<String> {
        None
    }
    fn set_padding_x(&mut self, _padding_x: usize) {}
    fn set_autocomplete_max_visible(&mut self, _max_visible: usize) {}
    fn set_autocomplete_provider(&mut self, _provider: Option<Value>) {}
}

impl super::components::editor::Editor {
    // Acessores estruturais espelham a interface TS (o host usa o tipo concreto).
}
