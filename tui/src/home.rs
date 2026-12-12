//! Port de `tui/src/home.ts`: tela inicial (gravura braille), hints do
//! composer, header de status e picker de modelo (estes últimos de tui.ts).

use crate::backend_client::{ApprovalMode, ModelCatalogItem, SseConnectionStatus};
use crate::format::{
    format_approval_mode_badge, format_model_label, format_visible_width, truncate_width, MakeStyle,
};
use crate::palette;
use crate::pi_tui::tui::{Component, InputContext};
use std::rc::Rc;
use std::time::Instant;

pub const KNIFE_FULL: &[&str] = &[
    "⠰⣶⣤⣤⣀⣀⡀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⣴⣿⠏⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀",
    "⠀⠘⢿⣶⣌⠻⢯⣷⣦⣄⠀⠀⠀⠀⠀⠀⠀⠀⢀⣼⠏⠉⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀",
    "⠀⠀⠀⠙⢿⣷⣤⣀⠉⠛⠿⢦⣀⠀⠀⠀⣠⢾⠟⠁⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀",
    "⠀⠀⠀⠀⠀⠈⠙⠻⢿⣶⣤⣼⣫⣷⣤⣾⣷⠓⠁⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀",
    "⠀⠀⠀⠀⠀⠀⠀⠀⠀⠈⠙⢻⣿⣿⣿⣿⣯⣗⣶⣤⣄⣀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀",
    "⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠐⢹⡿⠿⣫⣶⣾⣯⣿⣟⢿⣽⣓⠶⢤⣀⡀⠀⠀⠀⠀⠀⠀⠀⠀",
    "⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠈⠁⠒⠩⡻⣿⣿⣿⣿⣿⣽⣟⣶⢦⣭⣷⣦⣤⣀⠀⠀⠀⠀",
    "⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠈⠈⠉⠛⠻⠿⣿⣿⣿⣿⣿⣿⣿⡽⣻⢿⣷⣆⠀",
    "⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠈⠀⠊⠉⠛⠻⠿⢯⣞⣵⣿⣉⣻⠧",
    "⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠐⠬⡻⠛⠛⠿⠁",
];

pub const KNIFE_SMALL: &[&str] = &[
    "⠲⣶⢦⣤⣀⠀⠀⠀⠀⠀⢀⡾⠃⠀⠀⠀⠀⠀⠀⠀",
    "⠀⠙⠷⣬⡉⠳⣦⡀⢀⣴⠟⠀⠀⠀⠀⠀⠀⠀⠀⠀",
    "⠀⠀⠀⠈⠙⠳⢿⣿⣿⣯⣄⣀⠀⠀⠀⠀⠀⠀⠀⠀",
    "⠀⠀⠀⠀⠀⠀⠀⠛⠻⢿⣿⣿⣿⣵⣲⣄⣀⠀⠀⠀",
    "⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠙⠛⠿⣿⣿⣿⣿⣿⣶⡄",
    "⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠈⠉⠛⠿⠷⠏",
];

#[derive(Debug, Clone)]
pub struct HomeScreenState {
    pub cwd: String,
    pub git_branch: Option<String>,
    pub session_id: String,
    pub model: String,
    pub approval_mode: ApprovalMode,
    pub backend_url: String,
}

fn center(text: &str, width: usize) -> String {
    let text_width = format_visible_width(text);
    if text_width >= width {
        return truncate_width(text, width as i32, "…");
    }
    let left = (width - text_width) / 2;
    format!("{}{}", " ".repeat(left), text)
}

pub fn shorten_path(path: &str, max_width: usize) -> String {
    if path.chars().count() <= max_width {
        return path.to_string();
    }
    if max_width <= 1 {
        return "…".to_string();
    }
    let keep = max_width - 1;
    let skip = path.chars().count() - keep;
    let tail: String = path.chars().skip(skip).collect();
    format!("…{}", tail)
}

pub fn approval_label(mode: ApprovalMode) -> String {
    match mode {
        ApprovalMode::AcceptEdits => "Accept Edits".to_string(),
        ApprovalMode::Yolo => "YOLO".to_string(),
        ApprovalMode::Normal => "Normal".to_string(),
    }
}

fn art_for(width: usize, rows: usize) -> Option<&'static [&'static str]> {
    if rows >= 22 && width >= KNIFE_FULL[0].chars().count() + 6 {
        return Some(KNIFE_FULL);
    }
    if rows >= 16 && width >= KNIFE_SMALL[0].chars().count() + 4 {
        return Some(KNIFE_SMALL);
    }
    None
}

pub fn render_home_screen(
    state: &HomeScreenState,
    width: usize,
    rows: usize,
    color: bool,
    reveal: Option<usize>,
) -> Vec<String> {
    let width = width.max(1);
    let ink = |t: &str| palette::fg("ink", t, color);
    let accent = |t: &str| palette::fg("warm", t, color);
    let muted = |t: &str| palette::fg("muted", t, color);
    let subtle = |t: &str| palette::dim(&palette::fg("dim", t, color), color);

    let mut lines: Vec<String> = vec![String::new()];
    if let Some(art) = art_for(width, rows) {
        let reveal = reveal.unwrap_or(art.len());
        for (idx, art_line) in art.iter().enumerate() {
            if idx < reveal {
                let styled = if idx + 1 == reveal && reveal < art.len() {
                    // Última linha revelada (borda da revelação) em destaque.
                    palette::bold(&accent(art_line), color)
                } else {
                    accent(art_line)
                };
                lines.push(center(&styled, width));
            } else {
                lines.push(String::new());
            }
        }
        lines.push(String::new());
    }
    lines.push(center(&palette::bold(&accent("Novidia"), color), width));
    if width >= 42 {
        lines.push(center(&muted("A pocketknife for local AI."), width));
    }
    lines.push(String::new());
    if width >= 34 {
        lines.push(center(&ink("What should we build today?"), width));
    }
    lines.push(String::new());
    if width >= 36 {
        let branch = match &state.git_branch {
            Some(b) if !b.is_empty() => format!(" ({})", b),
            _ => String::new(),
        };
        let meta = format!(
            "{}{}  ·  {}  ·  {}",
            shorten_path(&state.cwd, (width as i32 - 30).max(20) as usize),
            branch,
            format_model_label(&state.model),
            approval_label(state.approval_mode)
        );
        lines.push(center(&subtle(&meta), width));
        lines.push(center(
            &subtle("/help commands   ·   Shift+Tab mode   ·   Ctrl+M model"),
            width,
        ));
    }
    lines.push(String::new());
    lines
}

pub struct HomeView {
    get_state: Rc<dyn Fn() -> HomeScreenState>,
    get_rows: Rc<dyn Fn() -> usize>,
    color: bool,
    reduced_motion: bool,
    reveal: usize,
    started_at: Option<Instant>,
    stopped: bool,
}

impl HomeView {
    pub fn new(
        get_state: Rc<dyn Fn() -> HomeScreenState>,
        get_rows: Rc<dyn Fn() -> usize>,
        color: bool,
        reduced_motion: bool,
    ) -> Self {
        let total = KNIFE_FULL.len();
        Self {
            get_state,
            get_rows,
            color,
            reduced_motion,
            reveal: if reduced_motion { total } else { 1 },
            started_at: if reduced_motion {
                None
            } else {
                Some(Instant::now())
            },
            stopped: reduced_motion,
        }
    }

    pub fn stop(&mut self) {
        self.stopped = true;
        self.started_at = None;
    }

    pub fn reveal(&self) -> usize {
        self.reveal
    }
}

impl Component for HomeView {
    fn render(&mut self, width: usize) -> Vec<String> {
        let state = (self.get_state)();
        let reveal = if self.reduced_motion {
            None
        } else {
            Some(self.reveal)
        };
        render_home_screen(&state, width, (self.get_rows)(), self.color, reveal)
    }

    fn invalidate(&mut self) {}

    fn tick(&mut self, now: Instant, _ctx: &InputContext) -> bool {
        if self.stopped {
            return false;
        }
        let Some(started) = self.started_at else {
            return false;
        };
        let intervals = (now.duration_since(started).as_millis() / 42) as usize;
        let next = (1 + intervals).min(KNIFE_FULL.len());
        if next != self.reveal {
            self.reveal = next;
            if self.reveal >= KNIFE_FULL.len() {
                self.stopped = true;
            }
            return true;
        }
        false
    }
}

pub struct ComposerHintsOptions {
    pub model: String,
    pub approval_mode: ApprovalMode,
    pub running: bool,
    pub resumable: bool,
    pub image_count: usize,
    pub width: usize,
    pub color: bool,
}

pub fn render_composer_hints(options: &ComposerHintsOptions) -> String {
    let color = options.color;
    let has_images = options.image_count > 0;
    let left_plain = if has_images {
        format!("{} PNG · Esc remover", options.image_count)
    } else {
        format!(
            "{}  ·  {}",
            format_model_label(&options.model),
            approval_label(options.approval_mode)
        )
    };
    let mut right_plain = if options.running {
        "Esc cancela  ·  aguarde".to_string()
    } else if options.resumable {
        "⏎ enviar  ·  Ctrl+R reenviar".to_string()
    } else {
        "⏎ enviar  ·  ⇧⏎ nova linha".to_string()
    };
    let width = options.width;
    let subagents_hint = "  ·  Alt+A subagentes";
    if left_plain.chars().count() + right_plain.chars().count() + subagents_hint.chars().count() + 2
        <= width
    {
        right_plain.push_str(subagents_hint);
    }
    if left_plain.chars().count() + right_plain.chars().count() + 2 > width {
        let truncated = truncate_width(&left_plain, width as i32, "…");
        return if has_images {
            palette::fg("warm", &truncated, color)
        } else {
            palette::fg("muted", &truncated, color)
        };
    }
    let gap = width - left_plain.chars().count() - right_plain.chars().count();
    let left = if has_images {
        palette::fg("warm", &left_plain, color)
    } else {
        palette::fg("muted", &left_plain, color)
    };
    format!(
        "{}{}{}",
        left,
        " ".repeat(gap),
        palette::dim(&right_plain, color)
    )
}

pub struct StatusHeaderData {
    pub project_name: String,
    pub git_branch: Option<String>,
    pub model: String,
    pub approval_mode: ApprovalMode,
    pub sse_status: SseConnectionStatus,
    pub running: bool,
    pub plan_mode: bool,
    pub color: Option<bool>,
    pub shine_column: Option<usize>,
    pub width: Option<usize>,
}

pub fn render_status_header(data: &StatusHeaderData) -> String {
    let color = data.color.unwrap_or_else(crate::palette::is_stdout_tty);
    let style = MakeStyle::new(color);
    let dot = match data.sse_status {
        SseConnectionStatus::Connected => palette::fg("accent", "●", color),
        SseConnectionStatus::Reconnecting | SseConnectionStatus::Connecting => {
            palette::fg("muted", "◐", color)
        }
        SseConnectionStatus::Disconnected => palette::fg("dim", "○", color),
    };
    let mut brand = String::new();
    for (idx, letter) in "Novidia".chars().enumerate() {
        let token = if data.shine_column == Some(idx) {
            "ink"
        } else {
            "warm"
        };
        brand.push_str(&palette::bold(
            &palette::fg(token, &letter.to_string(), color),
            color,
        ));
    }
    let project = palette::bold(&palette::fg("ink", &data.project_name, color), color);
    let branch = match &data.git_branch {
        Some(b) if !b.is_empty() => palette::fg("dim", &format!(" ({})", b), color),
        _ => String::new(),
    };
    let model = palette::fg("muted", &format_model_label(&data.model), color);
    let mode_badge = format_approval_mode_badge(data.approval_mode, &style);
    let plan_badge = if data.plan_mode {
        "\x1b[34m[Plan]\x1b[39m".to_string()
    } else {
        String::new()
    };
    let run_badge = if data.running {
        palette::fg("muted", "⟳ running", color)
    } else {
        String::new()
    };
    let line = format!(
        "{} {}  {}{}  ·  {}  {}{}{}",
        dot, brand, project, branch, model, mode_badge, plan_badge, run_badge
    );
    match data.width {
        Some(w) => truncate_width(&line, w as i32, "…"),
        None => line,
    }
}

pub fn render_model_picker(
    models: &[ModelCatalogItem],
    selected_index: usize,
    active_model: &str,
    color: bool,
    max_visible: usize,
) -> Vec<String> {
    let header = format!(
        "{}{}",
        palette::bold(&palette::fg("warm", "Select Model", color), color),
        palette::dim("  (↑/↓ move, Enter select, Esc cancel)", color)
    );
    let mut lines = vec![header];
    if models.is_empty() {
        return lines;
    }
    let max_visible = max_visible.max(1);
    let start = selected_index
        .saturating_sub(max_visible / 2)
        .min(models.len().saturating_sub(max_visible));
    let end = (start + max_visible).min(models.len());
    for (idx, model) in models.iter().enumerate().take(end).skip(start) {
        let selected = idx == selected_index;
        let pointer = if selected {
            palette::fg("accent", "❯", color)
        } else {
            " ".to_string()
        };
        let label_raw = format_model_label(&model.id);
        let padded = format!(
            "{}{}",
            label_raw,
            " ".repeat(14usize.saturating_sub(label_raw.chars().count()))
        );
        let label = format!("{} {}", padded, palette::dim(&model.id, color));
        let label = if selected {
            palette::bold(&label, color)
        } else {
            label
        };
        let active = if model.id == active_model {
            palette::fg("success", " ✓", color)
        } else {
            String::new()
        };
        lines.push(format!("  {} [{}] {}{}", pointer, idx + 1, label, active));
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_state() -> HomeScreenState {
        HomeScreenState {
            cwd: "/home/u/proj".into(),
            git_branch: Some("main".into()),
            session_id: "s1".into(),
            model: "orchestrator".into(),
            approval_mode: ApprovalMode::Normal,
            backend_url: "http://127.0.0.1:8788".into(),
        }
    }

    #[test]
    fn home_screen_layout() {
        let lines = render_home_screen(&test_state(), 80, 30, false, None);
        let joined = lines.join("\n");
        assert!(joined.contains("Novidia"), "{joined:?}");
        assert!(joined.contains("A pocketknife for local AI."), "{joined:?}");
        assert!(joined.contains("What should we build today?"), "{joined:?}");
        assert!(joined.contains("(main)"), "{joined:?}");
        assert!(lines.iter().any(|l| l.contains("⠰")), "{joined:?}");
        let narrow = render_home_screen(&test_state(), 20, 10, false, None);
        assert!(!narrow.join("\n").contains("pocketknife"));
    }

    #[test]
    fn status_header_and_hints() {
        let header = render_status_header(&StatusHeaderData {
            project_name: "proj".into(),
            git_branch: Some("dev".into()),
            model: "glm".into(),
            approval_mode: ApprovalMode::Yolo,
            sse_status: SseConnectionStatus::Connected,
            running: true,
            plan_mode: true,
            color: Some(false),
            shine_column: None,
            width: None,
        });
        assert!(header.contains("proj (dev)"), "{header:?}");
        assert!(header.contains("[Plan]"), "{header:?}");
        assert!(header.contains("⟳ running"), "{header:?}");
        let hints = render_composer_hints(&ComposerHintsOptions {
            model: "orchestrator".into(),
            approval_mode: ApprovalMode::Normal,
            running: false,
            resumable: false,
            image_count: 0,
            width: 60,
            color: false,
        });
        assert!(hints.contains("⏎ enviar"), "{hints:?}");
        assert_eq!(hints.chars().count(), 60);
        let hints = render_composer_hints(&ComposerHintsOptions {
            model: "orchestrator".into(),
            approval_mode: ApprovalMode::Normal,
            running: false,
            resumable: true,
            image_count: 0,
            width: 60,
            color: false,
        });
        assert!(hints.contains("Ctrl+R reenviar"), "{hints:?}");
    }
}
