//! Port de `pi-tui/tui-alt-screen.ts`: fullscreen com alt-screen, viewport
//! rolável (scroll/busca), diff sincronizado, mouse completo e overlays.

use super::alt_screen_search::{
    get_alt_screen_search_match_key, AltScreenSearchComponent, AltScreenSearchIndex,
    AltScreenSearchMatch, SearchNavStyleFn,
};
use super::components::alt_screen_flash::AltScreenFlashContainer;
use super::components::ThemeFn;
use super::keybindings::KeybindingsManager;
use super::keys::is_key_release;
use super::layout::{render_layout_frame, LayoutCtx, ScrollInfo};
use super::terminal::{Terminal, TerminalEvent};
use super::terminal_colors::parse_terminal_color_scheme_report;
use super::terminal_image::{self, ImageProtocol};
use super::tui::{
    InputListenerResult, OverlayOptions, Shared, TuiCore, TuiMouseButton, TuiMouseDispatchTarget,
    TuiMouseEvent, TuiMouseEventResult, TuiMouseEventType, CURSOR_MARKER, SEGMENT_RESET,
};
use super::utils;
use super::wheel_scroll::{WheelScrollAccelerator, WheelScrollLines};
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use unicode_segmentation::UnicodeSegmentation;

pub const ENTER_ALT_SCREEN: &str = "\x1b[?1049h";
pub const EXIT_ALT_SCREEN: &str = "\x1b[?1049l";
pub const DISABLE_AUTOWRAP: &str = "\x1b[?7l";
pub const ENABLE_AUTOWRAP: &str = "\x1b[?7h";
pub const ENABLE_BUTTON_MOTION_MOUSE: &str = "\x1b[?1000h\x1b[?1002h\x1b[?1004h\x1b[?1006h";
pub const ENABLE_ALL_MOTION_MOUSE: &str = "\x1b[?1000h\x1b[?1002h\x1b[?1003h\x1b[?1004h\x1b[?1006h";
pub const DISABLE_MOUSE: &str = "\x1b[?1006l\x1b[?1004l\x1b[?1003l\x1b[?1002l\x1b[?1000l";
pub const FOCUS_IN: &str = "\x1b[I";
pub const FOCUS_OUT: &str = "\x1b[O";
pub const BEGIN_SYNCHRONIZED_OUTPUT: &str = "\x1b[?2026h";
pub const END_SYNCHRONIZED_OUTPUT: &str = "\x1b[?2026l";
pub const PAGE_SCROLL_OVERLAP: usize = 4;
pub const ALT_WHEEL_SCROLL_MULTIPLIER: i32 = 5;
pub const DOUBLE_CLICK_INTERVAL_MS: u64 = 500;
pub const MAX_LAYOUT_EFFECT_PASSES: usize = 10;
pub const COPY_ERROR_FLASH_DURATION_MS: u64 = 5000;

pub type OpenUrlFn = Rc<dyn Fn(&str)>;
pub type CopySelectionFn = Rc<dyn Fn(&str) -> Result<bool, String>>;

pub struct TuiAltScreenOptions {
    pub wheel_scroll_lines: WheelScrollLines,
    pub mouse: bool,
    pub refocus_mouse_guard_ms: u64,
    pub search_match_style: ThemeFn,
    pub search_current_match_style: ThemeFn,
    pub search_navigation_button_style: SearchNavStyleFn,
    pub scroll_to_end_indicator: Option<Rc<dyn Fn() -> String>>,
    pub open_url: Option<OpenUrlFn>,
    pub on_right_click_paste: Option<Rc<dyn Fn()>>,
    pub copy_on_select: bool,
    pub copy_selection: Option<CopySelectionFn>,
    pub preserve_screen: bool,
}

impl Default for TuiAltScreenOptions {
    fn default() -> Self {
        Self {
            wheel_scroll_lines: WheelScrollLines::Fixed(1),
            mouse: true,
            refocus_mouse_guard_ms: 0,
            search_match_style: Rc::new(|t: &str| format!("\x1b[4m{}\x1b[24m", t)),
            search_current_match_style: Rc::new(|t: &str| format!("\x1b[1;7m{}\x1b[22;27m", t)),
            search_navigation_button_style: Rc::new(|t: &str, _| t.to_string()),
            scroll_to_end_indicator: None,
            open_url: None,
            on_right_click_paste: None,
            copy_on_select: true,
            copy_selection: None,
            preserve_screen: false,
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum SearchMode {
    Query,
    Retain,
    Next,
    Previous,
}

struct SearchState {
    overlay_id: usize,
    handle: Rc<RefCell<AltScreenSearchComponent>>,
    index: AltScreenSearchIndex,
    matches: Vec<AltScreenSearchMatch>,
    selected: Option<usize>,
    anchor_row: usize,
    last_query: String,
    last_corpus: Vec<String>,
}

#[derive(Clone, Copy, PartialEq)]
enum SelGranularity {
    Char,
    Word,
    Line,
}

#[derive(Clone, Copy)]
struct SelPoint {
    row: usize,
    col: usize,
}

struct SelectionState {
    anchor: SelPoint,
    focus: SelPoint,
    granularity: SelGranularity,
    anchor_word: Option<(usize, usize, usize)>, // row,start,end
    dragging: bool,
    last_pointer: (usize, usize),
    last_autoscroll: Instant,
}

struct PressInfo {
    target: Option<TuiMouseDispatchTarget>,
    x: usize,
    y: usize,
    moved: bool,
}

#[derive(Clone)]
struct ScrollbarDrag {
    scroll_id: usize,
    grab_offset: i32,
}

struct ClickHistory {
    at: Instant,
    row: usize,
    word_start: usize,
    word_end: usize,
    count: u32,
}

pub struct TuiAltScreen {
    pub core: TuiCore,
    terminal: Box<dyn Terminal>,
    options: TuiAltScreenOptions,

    alt_active: bool,
    previous_screen: Vec<String>,
    previous_width: usize,
    previous_height: usize,
    current_frame: Option<LayoutCtx>,
    has_rendered: bool,

    implicit_scroll_top: usize,
    implicit_following: bool,
    implicit_content_lines: Vec<String>,

    wheel: WheelScrollAccelerator,
    flashes: AltScreenFlashContainer,
    search: Option<SearchState>,
    search_query_slot: Rc<RefCell<String>>,
    search_nav_slot: Rc<RefCell<Option<i32>>>,
    selection: Option<SelectionState>,
    mouse_capture: Option<TuiMouseDispatchTarget>,
    press_info: Option<PressInfo>,
    scrollbar_drag: Option<ScrollbarDrag>,
    click_history: Option<ClickHistory>,
    indicator_rect: Option<(usize, usize, usize, usize)>,
    refocus_guard_until: Option<Instant>,

    notifications_enabled: bool,
    pub tick_callback: Option<Rc<dyn Fn()>>,
    quit_flag: Option<std::sync::Arc<AtomicBool>>,
    started: bool,
}

use super::tui::Component;

impl TuiAltScreen {
    pub fn new(
        terminal: Box<dyn Terminal>,
        kb: Rc<KeybindingsManager>,
        options: TuiAltScreenOptions,
    ) -> Self {
        let wheel = WheelScrollAccelerator::new(options.wheel_scroll_lines);
        Self {
            core: TuiCore::new(kb),
            terminal,
            options,
            alt_active: false,
            previous_screen: Vec::new(),
            previous_width: 0,
            previous_height: 0,
            current_frame: None,
            has_rendered: false,
            implicit_scroll_top: 0,
            implicit_following: true,
            implicit_content_lines: Vec::new(),
            wheel,
            flashes: AltScreenFlashContainer::new(),
            search: None,
            search_query_slot: Rc::new(RefCell::new(String::new())),
            search_nav_slot: Rc::new(RefCell::new(None)),
            selection: None,
            mouse_capture: None,
            press_info: None,
            scrollbar_drag: None,
            click_history: None,
            indicator_rect: None,
            refocus_guard_until: None,
            notifications_enabled: false,
            tick_callback: None,
            quit_flag: None,
            started: false,
        }
    }

    pub fn terminal(&mut self) -> &mut dyn Terminal {
        &mut *self.terminal
    }

    pub fn columns(&self) -> usize {
        self.terminal.columns()
    }

    pub fn rows(&self) -> usize {
        self.terminal.rows()
    }

    pub fn set_tick_callback(&mut self, cb: Rc<dyn Fn()>) {
        self.tick_callback = Some(cb);
    }

    pub fn set_quit_flag(&mut self, flag: std::sync::Arc<AtomicBool>) {
        self.quit_flag = Some(flag);
    }

    pub fn is_quit_requested(&self) -> bool {
        self.quit_flag
            .as_ref()
            .is_some_and(|f| f.load(Ordering::Relaxed))
    }

    pub fn add_child(&mut self, child: Box<dyn Component>) {
        self.core.add_child(child);
    }

    pub fn add_input_listener(&mut self, listener: Rc<dyn Fn(&str) -> InputListenerResult>) {
        self.core.add_input_listener(listener);
    }

    pub fn set_focus(&mut self, id: Option<usize>) {
        self.core.set_focus(id);
    }

    pub fn set_layout_root(&mut self, root: Box<dyn Component>) {
        self.core.layout_root = Some(root);
        self.current_frame = None;
    }

    pub fn set_terminal_color_scheme_notifications(&mut self, enabled: bool) {
        self.notifications_enabled = enabled;
    }

    pub fn get_screen_lines(&self) -> Vec<String> {
        self.previous_screen.clone()
    }

    pub fn flash(&mut self, message: &str) {
        self.flashes.flash(message);
        self.core.request_render(false);
    }

    pub fn flash_with_duration(&mut self, message: &str, duration_ms: u64) {
        self.flashes.flash_with_duration(message, duration_ms);
        self.core.request_render(false);
    }

    pub fn query_terminal_colors(&mut self) {
        let mut q = String::from("\x1b]10;?\x07\x1b]11;?\x07");
        for i in 0..16 {
            q.push_str(&format!("\x1b]4;{};?\x07", i));
        }
        q.push_str("\x1b[c");
        self.core.register_color_query();
        self.terminal.write(&q);
    }

    // -- lifecycle ---------------------------------------------------------------

    pub fn mouse_sequence(&self) -> &'static str {
        if !self.options.mouse {
            return "";
        }
        let multiplexer = std::env::var_os("TMUX").is_some()
            || std::env::var_os("ZELLIJ").is_some()
            || std::env::var_os("STY").is_some()
            || std::env::var("TERM")
                .is_ok_and(|t| t.starts_with("tmux") || t.starts_with("screen"));
        if multiplexer {
            ENABLE_BUTTON_MOTION_MOUSE
        } else {
            ENABLE_ALL_MOTION_MOUSE
        }
    }

    fn before_terminal_start(&mut self) {
        self.selection = None;
        self.scrollbar_drag = None;
        self.flashes.dispose();
        self.previous_screen.clear();
        self.previous_width = 0;
        self.previous_height = 0;
        self.has_rendered = false;
        self.alt_active = true;
        let seq = format!(
            "{}{}{}\x1b[2J\x1b[H\x1b[?25l",
            ENTER_ALT_SCREEN,
            DISABLE_AUTOWRAP,
            self.mouse_sequence()
        );
        self.terminal.write(&seq);
    }

    fn before_terminal_stop(&mut self) {
        self.close_search();
        let mut seq = String::from(BEGIN_SYNCHRONIZED_OUTPUT);
        if terminal_image::get_capabilities().images == Some(ImageProtocol::Kitty) {
            seq.push_str(&terminal_image::delete_all_kitty_images());
        }
        if self.options.mouse {
            seq.push_str(DISABLE_MOUSE);
        }
        seq.push_str(ENABLE_AUTOWRAP);
        seq.push_str(END_SYNCHRONIZED_OUTPUT);
        self.terminal.write(&seq);
    }

    fn after_terminal_stop(&mut self) {
        if self.options.preserve_screen {
            self.terminal.write(&format!(
                "{}{}{}{}{}",
                BEGIN_SYNCHRONIZED_OUTPUT,
                EXIT_ALT_SCREEN,
                "\x1b[?25h",
                END_SYNCHRONIZED_OUTPUT,
                ""
            ));
            self.alt_active = false;
            return;
        }
        let width = self.previous_width.max(1);
        let mut seq = String::from(BEGIN_SYNCHRONIZED_OUTPUT);
        seq.push_str(EXIT_ALT_SCREEN);
        seq.push_str(DISABLE_AUTOWRAP);
        for line in &self.previous_screen {
            let stripped = strip_osc133_zone_prefix(line);
            let processed = apply_line_resets_line(&stripped, width);
            seq.push_str("\r\n\r\x1b[2K");
            seq.push_str(&processed);
        }
        seq.push_str("\x1b[0m");
        seq.push_str(ENABLE_AUTOWRAP);
        seq.push_str("\r\n\x1b[?25h");
        seq.push_str(END_SYNCHRONIZED_OUTPUT);
        self.terminal.write(&seq);
        self.alt_active = false;
    }

    pub fn get_exit_restore_prefix(&self) -> String {
        let mut out = String::from(END_SYNCHRONIZED_OUTPUT);
        if self.options.mouse {
            out.push_str(DISABLE_MOUSE);
        }
        out.push_str(ENABLE_AUTOWRAP);
        if self.notifications_enabled {
            out.push_str("\x1b[?2031l");
        }
        out.push_str("\x1b[?25h");
        out
    }

    pub fn get_exit_restore_suffix(&self) -> String {
        if self.alt_active {
            format!("{}{}", EXIT_ALT_SCREEN, "\x1b[?25h")
        } else {
            String::new()
        }
    }

    /// Equivalente a TuiBase.start + loop (bloqueante até stop/quit).
    pub fn run(&mut self) {
        if self.core.is_stopped() && self.started {
            return;
        }
        self.before_terminal_start();
        self.terminal.start();
        self.terminal.hide_cursor();
        if self.notifications_enabled {
            self.terminal.write("\x1b[?2031h");
        }
        if terminal_image::get_capabilities().images.is_some() {
            self.terminal.write("\x1b[16t");
        }
        self.core.set_stopped(false);
        self.started = true;
        self.core.request_render(false);

        loop {
            if self.is_quit_requested() || self.core.is_stopped() {
                break;
            }
            let mut had_input = false;
            match self.terminal.poll_event(Duration::from_millis(8)) {
                Some(TerminalEvent::Input(data)) => {
                    self.handle_raw_input(&data);
                    had_input = true;
                }
                Some(TerminalEvent::Resize) => {
                    self.core.request_render(false);
                }
                None => {}
            }
            let nav_taken = self.search_nav_slot.borrow_mut().take();
            if let Some(nav) = nav_taken {
                let mode = if nav > 0 {
                    SearchMode::Next
                } else {
                    SearchMode::Previous
                };
                self.refresh_search(mode);
                self.core.request_render(false);
            }
            let now = Instant::now();
            if self.tick_tree(now) {
                self.core.request_render(false);
            }
            if had_input {
                self.core.content_changed = true;
                self.core.render_requested = true;
            }
            if self.flashes.tick(now) {
                self.core.request_render(false);
            }
            self.autoscroll_selection(now);
            if let Some(cb) = &self.tick_callback {
                cb();
            }
            self.core.sync_render_flags();
            if let Some(focus) = self.core.render_flags.take_focus() {
                self.core.set_focus(focus);
            }
            if self.core.render_requested {
                let due = self.core.force_render_requested
                    || had_input
                    || self
                        .core
                        .last_render_at
                        .is_none_or(|t| t.elapsed() >= Duration::from_millis(16));
                if due {
                    if self.core.force_render_requested {
                        self.previous_screen.clear();
                        self.previous_width = 0;
                        self.previous_height = 0;
                    }
                    self.do_render();
                    self.core.last_render_at = Some(Instant::now());
                }
            }
            if self.is_quit_requested() {
                break;
            }
        }
        self.stop();
    }

    pub fn start(&mut self) {
        self.before_terminal_start();
        self.terminal.start();
        self.terminal.hide_cursor();
        if self.notifications_enabled {
            self.terminal.write("\x1b[?2031h");
        }
        if terminal_image::get_capabilities().images.is_some() {
            self.terminal.write("\x1b[16t");
        }
        self.core.set_stopped(false);
        self.started = true;
        self.core.request_render(false);
    }

    pub fn stop(&mut self) {
        if self.core.is_stopped() {
            return;
        }
        self.core.set_stopped(true);
        if self.notifications_enabled {
            self.terminal.write("\x1b[?2031l");
        }
        self.before_terminal_stop();
        self.terminal.show_cursor();
        self.terminal.stop();
        self.after_terminal_stop();
        self.started = false;
    }

    pub fn render_now(&mut self, force: bool) {
        if force {
            self.previous_screen.clear();
            self.previous_width = 0;
            self.previous_height = 0;
            self.core.full_redraws += 1;
        }
        self.core.content_changed = true;
        self.do_render();
        self.core.last_render_at = Some(Instant::now());
    }

    pub fn process_input_now(&mut self, data: &str) {
        self.handle_raw_input(data);
        self.do_render();
        self.core.last_render_at = Some(Instant::now());
    }

    fn tick_tree(&mut self, now: Instant) -> bool {
        let _ctx = self.core.input_context();
        let mut dirty = false;
        // tick da raiz é feito por core.tick_children.
        dirty |= self.core.tick_children(now);
        dirty
    }

    // -- input pipeline -------------------------------------------------------------

    fn handle_raw_input(&mut self, data: &str) {
        if self.core.consume_terminal_color_response(data) {
            return;
        }
        if let Some(scheme) = parse_terminal_color_scheme_report(data) {
            if let Some(cb) = &self.core.on_terminal_color_scheme_change {
                cb(scheme);
            }
            return;
        }
        if let Some((w, h)) = parse_cell_size_response(data) {
            terminal_image::set_cell_dimensions(w, h);
            self.core.invalidate_all();
            self.core.request_render(false);
            return;
        }
        if self.viewport_handle_input(data) {
            return;
        }
        let mut current = data.to_string();
        for listener in self.core.listeners.clone() {
            match listener(&current) {
                InputListenerResult::Consume => return,
                InputListenerResult::Rewrite(next) => current = next,
                InputListenerResult::Pass => {}
            }
        }
        let delivered = self.core.deliver_to_focused(&current);
        if delivered {
            self.core.content_changed = true;
        }
    }

    fn viewport_handle_input(&mut self, data: &str) -> bool {
        if data == FOCUS_OUT {
            let had_selection = self
                .selection
                .as_ref()
                .is_some_and(|s| self.selection_has_text(s));
            self.mouse_capture = None;
            self.press_info = None;
            self.scrollbar_drag = None;
            if let Some(s) = &mut self.selection {
                s.dragging = false;
            }
            if had_selection {
                self.core.request_render(false);
            }
            return false;
        }
        if data == FOCUS_IN {
            if self.options.refocus_mouse_guard_ms > 0 {
                self.refocus_guard_until = Some(
                    Instant::now() + Duration::from_millis(self.options.refocus_mouse_guard_ms),
                );
            }
            return false;
        }
        if let Some(parsed) = parse_mouse_sequence(data) {
            if let Some(dir) = parsed.wheel_dir() {
                self.handle_wheel(parsed, dir);
                return true;
            }
            self.handle_mouse_parsed(parsed);
            return true;
        }
        if is_mouse_sequence(data) {
            return true;
        }

        let search_focused = self.search_overlay_focused();
        if self.core.kb.matches(data, "tui.altScreen.search")
            && (self.search.is_some() || self.has_searchable_scroll_view())
        {
            if !is_key_release(data) {
                if self.search.is_some() {
                    self.close_search();
                } else {
                    self.open_search(None);
                }
            }
            return true;
        }
        if search_focused {
            if self.core.kb.matches(data, "tui.altScreen.searchNext") {
                if !is_key_release(data) {
                    self.refresh_search(SearchMode::Next);
                }
                return true;
            }
            if self.core.kb.matches(data, "tui.altScreen.searchPrevious") {
                if !is_key_release(data) {
                    self.refresh_search(SearchMode::Previous);
                }
                return true;
            }
            if self.core.kb.matches(data, "tui.altScreen.searchClose") {
                if !is_key_release(data) {
                    self.close_search();
                }
                return true;
            }
        }
        if self.core.focused_captures_viewport_input()
            || (self.core.focused_is_overlay() && !search_focused)
        {
            return false;
        }
        if !self.primary_can_scroll() {
            return false;
        }
        let kb = self.core.kb.clone();
        let release = is_key_release(data);
        let vh = self.primary_viewport_height();
        let act = |matched: bool| matched;
        if act(kb.matches(data, "tui.altScreen.pageUp")) {
            if !release {
                let amount = vh.saturating_sub(PAGE_SCROLL_OVERLAP).max(1) as i32;
                self.scroll_primary(-amount);
            }
            return true;
        }
        if kb.matches(data, "tui.altScreen.pageDown") {
            if !release {
                let amount = vh.saturating_sub(PAGE_SCROLL_OVERLAP).max(1) as i32;
                self.scroll_primary(amount);
            }
            return true;
        }
        if kb.matches(data, "tui.altScreen.halfPageUp") {
            if !release {
                self.scroll_primary(-((vh / 2).max(1) as i32));
            }
            return true;
        }
        if kb.matches(data, "tui.altScreen.halfPageDown") {
            if !release {
                self.scroll_primary((vh / 2).max(1) as i32);
            }
            return true;
        }
        if kb.matches(data, "tui.altScreen.lineUp") {
            if !release {
                self.scroll_primary(-1);
            }
            return true;
        }
        if kb.matches(data, "tui.altScreen.lineDown") {
            if !release {
                self.scroll_primary(1);
            }
            return true;
        }
        if kb.matches(data, "tui.altScreen.previousPrompt") {
            if !release {
                self.scroll_to_prompt(-1);
            }
            return true;
        }
        if kb.matches(data, "tui.altScreen.nextPrompt") {
            if !release {
                self.scroll_to_prompt(1);
            }
            return true;
        }
        if kb.matches(data, "tui.altScreen.top") {
            if !release {
                self.scroll_primary_to(0, false);
            }
            return true;
        }
        if kb.matches(data, "tui.altScreen.bottom") {
            if !release {
                let max = self.primary_max_scroll_top();
                self.scroll_primary_to(max, false);
            }
            return true;
        }
        false
    }

    // -- primary scroll helpers -------------------------------------------------------

    fn primary_info(&self) -> Option<ScrollInfo> {
        let frame = self.current_frame.as_ref()?;
        let id = frame.primary_scroll_id?;
        frame.scroll_view_by_id(id).cloned()
    }

    fn primary_viewport_height(&self) -> usize {
        if let Some(info) = self.primary_info() {
            info.height
        } else {
            self.rows().max(1)
        }
    }

    fn primary_can_scroll(&self) -> bool {
        if self.core.layout_root.is_some() {
            self.primary_info()
                .is_some_and(|i| i.content_height > i.height)
        } else {
            self.implicit_content_lines.len() > self.rows().max(1)
        }
    }

    fn primary_scroll_top(&self) -> usize {
        if let Some(info) = self.primary_info() {
            info.scroll_top
        } else {
            self.implicit_scroll_top
        }
    }

    fn primary_max_scroll_top(&self) -> usize {
        if let Some(info) = self.primary_info() {
            info.max_scroll_top
        } else {
            self.implicit_content_lines
                .len()
                .saturating_sub(self.rows().max(1))
        }
    }

    fn primary_content_lines(&mut self) -> Vec<String> {
        if let Some(info) = self.primary_info() {
            let id = info.id;
            let width = info.width.max(1);
            if let Some(lines) = self.core.render_by_id_anywhere(id, width) {
                return lines;
            }
        }
        if self.core.layout_root.is_none() {
            // Garante conteúdo atualizado para o caminho implícito.
            let width = self.columns().max(1);
            let mut lines = Vec::new();
            for child in &mut self.core.children {
                lines.extend(child.render(width));
            }
            self.implicit_content_lines = lines.clone();
            return lines;
        }
        self.implicit_content_lines.clone()
    }

    fn scroll_primary(&mut self, delta: i32) -> i32 {
        self.core.request_view_render();
        if let Some(info) = self.primary_info() {
            let id = info.id;
            return self.core.scroll_by_id_anywhere(id, delta).unwrap_or(delta);
        }
        if self.core.layout_root.is_none() {
            let max = self.primary_max_scroll_top();
            let start = self.implicit_scroll_top as i64;
            let clamped = (start + delta as i64).clamp(0, max as i64);
            self.implicit_scroll_top = clamped as usize;
            if delta < 0 {
                self.implicit_following = false;
            }
            return delta - (clamped - start) as i32;
        }
        delta
    }

    fn scroll_primary_to(&mut self, top: usize, disable_follow: bool) {
        self.core.request_view_render();
        if let Some(info) = self.primary_info() {
            let id = info.id;
            self.core.scroll_to_by_id_anywhere(id, top, disable_follow);
            return;
        }
        if self.core.layout_root.is_none() {
            self.implicit_scroll_top = top.min(self.primary_max_scroll_top());
            self.implicit_following =
                !disable_follow && self.implicit_scroll_top >= self.primary_max_scroll_top();
        }
    }

    fn scroll_to_prompt(&mut self, dir: i32) {
        let lines = self.primary_content_lines();
        let top = self.primary_scroll_top() as i64;
        let mut row = top + dir as i64;
        while row >= 0 && (row as usize) < lines.len() {
            if is_osc133_prompt_start(&lines[row as usize]) {
                self.scroll_primary_to(row as usize, false);
                return;
            }
            row += dir as i64;
        }
    }

    fn has_searchable_scroll_view(&self) -> bool {
        if self.search.is_some() {
            return true;
        }
        if self.core.layout_root.is_some() {
            self.current_frame
                .as_ref()
                .is_some_and(|f| f.primary_scroll_id.is_some())
        } else {
            true
        }
    }

    // -- search -------------------------------------------------------------------------

    fn search_overlay_focused(&self) -> bool {
        match &self.search {
            Some(s) => self.core.overlay_is_focused(s.overlay_id),
            None => false,
        }
    }

    fn open_search(&mut self, query: Option<String>) {
        if self.core.layout_root.is_some()
            && self
                .current_frame
                .as_ref()
                .is_none_or(|f| f.primary_scroll_id.is_none())
        {
            return;
        }
        let initial = query.unwrap_or_default();
        let sanitized: String = initial
            .chars()
            .map(|c| {
                if matches!(c, '\r' | '\n' | '\t') {
                    ' '
                } else {
                    c
                }
            })
            .collect();
        *self.search_query_slot.borrow_mut() = sanitized.clone();
        let slot = self.search_query_slot.clone();
        let nav_slot = self.search_nav_slot.clone();
        let mut comp = AltScreenSearchComponent::new(
            Rc::new(move |q: &str| {
                *slot.borrow_mut() = q.to_string();
            }),
            self.options.search_navigation_button_style.clone(),
            self.core.kb.clone(),
        );
        comp.set_query(&sanitized);
        comp.on_navigate = Some(Rc::new(move |dir: i32| {
            *nav_slot.borrow_mut() = Some(dir);
        }));
        let handle = Rc::new(RefCell::new(comp));
        let shared = Shared(handle.clone());
        let overlay_id = self.core.show_overlay(
            Box::new(shared),
            OverlayOptions {
                anchor: super::tui::OverlayAnchor::TopRight,
                width: Some(super::tui::SizeValue::Percent(40.0)),
                min_width: Some(32),
                margin: super::tui::OverlayMargin {
                    top: 1,
                    right: 1,
                    bottom: 1,
                    left: 1,
                },
                ..Default::default()
            },
        );
        let anchor_row = self.primary_scroll_top();
        self.search = Some(SearchState {
            overlay_id,
            handle,
            index: AltScreenSearchIndex::new(),
            matches: Vec::new(),
            selected: None,
            anchor_row,
            last_query: sanitized,
            last_corpus: Vec::new(),
        });
        self.refresh_search(SearchMode::Query);
    }

    fn close_search(&mut self) {
        if let Some(state) = self.search.take() {
            self.core.hide_overlay_by_id(state.overlay_id);
        }
        *self.search_query_slot.borrow_mut() = String::new();
    }

    fn refresh_search(&mut self, mode: SearchMode) {
        if self.search.is_none() {
            return;
        }
        let query = self.search_query_slot.borrow().clone();
        let lines = self.primary_content_lines();
        let (matches, selected, anchor_row) = {
            let state = self.search.as_mut().unwrap();
            let matches = state.index.search(&lines, &query);
            let mut selected: Option<usize> = None;
            if !matches.is_empty() {
                selected = Some(match mode {
                    SearchMode::Query => {
                        let anchor = state
                            .selected
                            .and_then(|i| matches.get(i))
                            .map(|m| {
                                m.segments
                                    .first()
                                    .map(|s| s.row)
                                    .unwrap_or(state.anchor_row)
                            })
                            .unwrap_or(state.anchor_row);
                        matches
                            .iter()
                            .position(|m| m.segments.first().is_some_and(|s| s.row >= anchor))
                            .unwrap_or_default()
                    }
                    SearchMode::Next | SearchMode::Previous => {
                        let len = matches.len() as i64;
                        let cur = state.selected.unwrap_or(0) as i64;
                        let next = if mode == SearchMode::Next {
                            (cur + 1).rem_euclid(len)
                        } else {
                            (cur - 1).rem_euclid(len)
                        };
                        next as usize
                    }
                    SearchMode::Retain => {
                        let cur = state.selected.unwrap_or(0);
                        // Tenta manter pela chave exata.
                        let old_key = state
                            .selected
                            .and_then(|i| state.matches.get(i))
                            .map(get_alt_screen_search_match_key);
                        let mut found = cur.min(matches.len() - 1);
                        if let Some(key) = old_key {
                            if let Some(pos) = matches
                                .iter()
                                .position(|m| get_alt_screen_search_match_key(m) == key)
                            {
                                found = pos;
                            }
                        }
                        found
                    }
                });
            }
            let anchor_row = selected
                .and_then(|i| matches.get(i))
                .and_then(|m| m.segments.first())
                .map(|s| s.row)
                .unwrap_or(state.anchor_row);
            (matches, selected, anchor_row)
        };
        // Revela o match selecionado.
        let vh = self.primary_viewport_height();
        let top = self.primary_scroll_top();
        let mut reveal_row: Option<usize> = None;
        if let Some(sel) = selected {
            if let Some(m) = matches.get(sel) {
                let first = m.segments.first().map(|s| s.row).unwrap_or(0);
                let last = m.segments.last().map(|s| s.row).unwrap_or(first);
                if first < top || last >= top + vh {
                    reveal_row = Some(first);
                }
            }
        }
        if let Some(row) = reveal_row {
            let target = row.saturating_sub(vh / 3);
            self.scroll_primary_to(target, true);
        }
        if let Some(state) = &mut self.search {
            state
                .handle
                .borrow_mut()
                .set_result(selected, matches.len());
            state.matches = matches;
            state.selected = selected;
            state.anchor_row = anchor_row;
            state.last_query = query;
            state.last_corpus = lines;
        }
        self.core.request_render(false);
    }

    // -- mouse ----------------------------------------------------------------------------

    fn handle_wheel(&mut self, parsed: ParsedMouse, dir: i32) {
        let lines = self.wheel.next(dir, Instant::now());
        let alt = parsed.button_bits & 8 != 0;
        let delta = dir
            * if alt {
                lines as i32 * ALT_WHEEL_SCROLL_MULTIPLIER
            } else {
                lines as i32
            };
        let (x, y) = (parsed.x, parsed.y);
        let ev = self.create_mouse_event(&parsed, TuiMouseEventType::Wheel, Some(delta));
        // Overlay primeiro.
        if let Some(overlay_id) = self.overlay_at(x, y) {
            let local = self.localize_to_overlay(overlay_id, &ev);
            if let Some((result, target)) = self.dispatch_to_component(overlay_id, &local) {
                self.apply_mouse_result(result, target, &local, false);
                return;
            }
        }
        let mut remaining = delta;
        let mut seen_primary = false;
        let primary_id = self.primary_info().map(|i| i.id);
        let scroll_views: Vec<ScrollInfo> = self
            .current_frame
            .as_ref()
            .map(|f| f.scroll_views.iter().rev().cloned().collect())
            .unwrap_or_default();
        for sv in scroll_views
            .iter()
            .filter(|s| x >= s.x && x < s.x + s.width && y >= s.y && y < s.y + s.height)
        {
            if Some(sv.id) == primary_id {
                seen_primary = true;
            }
            match self.core.scroll_by_id_anywhere(sv.id, remaining) {
                Some(unconsumed) => {
                    remaining = unconsumed;
                    if remaining == 0 {
                        break;
                    }
                }
                None => break,
            }
            // Overscroll contain interrompe a cadeia.
            let contain = self
                .current_frame
                .as_ref()
                .and_then(|_| self.core_is_contain_scroll(sv.id));
            if contain == Some(true) {
                break;
            }
        }
        if remaining != 0 && !seen_primary {
            if let Some(pid) = primary_id {
                let _ = self.core.scroll_by_id_anywhere(pid, remaining);
            }
        }
        self.core.request_view_render();
    }

    fn core_is_contain_scroll(&self, _id: usize) -> Option<bool> {
        // ScrollView.overscroll não é exposto pelo trait; o frame não carrega
        // o modo. Tratamos como chain (default do TS).
        Some(false)
    }

    fn handle_mouse_parsed(&mut self, parsed: ParsedMouse) {
        if self.refocus_guard_until.is_some_and(|t| Instant::now() < t) {
            return;
        }
        let ev = self.create_mouse_event(&parsed, parsed.event_type(), parsed.wheel_delta());
        let (x, y) = (parsed.x, parsed.y);

        // Scrollbar drag em andamento.
        if let Some(drag) = self.scrollbar_drag.clone() {
            if ev.typ == TuiMouseEventType::Release {
                self.scrollbar_drag = None;
                let in_track = self.scrollbar_at(x, y).is_some_and(|(info, _, _)| {
                    x == info.column
                        && y >= info.track_top
                        && y < info.track_top + info.track_height
                });
                self.core
                    .set_scrollbar_active_by_id_anywhere(drag.scroll_id, in_track);
                self.core.request_render(false);
                return;
            }
            if ev.typ == TuiMouseEventType::Press
                || ev.typ == TuiMouseEventType::Drag
                || ev.typ == TuiMouseEventType::Move
            {
                self.scrollbar_drag_to(&drag, y);
                return;
            }
        }

        // Captura / press-target: eventos subsequentes são retargeted.
        if let Some(target) = self
            .mouse_capture
            .clone()
            .or_else(|| self.press_info.as_ref().and_then(|p| p.target.clone()))
        {
            let local = super::tui::retarget_mouse_event(&target, &ev);
            let was_release = ev.typ == TuiMouseEventType::Release;
            if let Some((result, dispatch_target)) =
                self.dispatch_to_component(target.component_id, &local)
            {
                self.apply_mouse_result(result, dispatch_target, &local, true);
            }
            if was_release {
                // O clique é sintetizado mesmo quando o componente não
                // trata Release (retorno None): componentes que só tratam
                // Press/Click, como o header do grupo de tools, dependem
                // dessa síntese para receber o Click.
                self.maybe_synthesize_click(&target, &ev);
                self.mouse_capture = None;
                self.press_info = None;
            }
            return;
        }

        // Fecha a busca ao clicar fora dela.
        if self.search.is_some() && ev.typ == TuiMouseEventType::Press {
            let inside_search = self
                .search
                .as_ref()
                .and_then(|s| {
                    self.core
                        .overlays
                        .iter()
                        .find(|o| o.component.id() == s.overlay_id)
                })
                .and_then(|o| o.bounds)
                .is_some_and(|b| {
                    x >= b.col && x < b.col + b.width && y >= b.row && y < b.row + b.height
                });
            if !inside_search {
                self.close_search();
            }
        }

        // Ordem: overlays → indicador → scrollbar → layout → seleção.
        if let Some(overlay_id) = self.overlay_at(x, y) {
            let local = self.localize_to_overlay(overlay_id, &ev);
            if let Some((result, target)) = self.dispatch_to_component(overlay_id, &local) {
                if ev.typ == TuiMouseEventType::Press {
                    self.press_info = Some(PressInfo {
                        target: Some(target.clone()),
                        x,
                        y,
                        moved: false,
                    });
                }
                self.apply_mouse_result(result, target, &local, false);
                return;
            }
            if ev.typ == TuiMouseEventType::Press {
                // Clique dentro do overlay sem handler: consome (suprime scrollbar/indicador).
                return;
            }
        }

        if ev.typ == TuiMouseEventType::Press && ev.button == TuiMouseButton::Left {
            if let Some((ix, iy, iw, _)) = self.indicator_rect {
                if x >= ix && x < ix + iw && y == iy {
                    let max = self.primary_max_scroll_top();
                    self.scroll_primary_to(max, false);
                    return;
                }
            }
        }

        // Scrollbar.
        if let Some((info, thumb_abs_top, thumb_h)) = self.scrollbar_at(x, y) {
            match ev.typ {
                TuiMouseEventType::Press => {
                    let grab = if y >= thumb_abs_top && y < thumb_abs_top + thumb_h {
                        (y - thumb_abs_top) as i32
                    } else {
                        let desired = (y as i32 - info.track_top as i32) - (thumb_h as i32) / 2;
                        self.scrollbar_apply_thumb_offset(&info, desired.max(0) as usize);
                        0
                    };
                    self.scrollbar_drag = Some(ScrollbarDrag {
                        scroll_id: info.id,
                        grab_offset: grab,
                    });
                    self.core.set_scrollbar_active_by_id_anywhere(info.id, true);
                    self.core.request_render(false);
                    return;
                }
                TuiMouseEventType::Move => {
                    let was_active = self.core.is_following_end_by_id_anywhere(info.id);
                    let _ = was_active;
                    self.core.set_scrollbar_active_by_id_anywhere(info.id, true);
                    self.core.request_render(false);
                    return;
                }
                _ => {}
            }
        } else if ev.typ == TuiMouseEventType::Move {
            if let Some(info) = self.primary_info() {
                self.core
                    .set_scrollbar_active_by_id_anywhere(info.id, false);
            }
        }

        // Layout boxes.
        if self.dispatch_to_layout(&ev) {
            return;
        }

        // Seleção de texto (fallback).
        self.handle_selection_mouse(&ev);
    }

    fn scrollbar_at(&self, x: usize, y: usize) -> Option<(ScrollInfo, usize, usize)> {
        let frame = self.current_frame.as_ref()?;
        let info = frame.scroll_views.iter().rev().find(|s| {
            s.track_height > 0
                && x == s.column
                && y >= s.track_top
                && y < s.track_top + s.track_height
        })?;
        // Só ativa com scrollbar visível (track pintada).
        let id = info.id;
        let _ = frame.scroll_view_by_id(id)?;
        Some((
            info.clone(),
            info.track_top + info.thumb_top,
            info.thumb_height,
        ))
    }

    fn scrollbar_apply_thumb_offset(&mut self, info: &ScrollInfo, thumb_top_rel: usize) {
        let max_thumb_offset = info.track_height.saturating_sub(info.thumb_height);
        if max_thumb_offset == 0 || info.max_scroll_top == 0 {
            self.core.scroll_to_by_id_anywhere(info.id, 0, true);
            return;
        }
        let offset = thumb_top_rel.min(max_thumb_offset);
        let top =
            ((offset * info.max_scroll_top) as f64 / max_thumb_offset as f64).round() as usize;
        self.core.scroll_to_by_id_anywhere(info.id, top, true);
        self.core.request_view_render();
    }

    fn scrollbar_drag_to(&mut self, drag: &ScrollbarDrag, y: usize) {
        let Some(info) = self
            .current_frame
            .as_ref()
            .and_then(|f| f.scroll_view_by_id(drag.scroll_id).cloned())
        else {
            return;
        };
        let desired = (y as i32 - info.track_top as i32 - drag.grab_offset).max(0) as usize;
        self.scrollbar_apply_thumb_offset(&info, desired);
        self.core.set_scrollbar_active_by_id_anywhere(info.id, true);
    }

    fn overlay_at(&self, x: usize, y: usize) -> Option<usize> {
        let mut entries: Vec<&super::tui::OverlayEntry> =
            self.core.overlays.iter().filter(|o| !o.hidden).collect();
        entries.sort_by_key(|o| o.focus_order);
        for entry in entries.iter().rev() {
            if let Some(b) = entry.bounds {
                if x >= b.col && x < b.col + b.width && y >= b.row && y < b.row + b.height {
                    return Some(entry.component.id());
                }
            }
        }
        None
    }

    fn localize_to_overlay(&self, overlay_id: usize, ev: &TuiMouseEvent) -> TuiMouseEvent {
        let mut local = ev.clone();
        if let Some(entry) = self
            .core
            .overlays
            .iter()
            .find(|o| o.component.id() == overlay_id)
        {
            if let Some(b) = entry.bounds {
                local.x = ev.screen_x.saturating_sub(b.col);
                local.y = ev.screen_y.saturating_sub(b.row);
                local.width = b.width;
                local.height = b.height;
            }
        }
        local
    }

    fn dispatch_to_component(
        &mut self,
        id: usize,
        ev: &TuiMouseEvent,
    ) -> Option<(TuiMouseEventResult, TuiMouseDispatchTarget)> {
        let result = self.core.handle_mouse_by_id_anywhere(id, ev)?;
        let target = TuiMouseDispatchTarget {
            component_id: id,
            origin_x: ev.screen_x.saturating_sub(ev.x),
            origin_y: ev.screen_y.saturating_sub(ev.y),
            width: ev.width,
            height: ev.height,
        };
        Some((result, target))
    }

    fn dispatch_to_layout(&mut self, ev: &TuiMouseEvent) -> bool {
        let Some(frame) = self.current_frame.clone_frame_boxes() else {
            return false;
        };
        for hit in frame {
            let mut local = ev.clone();
            local.x = ev.screen_x.saturating_sub(hit.x);
            // Sem somar hit.line_offset: o ScrollView já soma o scroll_top
            // no próprio handle_mouse. Somar aqui dobrava o deslocamento e
            // cliques dentro do conteúdo rolado caíam fora das faixas dos
            // componentes filhos (ex.: header do grupo de tools).
            local.y = ev.screen_y.saturating_sub(hit.y);
            local.width = hit.width;
            local.height = hit.height;
            if let Some((result, target)) = self.dispatch_to_component(hit.id, &local) {
                if ev.typ == TuiMouseEventType::Press {
                    self.press_info = Some(PressInfo {
                        target: Some(target.clone()),
                        x: ev.screen_x,
                        y: ev.screen_y,
                        moved: false,
                    });
                }
                self.apply_mouse_result(result, target, &local, false);
                return true;
            }
        }
        false
    }

    fn apply_mouse_result(
        &mut self,
        result: TuiMouseEventResult,
        target: TuiMouseDispatchTarget,
        ev: &TuiMouseEvent,
        _retargeted: bool,
    ) {
        let mut focus_changed = false;
        if result.focus {
            let suppress = ev.typ == TuiMouseEventType::Wheel && self.search.is_some();
            if !suppress {
                let focus_id = result.focus_target.unwrap_or(target.component_id);
                let resolved = self.resolve_mouse_focus_target(focus_id, ev.screen_x, ev.screen_y);
                if self.core.get_focused_id() != Some(resolved) {
                    self.core.set_focus(Some(resolved));
                    focus_changed = true;
                }
            }
        }
        if result.capture {
            self.mouse_capture = Some(target);
        } else if let Some(p) = &mut self.press_info {
            if (ev.typ == TuiMouseEventType::Move || ev.typ == TuiMouseEventType::Drag)
                && (ev.screen_y != p.y || (ev.screen_x as i64 - p.x as i64).abs() > 1)
            {
                p.moved = true;
            }
        }
        if result.should_render(ev.typ) || focus_changed {
            self.core.request_render(false);
        }
    }

    fn resolve_mouse_focus_target(&self, focus_id: usize, x: usize, y: usize) -> usize {
        if let Some(overlay_id) = self.overlay_at(x, y) {
            // Se o alvo está dentro de um overlay visível, foca o overlay.
            let inside =
                self.core.overlays.iter().any(|o| {
                    o.component.id() == focus_id || o.component.is_focused_by_id(focus_id)
                });
            if inside {
                return overlay_id;
            }
        }
        focus_id
    }

    fn maybe_synthesize_click(
        &mut self,
        target: &TuiMouseDispatchTarget,
        release_ev: &TuiMouseEvent,
    ) {
        let Some(press) = &self.press_info else {
            return;
        };
        if press.moved {
            return;
        }
        if release_ev.screen_y != press.y || (release_ev.screen_x as i64 - press.x as i64).abs() > 1
        {
            return;
        }
        let mut click = release_ev.clone();
        click.typ = TuiMouseEventType::Click;
        click.click_count = Some(self.click_count_for(
            target.component_id,
            release_ev.screen_x,
            release_ev.screen_y,
        ));
        let local = super::tui::retarget_mouse_event(target, &click);
        if let Some((result, dispatch_target)) =
            self.dispatch_to_component(target.component_id, &local)
        {
            self.apply_mouse_result(result, dispatch_target, &local, true);
        }
    }

    fn click_count_for(&mut self, _component_id: usize, x: usize, y: usize) -> u32 {
        let now = Instant::now();
        let word = self.word_bounds_at(x, y).unwrap_or((x, x));
        let count = match &self.click_history {
            Some(h)
                if now.duration_since(h.at) <= Duration::from_millis(DOUBLE_CLICK_INTERVAL_MS)
                    && h.row == y
                    && h.word_start == word.0
                    && h.word_end == word.1 =>
            {
                (h.count % 3) + 1
            }
            _ => 1,
        };
        self.click_history = Some(ClickHistory {
            at: now,
            row: y,
            word_start: word.0,
            word_end: word.1,
            count,
        });
        count
    }

    fn word_bounds_at(&self, x: usize, y: usize) -> Option<(usize, usize)> {
        let line = self.previous_screen.get(y)?;
        let stripped = utils::strip_terminal_sequences(line);
        word_bounds_in_line(&stripped, x)
    }

    fn handle_selection_mouse(&mut self, ev: &TuiMouseEvent) {
        match ev.typ {
            TuiMouseEventType::Press if ev.button == TuiMouseButton::Left => {
                let (x, y) = (ev.screen_x, ev.screen_y);
                let count = self.click_count_for(usize::MAX, x, y);
                let (anchor, focus, granularity, anchor_word) = match count {
                    2 => {
                        let (s, e) = self.word_bounds_at(x, y).unwrap_or((x, x));
                        (
                            SelPoint { row: y, col: s },
                            SelPoint { row: y, col: e },
                            SelGranularity::Word,
                            Some((y, s, e)),
                        )
                    }
                    3 => {
                        let len = self
                            .previous_screen
                            .get(y)
                            .map(|l| utils::visible_width(l))
                            .unwrap_or(0);
                        (
                            SelPoint { row: y, col: 0 },
                            SelPoint { row: y, col: len },
                            SelGranularity::Line,
                            Some((y, 0, len)),
                        )
                    }
                    _ => (
                        SelPoint { row: y, col: x },
                        SelPoint { row: y, col: x },
                        SelGranularity::Char,
                        None,
                    ),
                };
                self.selection = Some(SelectionState {
                    anchor,
                    focus,
                    granularity,
                    anchor_word,
                    dragging: true,
                    last_pointer: (x, y),
                    last_autoscroll: Instant::now(),
                });
                self.core.request_render(false);
            }
            TuiMouseEventType::Drag | TuiMouseEventType::Move => {
                let dragging = self.selection.as_ref().is_some_and(|s| s.dragging);
                if dragging {
                    let (x, y) = (ev.screen_x, ev.screen_y);
                    let (granularity, anchor_word) = {
                        let sel = self.selection.as_ref().unwrap();
                        (sel.granularity, sel.anchor_word)
                    };
                    let word = self.word_bounds_at(x, y).unwrap_or((x, x));
                    let line_len = self
                        .previous_screen
                        .get(y)
                        .map(|l| utils::visible_width(l))
                        .unwrap_or(0);
                    let anchor_len = anchor_word
                        .and_then(|(arow, _, _)| self.previous_screen.get(arow))
                        .map(|l| utils::visible_width(l))
                        .unwrap_or(0);
                    if let Some(sel) = &mut self.selection {
                        sel.last_pointer = (x, y);
                        match granularity {
                            SelGranularity::Char => {
                                sel.focus = SelPoint { row: y, col: x };
                            }
                            SelGranularity::Word => {
                                if let Some((arow, astart, aend)) = anchor_word {
                                    let (ws, we) = word;
                                    if (y, we) >= (arow, aend) {
                                        sel.anchor = SelPoint {
                                            row: arow,
                                            col: astart,
                                        };
                                        sel.focus = SelPoint { row: y, col: we };
                                    } else {
                                        sel.anchor = SelPoint { row: y, col: ws };
                                        sel.focus = SelPoint {
                                            row: arow,
                                            col: aend,
                                        };
                                    }
                                }
                            }
                            SelGranularity::Line => {
                                if let Some((arow, _, _)) = anchor_word {
                                    if y >= arow {
                                        sel.anchor = SelPoint { row: arow, col: 0 };
                                        sel.focus = SelPoint {
                                            row: y,
                                            col: line_len,
                                        };
                                    } else {
                                        sel.anchor = SelPoint { row: y, col: 0 };
                                        sel.focus = SelPoint {
                                            row: arow,
                                            col: anchor_len,
                                        };
                                    }
                                }
                            }
                        }
                    }
                    self.core.request_render(false);
                }
            }
            TuiMouseEventType::Release => {
                let Some(sel) = self.selection.take() else {
                    return;
                };
                let text = self.selection_text_for(&sel);
                // Clique sem arrastar: tenta URL OSC8 / click sintetizado.
                let is_click = sel.anchor.row == sel.focus.row && sel.anchor.col == sel.focus.col;
                let mut consumed = false;
                if is_click {
                    if let Some(url) = self.osc8_url_at(sel.anchor.col, sel.anchor.row) {
                        if let Some(cb) = &self.options.open_url {
                            cb(&url);
                            consumed = true;
                        }
                    }
                    if !consumed {
                        let click_ev = TuiMouseEvent {
                            typ: TuiMouseEventType::Click,
                            button: TuiMouseButton::Left,
                            x: sel.anchor.col,
                            y: sel.anchor.row,
                            screen_x: sel.anchor.col,
                            screen_y: sel.anchor.row,
                            width: self.columns(),
                            height: self.rows(),
                            shift: false,
                            alt: false,
                            ctrl: false,
                            wheel_delta: None,
                            click_count: None,
                        };
                        consumed = self.dispatch_to_layout(&click_ev);
                    }
                    if consumed {
                        return;
                    }
                }
                if self.options.copy_on_select && !text.is_empty() {
                    self.copy_selection_text(&text);
                }
                // Seleção permanece pintada até o próximo press (como no TS,
                // que mantém a seleção após o release para copy-on-select).
                self.selection = Some(sel);
            }
            _ => {}
        }
    }

    fn selection_has_text(&self, sel: &SelectionState) -> bool {
        !(sel.anchor.row == sel.focus.row && sel.anchor.col == sel.focus.col)
    }

    fn selection_range(&self, sel: &SelectionState) -> ((usize, usize), (usize, usize)) {
        let a = (sel.anchor.row, sel.anchor.col);
        let f = (sel.focus.row, sel.focus.col);
        if a <= f {
            (a, f)
        } else {
            (f, a)
        }
    }

    fn selection_text_for(&self, sel: &SelectionState) -> String {
        let ((r1, c1), (r2, c2)) = self.selection_range(sel);
        let mut parts: Vec<String> = Vec::new();
        for row in r1..=r2.min(self.previous_screen.len().saturating_sub(1)) {
            let line = &self.previous_screen[row];
            let start = if row == r1 { c1 } else { 0 };
            let end = if row == r2 {
                c2
            } else {
                utils::visible_width(line)
            };
            let slice = utils::slice_by_column(line, start, end.saturating_sub(start), false);
            parts.push(utils::strip_terminal_sequences(&slice));
        }
        parts.join("\n")
    }

    fn osc8_url_at(&self, col: usize, row: usize) -> Option<String> {
        let line = self.previous_screen.get(row)?;
        super::utils::get_osc8_link_at_column(line, col)
    }

    fn copy_selection_text(&mut self, text: &str) {
        if let Some(cb) = &self.options.copy_selection {
            match cb(text) {
                Ok(true) => self.flash("Copied!"),
                Ok(false) => self.flash("Copy failed"),
                Err(msg) => self.flash_with_duration(&msg, COPY_ERROR_FLASH_DURATION_MS),
            }
            return;
        }
        let encoded = terminal_image::base64_encode(text.as_bytes());
        self.terminal.write(&format!("\x1b]52;c;{}\x07", encoded));
        self.flash("Copied!");
    }

    fn autoscroll_selection(&mut self, now: Instant) {
        let Some(sel) = &self.selection else { return };
        if !sel.dragging {
            return;
        }
        let (_, y) = sel.last_pointer;
        let height = self.rows().max(1);
        let dir = if y == 0 {
            -1
        } else if y + 1 >= height {
            1
        } else {
            0
        };
        if dir == 0 {
            return;
        }
        if now.duration_since(sel.last_autoscroll) < Duration::from_millis(50) {
            return;
        }
        if let Some(s) = &mut self.selection {
            s.last_autoscroll = now;
        }
        self.scroll_primary(dir);
        if let Some(s) = &mut self.selection {
            let shift = |p: &mut SelPoint| {
                if dir > 0 {
                    p.row = p.row.saturating_sub(1);
                } else {
                    p.row += 1;
                }
            };
            shift(&mut s.anchor);
            shift(&mut s.focus);
        }
        self.core.request_render(false);
    }

    fn create_mouse_event(
        &self,
        parsed: &ParsedMouse,
        _forced: TuiMouseEventType,
        wheel_delta: Option<i32>,
    ) -> TuiMouseEvent {
        let button = match parsed.button_bits & 3 {
            0 => TuiMouseButton::Left,
            1 => TuiMouseButton::Middle,
            2 => TuiMouseButton::Right,
            _ => TuiMouseButton::None,
        };
        TuiMouseEvent {
            typ: if wheel_delta.is_some() {
                TuiMouseEventType::Wheel
            } else {
                parsed.event_type()
            },
            button,
            x: parsed.x,
            y: parsed.y,
            screen_x: parsed.x,
            screen_y: parsed.y,
            width: self.terminal.columns().max(1),
            height: self.terminal.rows().max(1),
            shift: parsed.button_bits & 4 != 0,
            alt: parsed.button_bits & 8 != 0,
            ctrl: parsed.button_bits & 16 != 0,
            wheel_delta,
            click_count: None,
        }
    }

    // -- render -----------------------------------------------------------------------------

    fn paint_frame(&mut self, width: usize, height: usize) -> LayoutCtx {
        // Consome o pedido que disparou este frame; repinta apenas se algo
        // pedir render de novo durante a pintura/efeitos.
        self.core.sync_render_flags();
        self.core.render_requested = false;
        self.core.force_render_requested = false;
        for _pass in 0..MAX_LAYOUT_EFFECT_PASSES {
            let frame = if let Some(root) = &mut self.core.layout_root {
                render_layout_frame(&mut **root, width, height)
            } else {
                self.paint_implicit(width, height)
            };
            let effects = self.core.layout_effects.clone();
            for effect in &effects {
                effect();
            }
            self.core.sync_render_flags();
            if !self.core.render_requested && !self.core.force_render_requested {
                return frame;
            }
            self.core.render_requested = false;
            self.core.force_render_requested = false;
        }
        panic!(
            "Layout effects did not settle after {} passes",
            MAX_LAYOUT_EFFECT_PASSES
        );
    }

    fn paint_implicit(&mut self, width: usize, height: usize) -> LayoutCtx {
        let mut lines_all: Vec<String> = Vec::new();
        for child in &mut self.core.children {
            lines_all.extend(child.render(width));
        }
        self.implicit_content_lines = lines_all.clone();
        let content_h = lines_all.len();
        let max_top = content_h.saturating_sub(height.max(1));
        if self.implicit_following || self.implicit_scroll_top > max_top {
            self.implicit_scroll_top = max_top;
        }
        let mut ctx = LayoutCtx::new(width, height);
        for i in 0..height {
            let src = self.implicit_scroll_top + i;
            if src < lines_all.len() {
                ctx.lines[i] = lines_all[src].clone();
            }
        }
        ctx
    }

    fn do_render(&mut self) {
        if self.core.is_stopped() || !self.alt_active {
            return;
        }
        let width = self.terminal.columns().max(1);
        let height = self.terminal.rows().max(1);

        // Busca: atualiza se a query/corpus mudou (antes do frame final).
        if self.search.is_some() {
            let query = self.search_query_slot.borrow().clone();
            let query_changed = self.search.as_ref().is_some_and(|s| s.last_query != query);
            if query_changed {
                self.refresh_search(SearchMode::Query);
            } else {
                let lines = self.primary_content_lines();
                let corpus_changed = self.search.as_ref().is_some_and(|s| s.last_corpus != lines);
                if corpus_changed {
                    self.refresh_search(SearchMode::Retain);
                }
            }
        }

        let mut frame = self.paint_frame(width, height);
        self.current_frame = Some(clone_frame_light(&frame));

        // Pipeline de tela.
        let mut lines: Vec<String> = frame.lines.clone();
        for line in &mut lines {
            *line = strip_osc133_zone_prefix(line);
        }
        let show_hw = self.core.get_show_hardware_cursor();
        super::tui::resolve_fake_cursors(&mut lines, show_hw);
        self.apply_search_highlights(&mut lines, &frame);
        self.composite_scroll_to_end_indicator(&mut lines, &frame);
        composite_overlays(&mut lines, &mut self.core, width, height);
        if lines.len() > height {
            let excess = lines.len() - height;
            lines.drain(..excess);
        }
        while lines.len() < height {
            lines.push(String::new());
        }
        self.apply_selection_paint(&mut lines);
        self.composite_flashes(&mut lines, width);
        let cursor_pos = super::tui::extract_cursor_position(&mut lines, height);
        for line in &mut lines {
            *line = apply_line_resets_line(line, width);
        }

        self.write_diff(&lines, cursor_pos, width, height);
        self.previous_screen = lines;
        self.previous_width = width;
        self.previous_height = height;
        self.has_rendered = true;
        frame.lines = self.previous_screen.clone();
        self.current_frame = Some(frame);
    }

    fn write_diff(
        &mut self,
        lines: &[String],
        cursor_pos: Option<(usize, usize)>,
        width: usize,
        height: usize,
    ) {
        let full_redraw = self.previous_screen.is_empty()
            || self.previous_width != width
            || self.previous_height != height;
        let mut changed: Vec<bool> = Vec::with_capacity(height);
        for i in 0..height {
            let new_line = lines.get(i).cloned().unwrap_or_default();
            let old_line = self.previous_screen.get(i).cloned();
            changed.push(full_redraw || old_line.as_deref() != Some(new_line.as_str()));
        }
        let kitty = terminal_image::get_capabilities().images == Some(ImageProtocol::Kitty);
        let iterm2 = terminal_image::get_capabilities().images == Some(ImageProtocol::Iterm2);
        let image_redraw = lines
            .iter()
            .zip(changed.iter())
            .any(|(l, c)| *c && terminal_image::is_image_line(l))
            || self
                .previous_screen
                .iter()
                .zip(changed.iter())
                .any(|(l, c)| *c && terminal_image::is_image_line(l));
        let any_image_line = lines.iter().any(|l| terminal_image::is_image_line(l));

        let mut buf = String::from(BEGIN_SYNCHRONIZED_OUTPUT);
        if full_redraw || image_redraw {
            if kitty && self.has_rendered {
                buf.push_str(&terminal_image::delete_all_kitty_images());
            }
            if full_redraw || (image_redraw && iterm2) {
                buf.push_str("\x1b[2J");
            }
        }
        if full_redraw || (image_redraw && kitty && any_image_line) {
            // Passes: limpar linhas alteradas, escrever não-imagem, escrever imagem.
            for (i, c) in changed.iter().enumerate() {
                if *c {
                    buf.push_str(&format!("\x1b[{};1H\x1b[2K", i + 1));
                }
            }
            for (i, (line, c)) in lines.iter().zip(changed.iter()).enumerate() {
                if *c && !terminal_image::is_image_line(line) {
                    buf.push_str(&format!("\x1b[{};1H{}", i + 1, line));
                }
            }
            for (i, (line, c)) in lines.iter().zip(changed.iter()).enumerate() {
                if *c && terminal_image::is_image_line(line) {
                    buf.push_str(&format!("\x1b[{};1H{}", i + 1, line));
                }
            }
            if full_redraw && !image_redraw {
                // Sem imagens: passes acima já escreveram tudo; garantido.
            }
        } else {
            for (i, (line, c)) in lines.iter().zip(changed.iter()).enumerate() {
                if *c {
                    buf.push_str(&format!("\x1b[{};1H\x1b[2K{}", i + 1, line));
                }
            }
        }
        match cursor_pos {
            Some((row, col)) => {
                buf.push_str(&format!("\x1b[{};{}H", row + 1, col.min(width) + 1));
                if self.core.get_show_hardware_cursor() {
                    buf.push_str("\x1b[?25h");
                } else {
                    buf.push_str("\x1b[?25l");
                }
            }
            None => buf.push_str("\x1b[?25l"),
        }
        buf.push_str(END_SYNCHRONIZED_OUTPUT);
        if full_redraw {
            self.core.full_redraws += 1;
        }
        self.terminal.write(&buf);
    }

    fn apply_search_highlights(&self, lines: &mut [String], frame: &LayoutCtx) {
        let Some(state) = &self.search else { return };
        let Some(selected_idx) = state.selected else {
            return;
        };
        let Some(info) = frame
            .primary_scroll_id
            .and_then(|id| frame.scroll_view_by_id(id).cloned())
        else {
            return;
        };
        let box_top = info.y;
        let box_h = info.height;
        let box_x = info.x;
        let box_w = info.width;
        for screen_row in box_top..(box_top + box_h).min(lines.len()) {
            let content_row = info.scroll_top + (screen_row - box_top);
            // Coleta segmentos sobrepostos nesta linha (direita→esquerda).
            let mut row_segments: Vec<(&AltScreenSearchMatch, usize, usize, usize, usize, bool)> =
                Vec::new();
            for (mi, m) in state.matches.iter().enumerate() {
                for seg in &m.segments {
                    if seg.row == content_row {
                        row_segments.push((
                            m,
                            mi,
                            seg.start_col,
                            seg.end_col,
                            0,
                            mi == selected_idx,
                        ));
                    }
                }
            }
            if row_segments.is_empty() {
                continue;
            }
            row_segments.sort_by_key(|s| std::cmp::Reverse(s.2));
            for (_, _, start_col, end_col, _, is_current) in row_segments {
                let s = (box_x + start_col).min(box_x + box_w);
                let e = (box_x + end_col).min(box_x + box_w);
                if s >= e {
                    continue;
                }
                let style: Rc<dyn Fn(&str) -> String> = if is_current {
                    self.options.search_current_match_style.clone()
                } else {
                    self.options.search_match_style.clone()
                };
                lines[screen_row] = apply_highlight_range(&lines[screen_row], s, e, &style);
            }
        }
    }

    fn composite_scroll_to_end_indicator(&mut self, lines: &mut [String], frame: &LayoutCtx) {
        self.indicator_rect = None;
        let Some(cb) = &self.options.scroll_to_end_indicator else {
            return;
        };
        let Some(info) = frame
            .primary_scroll_id
            .and_then(|id| frame.scroll_view_by_id(id).cloned())
        else {
            return;
        };
        if info.scroll_top >= info.max_scroll_top {
            return;
        }
        let label = cb();
        let _label_w = utils::visible_width(&label);
        let row = info.y + info.height.saturating_sub(1);
        if row >= lines.len() || info.height == 0 {
            return;
        }
        let clip_w = info.width;
        let truncated = utils::truncate_to_width(&label, clip_w, "", false);
        let tw = utils::visible_width(&truncated);
        let col = info.x + clip_w.saturating_sub(tw) / 2;
        lines[row] = super::tui::composite_tui_line(&lines[row], &truncated, col, frame.width);
        self.indicator_rect = Some((col, row, tw, 1));
    }

    fn composite_flashes(&self, lines: &mut [String], width: usize) {
        let flash_lines = self.flashes.render_lines(width);
        for (i, line) in flash_lines.iter().enumerate() {
            if i >= lines.len() {
                break;
            }
            let w = utils::visible_width(line);
            let col = width.saturating_sub(w);
            lines[i] = super::tui::composite_tui_line(&lines[i], line, col, width);
        }
    }

    fn apply_selection_paint(&self, lines: &mut [String]) {
        let Some(sel) = &self.selection else { return };
        if !self.selection_has_text(sel) {
            return;
        }
        let ((r1, c1), (r2, c2)) = self.selection_range(sel);
        for row in r1..=r2.min(lines.len().saturating_sub(1)) {
            let start = if row == r1 { c1 } else { 0 };
            let end = if row == r2 {
                c2
            } else {
                utils::visible_width(&lines[row])
            };
            if start < end {
                lines[row] = apply_inverse_range(&lines[row], start, end);
            }
        }
    }
}

fn clone_frame_light(frame: &LayoutCtx) -> LayoutCtx {
    LayoutCtx {
        width: frame.width,
        height: frame.height,
        lines: frame.lines.clone(),
        boxes: frame.boxes.clone(),
        scroll_views: frame.scroll_views.clone(),
        primary_scroll_id: frame.primary_scroll_id,
    }
}

trait FrameBoxesExt {
    fn clone_frame_boxes(&self) -> Option<Vec<super::layout::HitBox>>;
}
impl FrameBoxesExt for Option<LayoutCtx> {
    fn clone_frame_boxes(&self) -> Option<Vec<super::layout::HitBox>> {
        self.as_ref()
            .map(|f| f.boxes.iter().rev().cloned().collect())
    }
}

/// Composita overlays visíveis sobre as linhas (ordem fundo→frente).
pub fn composite_overlays(lines: &mut [String], core: &mut TuiCore, width: usize, height: usize) {
    let mut order: Vec<usize> = (0..core.overlays.len())
        .filter(|&i| !core.overlays[i].hidden)
        .collect();
    order.sort_by_key(|&i| core.overlays[i].focus_order);
    for idx in order {
        let (rendered, bounds) = {
            let options = core.overlays[idx].options.clone();
            let preliminary = core.resolve_overlay_layout(&options, width, height, 0);
            let mut rendered = core.overlays[idx].component.render(preliminary.width);
            let max_h = options
                .max_height
                .as_ref()
                .map(|s| s.resolve(height))
                .unwrap_or(usize::MAX);
            rendered.truncate(max_h.max(1));
            let bounds = core.resolve_overlay_layout(&options, width, height, rendered.len());
            let entry = &mut core.overlays[idx];
            entry.bounds = Some(bounds);
            entry.last_lines = rendered.clone();
            entry.last_box = Some((bounds.row, bounds.col, bounds.width, bounds.height, 0));
            (rendered, bounds)
        };
        for (i, overlay_line) in rendered.iter().enumerate() {
            let row = bounds.row + i;
            if row >= lines.len() || row >= bounds.row + bounds.height {
                continue;
            }
            if terminal_image::is_image_line(&lines[row]) {
                lines[row] = terminal_image::strip_image_sequences(&lines[row]);
            }
            lines[row] =
                super::tui::composite_tui_line(&lines[row], overlay_line, bounds.col, width);
        }
    }
}

pub fn apply_line_resets_line(line: &str, width: usize) -> String {
    if terminal_image::is_image_line(line) {
        return line.to_string();
    }
    let cleaned = line.replace(CURSOR_MARKER, "");
    let normalized = utils::normalize_terminal_output(&cleaned);
    let with_reset = format!("{}{}", normalized, SEGMENT_RESET);
    // Como no TS: o reset só é cortado pelo slice quando a linha passa da
    // largura. Cortar sempre descartava o reset em linhas de largura exata
    // (o balão do usuário) e o fundo vazava para as linhas seguintes.
    if utils::visible_width(&with_reset) <= width {
        with_reset
    } else {
        utils::slice_by_column(&with_reset, 0, width, true)
    }
}

pub(crate) fn strip_osc133_zone_prefix(line: &str) -> String {
    let mut s = line;
    loop {
        let mut stripped: Option<&str> = None;
        for marker in ["\x1b]133;A", "\x1b]133;B", "\x1b]133;C"] {
            if let Some(rest) = s.strip_prefix(marker) {
                if let Some(after) = rest.strip_prefix('\x07') {
                    stripped = Some(after);
                    break;
                }
                if let Some(after) = rest.strip_prefix("\x1b\\") {
                    stripped = Some(after);
                    break;
                }
            }
        }
        match stripped {
            Some(rest) => s = rest,
            None => return s.to_string(),
        }
    }
}

fn is_osc133_prompt_start(line: &str) -> bool {
    if let Some(rest) = line.strip_prefix("\x1b]133;A") {
        rest.starts_with('\x07') || rest.starts_with("\x1b\\")
    } else {
        false
    }
}

fn parse_cell_size_response(data: &str) -> Option<(u32, u32)> {
    // \x1b[6;<rows>;<cols>t
    let body = data.strip_prefix("\x1b[6;")?.strip_suffix('t')?;
    let (h, w) = body.split_once(';')?;
    Some((w.parse().ok()?, h.parse().ok()?))
}

// ---------------------------------------------------------------------------
// Mouse parsing
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct ParsedMouse {
    pub button_bits: u32,
    pub x: usize,
    pub y: usize,
    pub release: bool,
    pub legacy: bool,
}

impl ParsedMouse {
    pub fn wheel_dir(&self) -> Option<i32> {
        if self.button_bits & 64 == 0 {
            return None;
        }
        match self.button_bits & 3 {
            0 => Some(-1),
            1 => Some(1),
            _ => None,
        }
    }
    pub fn wheel_delta(&self) -> Option<i32> {
        self.wheel_dir()
    }
    pub fn event_type(&self) -> TuiMouseEventType {
        if self.release {
            TuiMouseEventType::Release
        } else if self.button_bits & 32 != 0 {
            if self.button_bits & 3 == 3 {
                TuiMouseEventType::Move
            } else {
                TuiMouseEventType::Drag
            }
        } else {
            TuiMouseEventType::Press
        }
    }
}

pub fn parse_mouse_sequence(data: &str) -> Option<ParsedMouse> {
    // SGR: \x1b[<b;x;y[mM]
    if let Some(body) = data.strip_prefix("\x1b[<") {
        let (release, num_part) = if let Some(p) = body.strip_suffix('m') {
            (true, p)
        } else {
            let p = body.strip_suffix('M')?;
            (false, p)
        };
        let parts: Vec<&str> = num_part.split(';').collect();
        if parts.len() != 3 {
            return None;
        }
        let bits: u32 = parts[0].parse().ok()?;
        let x: usize = parts[1].parse().ok()?;
        let y: usize = parts[2].parse().ok()?;
        return Some(ParsedMouse {
            button_bits: bits,
            x: x.saturating_sub(1),
            y: y.saturating_sub(1),
            release,
            legacy: false,
        });
    }
    // Legado X10: ESC [ M + 3 bytes.
    let bytes = data.as_bytes();
    if bytes.len() == 6 && &data[..3] == "\x1b[M" {
        let button = (bytes[3].saturating_sub(32)) as u32;
        let x = bytes[4].saturating_sub(33) as usize;
        let y = bytes[5].saturating_sub(33) as usize;
        return Some(ParsedMouse {
            button_bits: button,
            x,
            y,
            release: false,
            legacy: true,
        });
    }
    None
}

pub fn is_mouse_sequence(data: &str) -> bool {
    data.starts_with("\x1b[<") || data.starts_with("\x1b[M")
}

fn word_bounds_in_line(line: &str, col: usize) -> Option<(usize, usize)> {
    let stripped = utils::strip_terminal_sequences(line);
    let mut segments: Vec<(String, usize, usize, bool)> = Vec::new();
    let mut cursor = 0usize;
    let mut offset = 0usize;
    for seg in stripped.split_word_bounds() {
        let w = utils::visible_width(seg);
        let wordlike = seg.chars().any(|c| c.is_alphanumeric() || c == '_');
        segments.push((seg.to_string(), cursor, cursor + w, wordlike));
        cursor += w;
        offset += seg.len();
    }
    let _ = offset;
    if segments.is_empty() {
        return None;
    }
    let mut idx = segments
        .iter()
        .position(|(_, s, e, _)| col >= *s && col < *e)
        .unwrap_or(segments.len() - 1);
    if !segments[idx].3 {
        // Procura o word-like mais próximo.
        let found = segments
            .iter()
            .position(|(_t, s, e, wl)| *wl && col >= *s && col < *e);
        idx = found?;
    }
    const JOINERS: &str = "-+\\~_.";
    let mut start_idx = idx;
    let mut end_idx = idx;
    loop {
        let mut grew = false;
        if start_idx > 0 {
            let prev = &segments[start_idx - 1];
            let is_joiner = prev.0.chars().all(|c| JOINERS.contains(c));
            if is_joiner && start_idx >= 2 && segments[start_idx - 2].3 {
                start_idx -= 2;
                grew = true;
            }
        }
        if end_idx + 1 < segments.len() {
            let next = &segments[end_idx + 1];
            let is_joiner = next.0.chars().all(|c| JOINERS.contains(c));
            if is_joiner && end_idx + 2 < segments.len() && segments[end_idx + 2].3 {
                end_idx += 2;
                grew = true;
            }
        }
        if !grew {
            break;
        }
    }
    Some((segments[start_idx].1, segments[end_idx].2))
}

fn apply_highlight_range(
    line: &str,
    start_col: usize,
    end_col: usize,
    style: &Rc<dyn Fn(&str) -> String>,
) -> String {
    let mut out = String::new();
    let mut col = 0usize;
    let mut run = String::new();
    let mut in_run = false;
    let mut i = 0usize;
    let bytes = line.as_bytes();
    let flush = |run: &mut String, out: &mut String, in_run: &mut bool| {
        if *in_run && !run.is_empty() {
            out.push_str(&(*style)(run));
            run.clear();
        }
        *in_run = false;
    };
    while i < line.len() {
        let n = utils::ansi_code_len(line, i);
        if n > 0 {
            if in_run && !run.is_empty() {
                out.push_str(&(*style)(&std::mem::take(&mut run)));
            }
            out.push_str(&line[i..i + n]);
            i += n;
            continue;
        }
        let g = match line[i..].grapheme_indices(true).next() {
            Some((_, g)) => g,
            None => break,
        };
        let gw = utils::grapheme_width(g);
        let inside = col >= start_col && col < end_col;
        if inside {
            in_run = true;
            run.push_str(g);
        } else {
            flush(&mut run, &mut out, &mut in_run);
            out.push_str(g);
        }
        col += gw;
        i += g.len();
    }
    flush(&mut run, &mut out, &mut in_run);
    let _ = bytes;
    out
}

fn apply_inverse_range(line: &str, start_col: usize, end_col: usize) -> String {
    let mut out = String::new();
    let mut col = 0usize;
    let mut in_sel = false;
    let mut i = 0usize;
    while i < line.len() {
        let n = utils::ansi_code_len(line, i);
        if n > 0 {
            let code = &line[i..i + n];
            out.push_str(code);
            if in_sel && code.ends_with('m') {
                out.push_str("\x1b[7m");
            }
            i += n;
            continue;
        }
        let g = match line[i..].grapheme_indices(true).next() {
            Some((_, g)) => g,
            None => break,
        };
        let gw = utils::grapheme_width(g);
        let inside = col >= start_col && col < end_col;
        if inside && !in_sel {
            out.push_str("\x1b[7m");
            in_sel = true;
        } else if !inside && in_sel {
            out.push_str("\x1b[27m");
            in_sel = false;
        }
        out.push_str(g);
        col += gw;
        i += g.len();
    }
    if in_sel {
        out.push_str("\x1b[27m");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pi_tui::components::scroll_view::ScrollView;
    use crate::pi_tui::components::text::Text;
    use crate::pi_tui::terminal::MockTerminal;
    use crate::pi_tui::tui::Container;

    fn test_alt(rows: usize) -> (TuiAltScreen, std::rc::Rc<std::cell::RefCell<Vec<String>>>) {
        crate::pi_tui::keys::set_kitty_protocol_active(false);
        let kb = Rc::new(KeybindingsManager::new());
        let mock = MockTerminal::new(20, rows);
        let out = mock.output_handle();
        (
            TuiAltScreen::new(Box::new(mock), kb, TuiAltScreenOptions::default()),
            out,
        )
    }

    #[test]
    fn enter_exit_sequences_and_diff() {
        let (mut alt, out_handle) = test_alt(5);
        let mut container = Container::new();
        container.add_child(Box::new(Text::new("hello", 0, 0)));
        alt.set_layout_root(Box::new(container));
        alt.start();
        alt.render_now(false);
        let out = out_handle.borrow().join("");
        assert!(out.contains("\x1b[?1049h"), "{out:?}");
        assert!(out.contains("hello"), "{out:?}");
        assert!(out.contains("\x1b[?2026h"), "{out:?}");
        alt.stop();
        let out2 = out_handle.borrow().join("");
        assert!(out2.contains("\x1b[?1049l"), "{out2:?}");
    }

    #[test]
    fn line_resets_preserva_reset_em_largura_exata() {
        // Linhas do balão do usuário têm exatamente `width` colunas; o
        // slice incondicional descartava o SEGMENT_RESET e o fundo vazava
        // para as linhas seguintes no terminal.
        let line = format!("\x1b[48;2;64;53;42m{}\x1b[49m", "x".repeat(20));
        let out = apply_line_resets_line(&line, 20);
        assert!(out.ends_with(SEGMENT_RESET), "reset perdido: {out:?}");

        // Linha mais longa que a largura continua cortada (como no TS).
        let long = apply_line_resets_line(&"y".repeat(30), 20);
        assert_eq!(utils::visible_width(&long), 20, "{long:?}");

        // Linha curta mantém o reset anexado.
        let short = apply_line_resets_line("oi", 20);
        assert!(short.ends_with(SEGMENT_RESET), "{short:?}");
    }

    #[test]
    fn clique_no_header_do_grupo_alterna_expansao_mesmo_rolado() {
        use crate::app::ToolCallGroup;
        let (mut alt, _out) = test_alt(8);
        // 30 linhas de preenchimento antes do grupo: header fora do topo do
        // conteúdo (scroll_top > 0), como numa sessão longa real.
        let mut history = Container::new();
        for i in 0..30 {
            history.add_child(Box::new(Text::new(&format!("filler {i}"), 0, 0)));
        }
        let group = ToolCallGroup::new(false, Rc::new(|| {}));
        group.borrow_mut().append("detalhe-da-tool", "call");
        history.add_child(Box::new(Shared(group.clone())));
        let scroll = ScrollView::new(
            Box::new(history),
            super::super::components::scroll_view::ScrollViewOptions {
                follow: super::super::components::scroll_view::FollowMode::End,
                primary: true,
                ..Default::default()
            },
        );
        alt.set_layout_root(Box::new(scroll));
        alt.start();
        alt.render_now(false);
        assert!(!group.borrow().expanded);
        // Linha da tela onde o header aparece no frame anterior.
        let row = alt
            .previous_screen
            .iter()
            .position(|l| l.contains("tool call"))
            .expect("header do grupo visível no frame");
        let y = row + 1; // SGR é 1-based
        alt.process_input_now(&format!("\x1b[<0;2;{y}M"));
        alt.process_input_now(&format!("\x1b[<0;2;{y}m"));
        alt.render_now(false);
        assert!(
            group.borrow().expanded,
            "clique no header deveria expandir (scroll_top={})",
            alt.previous_screen.len()
        );
        alt.stop();
    }

    #[test]
    fn mouse_parse_sgr_and_legacy() {
        let m = parse_mouse_sequence("\x1b[<0;10;5M").unwrap();
        assert_eq!((m.x, m.y, m.release), (9, 4, false));
        let w = parse_mouse_sequence("\x1b[<65;3;3M").unwrap();
        assert_eq!(w.wheel_dir(), Some(1));
        let up = parse_mouse_sequence("\x1b[<64;3;3M").unwrap();
        assert_eq!(up.wheel_dir(), Some(-1));
        let l = parse_mouse_sequence("\x1b[M !!").unwrap();
        assert_eq!(l.x, 0);
    }

    #[test]
    fn search_open_and_navigate() {
        let (mut alt, _out) = test_alt(10);
        let mut lines = String::new();
        for i in 0..20 {
            lines.push_str(&format!("line {} needle\n", i));
        }
        let mut container = Container::new();
        container.add_child(Box::new(Text::new(lines.trim_end(), 0, 0)));
        let scroll = ScrollView::new(
            Box::new(container),
            super::super::components::scroll_view::ScrollViewOptions {
                follow: super::super::components::scroll_view::FollowMode::End,
                primary: true,
                ..Default::default()
            },
        );
        alt.set_layout_root(Box::new(scroll));
        alt.start();
        alt.render_now(false);
        alt.process_input_now("\x06"); // ctrl+f
        assert!(alt.search.is_some());
        // Digita "needle"
        for ch in "needle".chars() {
            alt.process_input_now(&ch.to_string());
        }
        alt.render_now(false);
        let found = alt.search.as_ref().map_or(0, |s| s.matches.len());
        assert!(found >= 20, "matches={found}");
        alt.process_input_now("\x1b"); // esc fecha (searchClose)
        assert!(alt.search.is_none());
        alt.stop();
    }
}
