//! Port de `pi-tui/paste-burst.ts`.

use std::time::Instant;

pub const PASTE_BURST_MIN_CHARS: usize = 8;
pub const PASTE_BURST_CHAR_INTERVAL_MS: u64 = 8;
pub const PASTE_BURST_ACTIVE_IDLE_TIMEOUT_MS: u64 = 30;
pub const PASTE_BURST_ENTER_SUPPRESS_WINDOW_MS: u64 = 120;

#[derive(Debug, Default, Clone)]
pub struct PasteBurst {
    consecutive_count: usize,
    last_char_at: Option<Instant>,
    active_until: Option<Instant>,
    enter_suppress_until: Option<Instant>,
}

impl PasteBurst {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn on_plain_char(&mut self, now: Instant) {
        let consecutive = match self.last_char_at {
            Some(last)
                if now.duration_since(last).as_millis() <= PASTE_BURST_CHAR_INTERVAL_MS as u128 =>
            {
                self.consecutive_count + 1
            }
            _ => 1,
        };
        self.consecutive_count = consecutive;
        self.last_char_at = Some(now);
        if consecutive >= PASTE_BURST_MIN_CHARS {
            self.extend_window(now);
        }
    }

    pub fn extend_window(&mut self, now: Instant) {
        self.active_until =
            Some(now + std::time::Duration::from_millis(PASTE_BURST_ACTIVE_IDLE_TIMEOUT_MS));
        self.enter_suppress_until =
            Some(now + std::time::Duration::from_millis(PASTE_BURST_ENTER_SUPPRESS_WINDOW_MS));
    }

    pub fn should_insert_newline_instead_of_submit(&self, now: Instant) -> bool {
        if self.active_until.is_some_and(|t| now < t) {
            return true;
        }
        if self.enter_suppress_until.is_some_and(|t| now < t) {
            return true;
        }
        self.consecutive_count >= PASTE_BURST_MIN_CHARS
            && self.last_char_at.is_some_and(|t| {
                now.duration_since(t).as_millis() <= PASTE_BURST_CHAR_INTERVAL_MS as u128
            })
    }

    pub fn reset(&mut self) {
        self.consecutive_count = 0;
        self.last_char_at = None;
        self.active_until = None;
        self.enter_suppress_until = None;
    }
}
