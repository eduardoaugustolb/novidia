//! Port de `pi-tui/tui-main-screen.ts`: modo regular (scrollback) com diff.

use super::keybindings::KeybindingsManager;
use super::terminal::{Terminal, TerminalEvent};
use super::terminal_image::{self, ImageProtocol};
use super::tui::{
    extract_cursor_position, resolve_fake_cursors, Component, InputListenerResult, TuiCore,
    CURSOR_MARKER, SEGMENT_RESET,
};
use super::tui_alt_screen::{
    composite_overlays, strip_osc133_zone_prefix, BEGIN_SYNCHRONIZED_OUTPUT,
    END_SYNCHRONIZED_OUTPUT,
};
use super::utils;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

const BOUNDED_WRITER_LIMIT: usize = 1_048_576;

#[derive(Debug, Clone)]
pub struct TuiMainScreenRenderState {
    pub previous_lines: Vec<String>,
    pub previous_raw_lines: Vec<String>,
    pub previous_width: i32,
    pub previous_height: i32,
    pub cursor_row: i32,
    pub hardware_cursor_row: i32,
    pub max_lines_rendered: usize,
    pub previous_viewport_top: usize,
}

struct BoundedTerminalWriter {
    buffer: String,
}

impl BoundedTerminalWriter {
    fn new() -> Self {
        Self {
            buffer: String::new(),
        }
    }
    fn write(&mut self, data: &str, terminal: &mut dyn Terminal) {
        self.buffer.push_str(data);
        while self.buffer.len() >= BOUNDED_WRITER_LIMIT {
            let mut cut = BOUNDED_WRITER_LIMIT;
            while cut > 0 && !self.buffer.is_char_boundary(cut) {
                cut -= 1;
            }
            if cut == 0 {
                break;
            }
            let chunk: String = self.buffer.drain(..cut).collect();
            terminal.write(&chunk);
        }
    }
    fn flush(&mut self, terminal: &mut dyn Terminal) {
        if !self.buffer.is_empty() {
            let data = std::mem::take(&mut self.buffer);
            terminal.write(&data);
        }
    }
}

pub struct TuiMainScreen {
    pub core: TuiCore,
    terminal: Box<dyn Terminal>,
    previous_lines: Vec<String>,
    previous_raw_lines: Vec<String>,
    previous_width: i32,
    previous_height: i32,
    cursor_row: i32,
    hardware_cursor_row: i32,
    max_lines_rendered: usize,
    previous_viewport_top: usize,
    started: bool,
    pub tick_callback: Option<Rc<dyn Fn()>>,
    quit_flag: Option<Rc<AtomicBool>>,
    notifications_enabled: bool,
}

impl TuiMainScreen {
    pub fn new(terminal: Box<dyn Terminal>, kb: Rc<KeybindingsManager>) -> Self {
        Self {
            core: TuiCore::new(kb),
            terminal,
            previous_lines: Vec::new(),
            previous_raw_lines: Vec::new(),
            previous_width: -1,
            previous_height: -1,
            cursor_row: -1,
            hardware_cursor_row: 0,
            max_lines_rendered: 0,
            previous_viewport_top: 0,
            started: false,
            tick_callback: None,
            quit_flag: None,
            notifications_enabled: false,
        }
    }

    pub fn set_tick_callback(&mut self, cb: Rc<dyn Fn()>) {
        self.tick_callback = Some(cb);
    }

    pub fn set_quit_flag(&mut self, flag: Rc<AtomicBool>) {
        self.quit_flag = Some(flag);
    }

    fn is_quit_requested(&self) -> bool {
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

    pub fn set_terminal_color_scheme_notifications(&mut self, enabled: bool) {
        self.notifications_enabled = enabled;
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

    pub fn capture_render_state(&self) -> TuiMainScreenRenderState {
        TuiMainScreenRenderState {
            previous_lines: self.previous_lines.clone(),
            previous_raw_lines: self.previous_raw_lines.clone(),
            previous_width: self.previous_width,
            previous_height: self.previous_height,
            cursor_row: self.cursor_row,
            hardware_cursor_row: self.hardware_cursor_row,
            max_lines_rendered: self.max_lines_rendered,
            previous_viewport_top: self.previous_viewport_top,
        }
    }

    pub fn restore_render_state(&mut self, state: TuiMainScreenRenderState) {
        self.previous_lines = state
            .previous_lines
            .into_iter()
            .map(|l| {
                if terminal_image::is_image_line(&l) {
                    String::new()
                } else {
                    l
                }
            })
            .collect();
        self.previous_raw_lines = state
            .previous_raw_lines
            .into_iter()
            .map(|l| {
                if terminal_image::is_image_line(&l) {
                    String::new()
                } else {
                    l
                }
            })
            .collect();
        self.previous_width = state.previous_width;
        self.previous_height = state.previous_height;
        self.cursor_row = state.cursor_row;
        self.hardware_cursor_row = state.hardware_cursor_row;
        self.max_lines_rendered = state.max_lines_rendered;
        self.previous_viewport_top = state.previous_viewport_top;
    }

    pub fn start(&mut self) {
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
        self.stop_with_options(false);
    }

    pub fn stop_with_options(&mut self, preserve_screen: bool) {
        if self.core.is_stopped() {
            return;
        }
        self.core.set_stopped(true);
        if self.notifications_enabled {
            self.terminal.write("\x1b[?2031l");
        }
        if !preserve_screen && !self.previous_lines.is_empty() {
            self.terminal.write(" ");
            self.terminal.move_by(self.previous_lines.len() as i32);
            self.terminal.write("\r\n");
        }
        self.terminal.show_cursor();
        self.terminal.stop();
        self.started = false;
    }

    pub fn run(&mut self) {
        self.start();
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
                Some(TerminalEvent::Resize) => self.core.request_render(false),
                None => {}
            }
            let now = Instant::now();
            if self.core.tick_children(now) {
                self.core.request_render(false);
            }
            if had_input {
                self.core.content_changed = true;
                self.core.render_requested = true;
            }
            if let Some(cb) = &self.tick_callback {
                cb();
            }
            self.core.sync_render_flags();
            if self.core.render_requested {
                let due = self.core.force_render_requested
                    || had_input
                    || self
                        .core
                        .last_render_at
                        .is_none_or(|t| t.elapsed() >= Duration::from_millis(16));
                if due {
                    if self.core.force_render_requested {
                        self.previous_width = -1;
                        self.previous_height = -1;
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

    fn handle_raw_input(&mut self, data: &str) {
        if self.core.consume_terminal_color_response(data) {
            return;
        }
        if let Some(cb) = &self.core.on_terminal_color_scheme_change {
            if let Some(scheme) = parse_scheme(data) {
                cb(scheme);
                return;
            }
        }
        let mut current = data.to_string();
        for listener in self.core.listeners.clone() {
            match listener(&current) {
                InputListenerResult::Consume => return,
                InputListenerResult::Rewrite(next) => current = next,
                InputListenerResult::Pass => {}
            }
        }
        let _ = self.core.deliver_to_focused(&current);
    }

    pub fn render_now(&mut self, force: bool) {
        if force {
            self.previous_lines.clear();
            self.previous_width = -1;
            self.previous_height = -1;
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

    fn render_children(&mut self, width: usize) -> Vec<String> {
        let mut lines: Vec<String> = Vec::new();
        for child in &mut self.core.children {
            lines.extend(child.render(width));
        }
        lines
    }

    fn is_termux(&self) -> bool {
        std::env::var_os("TERMUX_VERSION").is_some()
    }

    fn do_render(&mut self) {
        if self.core.is_stopped() {
            return;
        }
        let width = self.terminal.columns().max(1);
        let height = self.terminal.rows().max(1);
        let width_changed = self.previous_width != width as i32;
        let height_changed = self.previous_height != height as i32;

        let mut new_lines = self.render_children(width);
        for line in &mut new_lines {
            if line.starts_with("\x1b]133;") {
                *line = strip_osc133_zone_prefix(line);
            }
        }
        let show_hw = self.core.get_show_hardware_cursor();
        resolve_fake_cursors(&mut new_lines, show_hw);
        if !self.core.overlays.is_empty() {
            composite_overlays(&mut new_lines, &mut self.core, width, height);
        }
        let cursor_pos = extract_cursor_position(&mut new_lines, height);

        // Processa linhas.
        let mut processed: Vec<String> = Vec::with_capacity(new_lines.len());
        for (i, raw) in new_lines.iter().enumerate() {
            if !width_changed {
                if let (Some(prev_raw), Some(prev)) =
                    (self.previous_raw_lines.get(i), self.previous_lines.get(i))
                {
                    if prev_raw == raw {
                        processed.push(prev.clone());
                        continue;
                    }
                }
            }
            if terminal_image::is_image_line(raw) {
                processed.push(raw.clone());
            } else {
                let cleaned = raw.replace(CURSOR_MARKER, "");
                let truncated = if utils::visible_width(&cleaned) > width {
                    utils::slice_by_column(&cleaned, 0, width, false)
                } else {
                    cleaned
                };
                let normalized = utils::normalize_terminal_output(&truncated);
                processed.push(format!("{}{}", normalized, SEGMENT_RESET));
            }
        }
        let total = processed.len();

        // Gatilhos de full render.
        let first_frame = self.previous_lines.is_empty() && !width_changed && !height_changed;
        if first_frame {
            self.full_render(&processed, false, width, height, cursor_pos);
        } else if width_changed
            || (height_changed && !self.is_termux())
            || (self.core.clear_on_shrink
                && total < self.max_lines_rendered
                && self.core.overlays.is_empty())
        {
            self.full_render(&processed, true, width, height, cursor_pos);
        } else {
            self.diff_render(&processed, width, height, cursor_pos);
        }

        self.previous_raw_lines = new_lines;
        self.previous_width = width as i32;
        self.previous_height = height as i32;
        self.core.render_requested = false;
        self.core.force_render_requested = false;
    }

    fn full_render(
        &mut self,
        lines: &[String],
        clear: bool,
        width: usize,
        height: usize,
        cursor_pos: Option<(usize, usize)>,
    ) {
        let mut writer = BoundedTerminalWriter::new();
        writer.write(BEGIN_SYNCHRONIZED_OUTPUT, &mut *self.terminal);
        if clear {
            let seqs = collect_delete_image_seqs(&self.previous_lines.clone(), None);
            for seq in &seqs {
                writer.write(seq, &mut *self.terminal);
            }
            writer.write("\x1b[2J\x1b[H\x1b[3J", &mut *self.terminal);
        }
        let mut i = 0usize;
        while i < lines.len() {
            let line = &lines[i];
            if i > 0 {
                writer.write("\r\n", &mut *self.terminal);
            }
            let extent = image_line_extent(line);
            if extent > 1 {
                for _ in 0..extent - 1 {
                    writer.write("\r\n", &mut *self.terminal);
                }
                writer.write(&format!("\x1b[{}A", extent - 1), &mut *self.terminal);
                writer.write(line, &mut *self.terminal);
                writer.write(&format!("\x1b[{}B", extent - 1), &mut *self.terminal);
                i += extent;
            } else {
                writer.write(line, &mut *self.terminal);
                i += 1;
            }
        }
        writer.write(END_SYNCHRONIZED_OUTPUT, &mut *self.terminal);
        writer.flush(&mut *self.terminal);

        self.previous_lines = lines.to_vec();
        self.cursor_row = if lines.is_empty() {
            -1
        } else {
            lines.len() as i32 - 1
        };
        self.hardware_cursor_row = if lines.is_empty() {
            0
        } else {
            lines.len() as i32 - 1
        };
        self.max_lines_rendered = self.max_lines_rendered.max(lines.len());
        self.previous_viewport_top = (height.max(lines.len())).saturating_sub(height);
        self.position_hardware_cursor(cursor_pos, lines.len(), width);
    }

    fn diff_render(
        &mut self,
        lines: &[String],
        width: usize,
        height: usize,
        cursor_pos: Option<(usize, usize)>,
    ) {
        let prev_len = self.previous_lines.len();
        let total = lines.len();
        let mut first: Option<usize> = None;
        let mut last: Option<usize> = None;
        let max_len = prev_len.max(total);
        for i in 0..max_len {
            let new = lines.get(i).cloned().unwrap_or_default();
            let old = self.previous_lines.get(i).cloned().unwrap_or_default();
            if new != old {
                if first.is_none() {
                    first = Some(i);
                }
                last = Some(i);
            }
        }
        let (mut first_changed, mut last_changed) = match (first, last) {
            (Some(f), Some(l)) => (f, l),
            _ => {
                self.previous_lines = lines.to_vec();
                self.position_hardware_cursor(cursor_pos, total, width);
                return;
            }
        };
        if total > prev_len && first_changed >= prev_len {
            first_changed = prev_len;
            last_changed = total - 1;
        }
        // Expande para cobrir blocos de imagem inteiros.
        expand_image_range(
            lines,
            &self.previous_lines,
            &mut first_changed,
            &mut last_changed,
        );

        if first_changed < self.previous_viewport_top {
            self.full_render(lines, true, width, height, cursor_pos);
            return;
        }

        let mut writer = BoundedTerminalWriter::new();
        writer.write(BEGIN_SYNCHRONIZED_OUTPUT, &mut *self.terminal);
        {
            let seqs = collect_delete_image_seqs(
                &self.previous_lines.clone(),
                Some((first_changed, last_changed)),
            );
            for seq in &seqs {
                writer.write(seq, &mut *self.terminal);
            }
        }

        let mut prev_top = self.previous_viewport_top;
        let mut hardware = self.hardware_cursor_row.max(0) as usize;
        let mut append_start = false;
        let prev_bottom = prev_top + height.saturating_sub(1);
        if first_changed > prev_bottom {
            let down_to_bottom = prev_bottom.saturating_sub(hardware);
            if down_to_bottom > 0 {
                writer.write(&format!("\x1b[{}B", down_to_bottom), &mut *self.terminal);
            }
            let scroll = first_changed - prev_bottom;
            for _ in 0..scroll {
                writer.write("\r\n", &mut *self.terminal);
            }
            append_start = true;
            prev_top += scroll;
            hardware = prev_top + height.saturating_sub(1);
        }
        // Move para a primeira linha alterada.
        if hardware < first_changed {
            writer.write(
                &format!("\x1b[{}B", first_changed - hardware),
                &mut *self.terminal,
            );
        } else if hardware > first_changed {
            writer.write(
                &format!("\x1b[{}A", hardware - first_changed),
                &mut *self.terminal,
            );
        }
        hardware = first_changed;
        // append_start: os \r\n do scroll já posicionaram na linha alvo.
        writer.write(if append_start { "" } else { "\r" }, &mut *self.terminal);

        let end_written = last_changed.min(total.saturating_sub(1));
        let mut written = 0usize;
        let mut idx = first_changed;
        while idx <= end_written && idx < total {
            if idx > first_changed {
                writer.write("\r\n", &mut *self.terminal);
            }
            let line = &lines[idx];
            let extent = image_line_extent(line);
            writer.write("\x1b[2K", &mut *self.terminal);
            if extent > 1 {
                for _ in 1..extent {
                    writer.write("\r\n\x1b[2K", &mut *self.terminal);
                }
                writer.write(&format!("\x1b[{}A", extent - 1), &mut *self.terminal);
                writer.write(line, &mut *self.terminal);
                writer.write(&format!("\x1b[{}B", extent - 1), &mut *self.terminal);
                hardware = idx + extent - 1;
                idx += extent;
                written += 1;
            } else {
                writer.write(line, &mut *self.terminal);
                hardware = idx;
                idx += 1;
                written += 1;
            }
        }
        let _ = written;

        if total < prev_len {
            let extra = prev_len - total;
            for _ in 0..extra {
                writer.write("\r\n\x1b[2K", &mut *self.terminal);
                hardware += 1;
            }
            if extra > 0 {
                writer.write(&format!("\x1b[{}A", extra), &mut *self.terminal);
                hardware -= extra;
            }
        }
        writer.write(END_SYNCHRONIZED_OUTPUT, &mut *self.terminal);
        writer.flush(&mut *self.terminal);

        let final_row = if total == 0 { 0 } else { total - 1 };
        self.cursor_row = if total == 0 { -1 } else { total as i32 - 1 };
        self.hardware_cursor_row = hardware as i32;
        self.max_lines_rendered = self.max_lines_rendered.max(total);
        let min_top = (final_row as i64 - height as i64 + 1).max(0) as usize;
        self.previous_viewport_top = prev_top.max(min_top);
        self.previous_lines = lines.to_vec();
        self.position_hardware_cursor(cursor_pos, total, width);
        let _ = width;
    }

    fn position_hardware_cursor(
        &mut self,
        pos: Option<(usize, usize)>,
        total: usize,
        width: usize,
    ) {
        let Some((mut row, col)) = pos else {
            self.terminal.hide_cursor();
            return;
        };
        if total == 0 {
            self.terminal.hide_cursor();
            return;
        }
        if row >= total {
            row = total - 1;
        }
        let col = col.min(width);
        let delta = row as i32 - self.hardware_cursor_row;
        if delta != 0 {
            self.terminal.move_by(delta);
        }
        self.hardware_cursor_row = row as i32;
        self.terminal.write(&format!("\x1b[{}G", col + 1));
        if self.core.get_show_hardware_cursor() {
            self.terminal.show_cursor();
        } else {
            self.terminal.hide_cursor();
        }
    }
}

fn collect_delete_image_seqs(lines: &[String], range: Option<(usize, usize)>) -> Vec<String> {
    if terminal_image::get_capabilities().images != Some(ImageProtocol::Kitty) {
        return Vec::new();
    }
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    let slice: &[String] = match range {
        Some((first, last)) => {
            let end = last.min(lines.len().saturating_sub(1));
            let start = first.min(lines.len());
            if start > end || lines.is_empty() {
                &[]
            } else {
                &lines[start..=end]
            }
        }
        None => lines,
    };
    for line in slice {
        for id in parse_kitty_ids(line) {
            if seen.insert(id) {
                out.push(terminal_image::delete_kitty_image(id));
            }
        }
    }
    out
}

fn parse_scheme(data: &str) -> Option<super::terminal_colors::TerminalColorScheme> {
    super::terminal_colors::parse_terminal_color_scheme_report(data)
}

fn parse_kitty_ids(line: &str) -> Vec<u32> {
    let mut ids = Vec::new();
    let mut rest = line;
    while let Some(idx) = rest.find("\x1b_G") {
        let after = &rest[idx + 3..];
        let param_end = after.find(';').unwrap_or(after.len());
        let params = &after[..param_end];
        for part in params.split(',') {
            if let Some(v) = part.strip_prefix("i=") {
                if let Ok(id) = v.parse() {
                    ids.push(id);
                }
            }
        }
        if param_end >= after.len() {
            break;
        }
        rest = &after[param_end..];
    }
    ids
}

fn image_line_extent(line: &str) -> usize {
    if !terminal_image::is_image_line(line) {
        return 1;
    }
    if let Some(id) = parse_kitty_ids(line).first() {
        if let Some((_, rows)) = terminal_image::kitty_image_size(*id) {
            return rows.max(1);
        }
    }
    // r=<rows> nos parâmetros Kitty.
    if let Some(idx) = line.find("\x1b_G") {
        let after = &line[idx + 3..];
        let params = after.split(';').next().unwrap_or("");
        for part in params.split(',') {
            if let Some(v) = part.strip_prefix("r=") {
                if let Ok(n) = v.parse::<usize>() {
                    return n.max(1);
                }
            }
        }
    }
    1
}

fn expand_image_range(
    new_lines: &[String],
    old_lines: &[String],
    first: &mut usize,
    last: &mut usize,
) {
    loop {
        let mut grew = false;
        for i in *first..=*last {
            for lines in [new_lines, old_lines] {
                if let Some(line) = lines.get(i) {
                    let extent = image_line_extent(line);
                    if extent > 1 {
                        let end = i + extent - 1;
                        if end > *last && end < lines.len() {
                            *last = end;
                            grew = true;
                        }
                    }
                }
            }
        }
        if !grew {
            break;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pi_tui::components::text::Text;
    use crate::pi_tui::terminal::MockTerminal;

    #[test]
    fn renders_and_diffs() {
        crate::pi_tui::keys::set_kitty_protocol_active(false);
        let kb = Rc::new(KeybindingsManager::new());
        let mock = MockTerminal::new(20, 10);
        let out_handle = mock.output_handle();
        let mut screen = TuiMainScreen::new(Box::new(mock), kb);
        let text_handle = Rc::new(std::cell::RefCell::new(Text::new("hello", 0, 0)));
        let shared = super::super::tui::Shared(text_handle.clone());
        let id = shared.id();
        screen.add_child(Box::new(shared));
        screen.set_focus(Some(id));
        screen.start();
        screen.render_now(false);
        let out1 = out_handle.borrow().join("");
        assert!(out1.contains("hello"), "{out1:?}");
        assert!(out1.contains("\x1b[?2026h"));
        text_handle.borrow_mut().set_text("world");
        screen.render_now(false);
        let out2 = out_handle.borrow().join("");
        assert!(out2.contains("world"), "{out2:?}");
        screen.stop_with_options(false);
        let out3 = out_handle.borrow().join("");
        assert!(out3.contains("\r\n"), "{out3:?}");
    }
}
