//! Port de `components/loader.ts` (estende `Text("", 1, 0)` com linha vazia
//! inicial). O timer TS vira `tick` dirigido pelo loop principal.

use super::text::Text;
use super::ThemeFn;
use crate::pi_tui::tui::{Component, InputContext, RequestRenderFn};
use std::time::{Duration, Instant};

pub const DEFAULT_FRAMES: &[&str] = &["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];
pub const DEFAULT_INTERVAL_MS: u64 = 80;

#[derive(Debug, Clone, Default)]
pub struct LoaderIndicatorOptions {
    pub frames: Option<Vec<String>>,
    pub interval_ms: Option<u64>,
}

pub struct Loader {
    text: Text,
    frames: Vec<String>,
    interval_ms: u64,
    current_frame: usize,
    spinner_color_fn: ThemeFn,
    message_color_fn: ThemeFn,
    message: String,
    render_indicator_verbatim: bool,
    running: bool,
    started_at: Option<Instant>,
    last_shown_frame: usize,
    #[allow(dead_code)]
    ui_request_render: Option<RequestRenderFn>,
}

impl Loader {
    pub fn new(
        ui_request_render: Option<RequestRenderFn>,
        spinner_color_fn: ThemeFn,
        message_color_fn: ThemeFn,
        message: &str,
        indicator: Option<LoaderIndicatorOptions>,
    ) -> Self {
        let mut loader = Self {
            text: Text::new("", 1, 0),
            frames: DEFAULT_FRAMES.iter().map(|s| s.to_string()).collect(),
            interval_ms: DEFAULT_INTERVAL_MS,
            current_frame: 0,
            spinner_color_fn,
            message_color_fn,
            message: message.to_string(),
            render_indicator_verbatim: false,
            running: false,
            started_at: None,
            last_shown_frame: 0,
            ui_request_render,
        };
        loader.set_indicator(indicator);
        loader
    }

    pub fn set_indicator(&mut self, indicator: Option<LoaderIndicatorOptions>) {
        // `!== undefined` no TS: objeto presente (mesmo vazio) => verbatim.
        self.render_indicator_verbatim = indicator.is_some();
        if let Some(ind) = indicator {
            if let Some(frames) = ind.frames {
                self.frames = frames;
            }
            if let Some(ms) = ind.interval_ms {
                self.interval_ms = ms.max(1);
            }
        }
        self.current_frame = 0;
        self.last_shown_frame = 0;
        self.started_at = Some(Instant::now());
        self.update_display();
    }

    pub fn start(&mut self) {
        self.running = true;
        self.current_frame = 0;
        self.last_shown_frame = 0;
        self.started_at = Some(Instant::now());
        self.update_display();
    }

    pub fn stop(&mut self) {
        self.running = false;
    }

    pub fn is_running(&self) -> bool {
        self.running
    }

    pub fn set_message(&mut self, message: &str) {
        self.message = message.to_string();
        self.update_display();
    }

    fn current_frame_text(&self) -> String {
        if self.frames.is_empty() {
            return (self.message_color_fn)(&self.message);
        }
        let frame = &self.frames[self.current_frame % self.frames.len()];
        let styled = if self.render_indicator_verbatim {
            frame.clone()
        } else {
            (self.spinner_color_fn)(frame)
        };
        format!("{} {}", styled, (self.message_color_fn)(&self.message))
    }

    fn update_display(&mut self) {
        let display = self.current_frame_text();
        self.text.set_text(&display);
    }
}

impl Component for Loader {
    fn render(&mut self, width: usize) -> Vec<String> {
        let mut lines = vec![String::new()];
        lines.extend(self.text.render(width));
        lines
    }

    fn invalidate(&mut self) {
        self.update_display();
        self.text.invalidate();
    }

    fn tick(&mut self, now: Instant, _ctx: &InputContext) -> bool {
        if !self.running || self.frames.len() <= 1 {
            return false;
        }
        let Some(started) = self.started_at else {
            return false;
        };
        let elapsed = now.duration_since(started);
        let idx =
            (elapsed.as_millis() as u64 / self.interval_ms.max(1)) as usize % self.frames.len();
        if idx != self.last_shown_frame {
            self.last_shown_frame = idx;
            self.current_frame = idx;
            self.update_display();
            let _ = Duration::from_millis(self.interval_ms);
            return true;
        }
        false
    }

    fn intrinsic_height(&mut self, width: usize) -> usize {
        self.render(width).len()
    }
}
