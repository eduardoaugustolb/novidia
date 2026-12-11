//! Port de `components/alt-screen-flash.ts`.

use crate::pi_tui::utils;
use std::time::{Duration, Instant};

struct FlashEntry {
    message: String,
    expires_at: Instant,
}

pub struct AltScreenFlashContainer {
    entries: Vec<FlashEntry>,
}

impl AltScreenFlashContainer {
    pub fn new() -> Self {
        Self {
            entries: Vec::new(),
        }
    }

    pub fn flash(&mut self, message: &str) {
        self.flash_with_duration(message, 1000);
    }

    pub fn flash_with_duration(&mut self, message: &str, duration_ms: u64) {
        self.entries.push(FlashEntry {
            message: message.to_string(),
            expires_at: Instant::now() + Duration::from_millis(duration_ms),
        });
    }

    /// Remove expirados; retorna true se algo mudou (re-render).
    pub fn tick(&mut self, now: Instant) -> bool {
        let before = self.entries.len();
        self.entries.retain(|e| e.expires_at > now);
        self.entries.len() != before
    }

    pub fn dispose(&mut self) {
        self.entries.clear();
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn render_lines(&self, width: usize) -> Vec<String> {
        self.entries
            .iter()
            .map(|e| {
                let text = format!(" {} ", e.message);
                let truncated = utils::truncate_to_width(&text, width, "", false);
                format!("\x1b[7m{}\x1b[27m", truncated)
            })
            .collect()
    }
}

impl Default for AltScreenFlashContainer {
    fn default() -> Self {
        Self::new()
    }
}
