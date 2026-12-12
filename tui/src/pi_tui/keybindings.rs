//! Port de `pi-tui/keybindings.ts`: registro global de ações → teclas.
//!
//! Config do usuário por id substitui os defaults por inteiro
//! (`None` no mapa de config = default; lista vazia = não-vinculado).
//! Conflitos são reportados apenas entre claims do usuário.

use super::keys::matches_key;
use std::collections::HashMap;

#[derive(Debug, Clone, Copy)]
pub struct KeybindingDefinition {
    pub default_keys: &'static [&'static str],
    pub description: &'static str,
}

pub fn tui_keybindings() -> Vec<(&'static str, KeybindingDefinition)> {
    vec![
        (
            "tui.subagents.open",
            KeybindingDefinition {
                default_keys: &["alt+a"],
                description: "Open subagent picker",
            },
        ),
        (
            "tui.subagents.interrupt",
            KeybindingDefinition {
                default_keys: &["ctrl+c"],
                description: "Interrupt selected subagent",
            },
        ),
        (
            "tui.editor.cursorUp",
            KeybindingDefinition {
                default_keys: &["up"],
                description: "Move cursor up",
            },
        ),
        (
            "tui.editor.cursorDown",
            KeybindingDefinition {
                default_keys: &["down"],
                description: "Move cursor down",
            },
        ),
        (
            "tui.editor.historyPrevious",
            KeybindingDefinition {
                default_keys: &[],
                description: "Select previous prompt history entry",
            },
        ),
        (
            "tui.editor.historyNext",
            KeybindingDefinition {
                default_keys: &[],
                description: "Select next prompt history entry",
            },
        ),
        (
            "tui.editor.cursorLeft",
            KeybindingDefinition {
                default_keys: &["left", "ctrl+b"],
                description: "Move cursor left",
            },
        ),
        (
            "tui.editor.cursorRight",
            KeybindingDefinition {
                default_keys: &["right", "ctrl+f"],
                description: "Move cursor right",
            },
        ),
        (
            "tui.editor.cursorWordLeft",
            KeybindingDefinition {
                default_keys: &["alt+left", "ctrl+left", "alt+b"],
                description: "Move cursor word left",
            },
        ),
        (
            "tui.editor.cursorWordRight",
            KeybindingDefinition {
                default_keys: &["alt+right", "ctrl+right", "alt+f"],
                description: "Move cursor word right",
            },
        ),
        (
            "tui.editor.cursorLineStart",
            KeybindingDefinition {
                default_keys: &["home", "ctrl+a"],
                description: "Move to line start",
            },
        ),
        (
            "tui.editor.cursorLineEnd",
            KeybindingDefinition {
                default_keys: &["end", "ctrl+e"],
                description: "Move to line end",
            },
        ),
        (
            "tui.editor.jumpForward",
            KeybindingDefinition {
                default_keys: &["ctrl+]"],
                description: "Jump forward to character",
            },
        ),
        (
            "tui.editor.jumpBackward",
            KeybindingDefinition {
                default_keys: &["ctrl+alt+]"],
                description: "Jump backward to character",
            },
        ),
        (
            "tui.editor.pageUp",
            KeybindingDefinition {
                default_keys: &["pageUp", "ctrl+pageUp"],
                description: "Page up",
            },
        ),
        (
            "tui.editor.pageDown",
            KeybindingDefinition {
                default_keys: &["pageDown", "ctrl+pageDown"],
                description: "Page down",
            },
        ),
        (
            "tui.editor.deleteCharBackward",
            KeybindingDefinition {
                default_keys: &["backspace"],
                description: "Delete character backward",
            },
        ),
        (
            "tui.editor.deleteCharForward",
            KeybindingDefinition {
                default_keys: &["delete", "ctrl+d"],
                description: "Delete character forward",
            },
        ),
        (
            "tui.editor.deleteWordBackward",
            KeybindingDefinition {
                default_keys: &["ctrl+w", "alt+backspace"],
                description: "Delete word backward",
            },
        ),
        (
            "tui.editor.deleteWordForward",
            KeybindingDefinition {
                default_keys: &["alt+d", "alt+delete"],
                description: "Delete word forward",
            },
        ),
        (
            "tui.editor.deleteToLineStart",
            KeybindingDefinition {
                default_keys: &["ctrl+u"],
                description: "Delete to line start",
            },
        ),
        (
            "tui.editor.deleteToLineEnd",
            KeybindingDefinition {
                default_keys: &["ctrl+k"],
                description: "Delete to line end",
            },
        ),
        (
            "tui.editor.yank",
            KeybindingDefinition {
                default_keys: &["ctrl+y"],
                description: "Yank",
            },
        ),
        (
            "tui.editor.yankPop",
            KeybindingDefinition {
                default_keys: &["alt+y"],
                description: "Yank pop",
            },
        ),
        (
            "tui.editor.undo",
            KeybindingDefinition {
                default_keys: &["ctrl+-"],
                description: "Undo",
            },
        ),
        (
            "tui.input.newLine",
            KeybindingDefinition {
                default_keys: &["shift+enter", "ctrl+j"],
                description: "Insert newline",
            },
        ),
        (
            "tui.input.submit",
            KeybindingDefinition {
                default_keys: &["enter"],
                description: "Submit input",
            },
        ),
        (
            "tui.input.tab",
            KeybindingDefinition {
                default_keys: &["tab"],
                description: "Tab / autocomplete",
            },
        ),
        (
            "tui.input.copy",
            KeybindingDefinition {
                default_keys: &["ctrl+c"],
                description: "Copy selection",
            },
        ),
        (
            "tui.select.up",
            KeybindingDefinition {
                default_keys: &["up"],
                description: "Move selection up",
            },
        ),
        (
            "tui.select.down",
            KeybindingDefinition {
                default_keys: &["down"],
                description: "Move selection down",
            },
        ),
        (
            "tui.select.pageUp",
            KeybindingDefinition {
                default_keys: &["pageUp"],
                description: "Selection page up",
            },
        ),
        (
            "tui.select.pageDown",
            KeybindingDefinition {
                default_keys: &["pageDown"],
                description: "Selection page down",
            },
        ),
        (
            "tui.select.confirm",
            KeybindingDefinition {
                default_keys: &["enter"],
                description: "Confirm selection",
            },
        ),
        (
            "tui.select.cancel",
            KeybindingDefinition {
                default_keys: &["escape", "ctrl+c"],
                description: "Cancel selection",
            },
        ),
        (
            "tui.altScreen.pageUp",
            KeybindingDefinition {
                default_keys: &["pageUp"],
                description: "Scroll viewport up one page",
            },
        ),
        (
            "tui.altScreen.pageDown",
            KeybindingDefinition {
                default_keys: &["pageDown"],
                description: "Scroll viewport down one page",
            },
        ),
        (
            "tui.altScreen.halfPageUp",
            KeybindingDefinition {
                default_keys: &[],
                description: "Scroll viewport up half a page",
            },
        ),
        (
            "tui.altScreen.halfPageDown",
            KeybindingDefinition {
                default_keys: &[],
                description: "Scroll viewport down half a page",
            },
        ),
        (
            "tui.altScreen.lineUp",
            KeybindingDefinition {
                default_keys: &[],
                description: "Scroll viewport up one line",
            },
        ),
        (
            "tui.altScreen.lineDown",
            KeybindingDefinition {
                default_keys: &[],
                description: "Scroll viewport down one line",
            },
        ),
        (
            "tui.altScreen.previousPrompt",
            KeybindingDefinition {
                default_keys: &["ctrl+shift+up", "ctrl+up"],
                description: "Jump to previous semantic prompt",
            },
        ),
        (
            "tui.altScreen.nextPrompt",
            KeybindingDefinition {
                default_keys: &["ctrl+shift+down", "ctrl+down"],
                description: "Jump to next semantic prompt",
            },
        ),
        (
            "tui.altScreen.search",
            KeybindingDefinition {
                default_keys: &["ctrl+f", "ctrl+shift+f"],
                description: "Search the primary scroll view",
            },
        ),
        (
            "tui.altScreen.searchNext",
            KeybindingDefinition {
                default_keys: &["down", "enter", "ctrl+g"],
                description: "Select the next search match",
            },
        ),
        (
            "tui.altScreen.searchPrevious",
            KeybindingDefinition {
                default_keys: &["up", "shift+enter", "ctrl+shift+g"],
                description: "Select the previous search match",
            },
        ),
        (
            "tui.altScreen.searchClose",
            KeybindingDefinition {
                default_keys: &["escape"],
                description: "Close transcript search",
            },
        ),
        (
            "tui.altScreen.top",
            KeybindingDefinition {
                default_keys: &["ctrl+home"],
                description: "Scroll viewport to top",
            },
        ),
        (
            "tui.altScreen.bottom",
            KeybindingDefinition {
                default_keys: &["ctrl+end"],
                description: "Scroll viewport to bottom",
            },
        ),
    ]
}

#[derive(Debug, Clone)]
pub struct KeybindingConflict {
    pub key: String,
    pub action_ids: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct KeybindingsManager {
    definitions: HashMap<String, KeybindingDefinition>,
    /// ids com config do usuário → teclas efetivas (dedupadas, ordem preservada)
    user: HashMap<String, Vec<String>>,
}

impl Default for KeybindingsManager {
    fn default() -> Self {
        Self::new()
    }
}

impl KeybindingsManager {
    pub fn new() -> Self {
        let mut definitions = HashMap::new();
        for (id, def) in tui_keybindings() {
            definitions.insert(id.to_string(), def);
        }
        Self {
            definitions,
            user: HashMap::new(),
        }
    }

    /// Aplica config do usuário (id desconhecido é ignorado, como no TS).
    pub fn apply_config(&mut self, config: HashMap<String, Vec<String>>) {
        let mut deduped: HashMap<String, Vec<String>> = HashMap::new();
        for (id, keys) in config {
            if !self.definitions.contains_key(&id) {
                continue;
            }
            let mut seen: Vec<String> = Vec::new();
            for k in keys {
                if !seen.contains(&k) {
                    seen.push(k);
                }
            }
            deduped.insert(id, seen);
        }
        self.user = deduped;
    }

    pub fn get_keys(&self, id: &str) -> Vec<String> {
        if let Some(keys) = self.user.get(id) {
            return keys.clone();
        }
        match self.definitions.get(id) {
            Some(def) => def.default_keys.iter().map(|s| s.to_string()).collect(),
            None => vec![],
        }
    }

    pub fn matches(&self, data: &str, id: &str) -> bool {
        self.get_keys(id).iter().any(|k| matches_key(data, k))
    }

    pub fn get_conflicts(&self) -> Vec<KeybindingConflict> {
        let mut by_key: HashMap<String, Vec<String>> = HashMap::new();
        for (id, keys) in &self.user {
            for k in keys {
                by_key.entry(k.clone()).or_default().push(id.clone());
            }
        }
        let mut conflicts: Vec<KeybindingConflict> = by_key
            .into_iter()
            .filter(|(_, ids)| ids.len() > 1)
            .map(|(key, mut action_ids)| {
                action_ids.sort();
                KeybindingConflict { key, action_ids }
            })
            .collect();
        conflicts.sort_by(|a, b| a.key.cmp(&b.key));
        conflicts
    }

    /// Espelha `getSelectPageIndex`: ±pageSize clamped, 0 para lista vazia.
    pub fn get_select_page_index(
        &self,
        data: &str,
        selected: usize,
        item_count: usize,
        page_size: usize,
    ) -> Option<usize> {
        if item_count == 0 {
            if self.matches(data, "tui.select.pageUp") || self.matches(data, "tui.select.pageDown")
            {
                return Some(0);
            }
            return None;
        }
        if self.matches(data, "tui.select.pageDown") {
            return Some((selected + page_size).min(item_count - 1));
        }
        if self.matches(data, "tui.select.pageUp") {
            return Some(selected.saturating_sub(page_size));
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_and_override() {
        crate::pi_tui::keys::set_kitty_protocol_active(false);
        let mut kb = KeybindingsManager::new();
        assert!(kb.matches("\x1b[A", "tui.editor.cursorUp"));
        assert!(kb.matches("\x17", "tui.editor.deleteWordBackward")); // ctrl+w
        assert!(!kb.matches("\x1b[A", "tui.editor.historyPrevious")); // sem default
        let mut cfg = HashMap::new();
        cfg.insert(
            "tui.editor.cursorUp".to_string(),
            vec!["ctrl+p".to_string()],
        );
        kb.apply_config(cfg);
        assert!(kb.matches("\x10", "tui.editor.cursorUp")); // ctrl+p
        assert!(!kb.matches("\x1b[A", "tui.editor.cursorUp"));
    }

    #[test]
    fn conflicts_only_user() {
        let mut kb = KeybindingsManager::new();
        // "enter" é default de submit, mas conflito só conta claims do usuário.
        assert!(kb.get_conflicts().is_empty());
        let mut cfg = HashMap::new();
        cfg.insert("tui.input.submit".to_string(), vec!["ctrl+s".to_string()]);
        cfg.insert("tui.select.confirm".to_string(), vec!["ctrl+s".to_string()]);
        kb.apply_config(cfg);
        let conflicts = kb.get_conflicts();
        assert_eq!(conflicts.len(), 1);
        assert_eq!(conflicts[0].key, "ctrl+s");
    }
}
