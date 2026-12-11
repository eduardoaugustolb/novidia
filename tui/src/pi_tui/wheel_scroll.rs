//! Port de `pi-tui/wheel-scroll.ts`: linhas fixas ou acelerador "auto".

use std::time::Instant;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum WheelScrollLines {
    Fixed(usize),
    Auto,
}

pub struct WheelScrollAccelerator {
    lines: WheelScrollLines,
    last_direction: i32,
    last_at: Option<Instant>,
    avg_gap_ms: f64,
    carry: f64,
}

impl WheelScrollAccelerator {
    pub fn new(lines: WheelScrollLines) -> Self {
        let lines = match lines {
            WheelScrollLines::Fixed(0) => WheelScrollLines::Fixed(1),
            other => other,
        };
        Self {
            lines,
            last_direction: 0,
            last_at: None,
            avg_gap_ms: 0.0,
            carry: 0.0,
        }
    }

    /// Próximo número de linhas para um evento de wheel na direção `dir` (±1).
    pub fn next(&mut self, dir: i32, now: Instant) -> usize {
        match self.lines {
            WheelScrollLines::Fixed(n) => n.max(1),
            WheelScrollLines::Auto => {
                let macos_local = cfg!(target_os = "macos")
                    && std::env::var_os("SSH_CONNECTION").is_none()
                    && std::env::var_os("SSH_TTY").is_none();
                if macos_local {
                    return 1;
                }
                let gap_ms = match self.last_at {
                    Some(last) if dir == self.last_direction => {
                        now.duration_since(last).as_millis() as f64
                    }
                    _ => {
                        self.last_direction = dir;
                        self.last_at = Some(now);
                        self.avg_gap_ms = 0.0;
                        self.carry = 0.0;
                        return 1;
                    }
                };
                self.last_direction = dir;
                self.last_at = Some(now);
                if gap_ms < 5.0 {
                    return 1;
                }
                self.avg_gap_ms = if self.avg_gap_ms == 0.0 {
                    gap_ms
                } else {
                    (self.avg_gap_ms + gap_ms) / 2.0
                };
                let raw = (100.0 / self.avg_gap_ms.max(1.0)).clamp(1.0, 6.0) + self.carry;
                let whole = raw.floor();
                self.carry = raw - whole;
                (whole as usize).max(1)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixed_lines() {
        let mut a = WheelScrollAccelerator::new(WheelScrollLines::Fixed(3));
        assert_eq!(a.next(1, Instant::now()), 3);
        let mut b = WheelScrollAccelerator::new(WheelScrollLines::Fixed(0));
        assert_eq!(b.next(-1, Instant::now()), 1);
    }
}
