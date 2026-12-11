//! Port de `components/cancellable-loader.ts`.

use super::loader::{Loader, LoaderIndicatorOptions};
use super::ThemeFn;
use crate::pi_tui::tui::{Component, InputContext, RequestRenderFn};
use std::rc::Rc;

pub struct CancellableLoader {
    inner: Loader,
    pub on_abort: Option<Rc<dyn Fn()>>,
    aborted: bool,
}

impl CancellableLoader {
    pub fn new(
        ui_request_render: Option<RequestRenderFn>,
        spinner_color_fn: ThemeFn,
        message_color_fn: ThemeFn,
        message: &str,
        indicator: Option<LoaderIndicatorOptions>,
    ) -> Self {
        Self {
            inner: Loader::new(
                ui_request_render,
                spinner_color_fn,
                message_color_fn,
                message,
                indicator,
            ),
            on_abort: None,
            aborted: false,
        }
    }

    /// AbortSignal.aborted do TS.
    pub fn aborted(&self) -> bool {
        self.aborted
    }

    pub fn dispose(&mut self) {
        self.inner.stop();
    }

    pub fn start(&mut self) {
        self.inner.start();
    }

    pub fn stop(&mut self) {
        self.inner.stop();
    }

    pub fn set_message(&mut self, message: &str) {
        self.inner.set_message(message);
    }
}

impl Component for CancellableLoader {
    fn render(&mut self, width: usize) -> Vec<String> {
        self.inner.render(width)
    }

    fn handle_input(&mut self, data: &str, ctx: &InputContext) {
        if ctx.kb.matches(data, "tui.select.cancel") {
            self.aborted = true;
            if let Some(cb) = &self.on_abort {
                cb();
            }
        }
    }

    fn invalidate(&mut self) {
        self.inner.invalidate();
    }

    fn tick(&mut self, now: std::time::Instant, ctx: &InputContext) -> bool {
        self.inner.tick(now, ctx)
    }

    fn intrinsic_height(&mut self, width: usize) -> usize {
        self.inner.intrinsic_height(width)
    }
}
