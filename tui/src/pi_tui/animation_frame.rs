//! Port de `pi-tui/animation-frame.ts`: grade compartilhada de frames.
//! No Rust o relógio é dirigido pelo loop principal via `tick(now)`.

use std::rc::Rc;
use std::time::{Duration, Instant};

pub const ANIMATION_FRAME_INTERVAL_MS: u64 = 120;
pub const MAX_ANIMATION_FRAME_RATE: u32 = 60;

pub struct AnimationFrameScheduler {
    interval: Duration,
    callbacks: Vec<Rc<dyn Fn(Instant)>>,
    last_frame: Option<Instant>,
    paused: bool,
}

impl AnimationFrameScheduler {
    pub fn new() -> Self {
        Self {
            interval: Duration::from_millis(ANIMATION_FRAME_INTERVAL_MS),
            callbacks: Vec::new(),
            last_frame: None,
            paused: false,
        }
    }

    pub fn set_frame_rate(&mut self, fps: u32) -> Result<(), String> {
        if !(1..=MAX_ANIMATION_FRAME_RATE).contains(&fps) {
            return Err(format!(
                "frame rate must be an integer from 1 to 60: {}",
                fps
            ));
        }
        self.interval = Duration::from_millis((1000.0 / fps as f64).round() as u64);
        Ok(())
    }

    pub fn frame_interval(&self) -> Duration {
        self.interval
    }

    pub fn request_animation_frame(&mut self, callback: Rc<dyn Fn(Instant)>) {
        self.callbacks.push(callback);
    }

    pub fn cancel_animation_frame(&mut self) {
        self.callbacks.clear();
    }

    pub fn pause(&mut self) {
        self.paused = true;
    }

    pub fn resume(&mut self) {
        self.paused = false;
    }

    /// Executa callbacks se o próximo slot da grade venceu. Retorna true se rodou.
    pub fn tick(&mut self, now: Instant) -> bool {
        if self.paused || self.callbacks.is_empty() {
            return false;
        }
        let due = match self.last_frame {
            None => true,
            Some(last) => {
                let elapsed = now.duration_since(last);
                elapsed >= self.interval
            }
        };
        if !due {
            return false;
        }
        // Snap para a grade: próximo slot após o último frame.
        self.last_frame = Some(now);
        let callbacks = std::mem::take(&mut self.callbacks);
        let mut first_error: Option<String> = None;
        for cb in &callbacks {
            match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| cb(now))) {
                Ok(()) => {}
                Err(e) => {
                    if first_error.is_none() {
                        first_error = Some(format!("{:?}", e));
                    }
                }
            }
        }
        if let Some(err) = first_error {
            eprintln!("animation frame callback error: {}", err);
        }
        true
    }

    pub fn pending_count(&self) -> usize {
        self.callbacks.len()
    }
}

impl Default for AnimationFrameScheduler {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    #[test]
    fn grid_and_rate() {
        let mut sched = AnimationFrameScheduler::new();
        assert!(sched.set_frame_rate(0).is_err());
        assert!(sched.set_frame_rate(61).is_err());
        sched.set_frame_rate(10).unwrap();
        let hits: Rc<RefCell<Vec<Instant>>> = Rc::new(RefCell::new(vec![]));
        let cloned = hits.clone();
        sched.request_animation_frame(Rc::new(move |t| cloned.borrow_mut().push(t)));
        let t0 = Instant::now();
        assert!(sched.tick(t0));
        assert_eq!(hits.borrow().len(), 1);
    }
}
