//! Port de `components/mouse-region.ts`.

use crate::pi_tui::layout::LayoutCtx;
use crate::pi_tui::tui::{
    dispatch_mouse_event, Component, InputContext, TuiMouseEvent, TuiMouseEventResult,
};
use std::rc::Rc;
use std::time::Instant;

pub type MouseRegionHandler = Rc<dyn Fn(&TuiMouseEvent) -> Option<TuiMouseEventResult>>;

pub struct MouseRegion {
    child: Box<dyn Component>,
    on_mouse: MouseRegionHandler,
}

impl MouseRegion {
    pub fn new(child: Box<dyn Component>, on_mouse: MouseRegionHandler) -> Self {
        Self { child, on_mouse }
    }
}

impl Component for MouseRegion {
    fn render(&mut self, width: usize) -> Vec<String> {
        self.child.render(width)
    }

    fn handle_input(&mut self, data: &str, ctx: &InputContext) {
        self.child.handle_input(data, ctx);
    }

    fn handle_mouse(&mut self, event: &TuiMouseEvent) -> Option<TuiMouseEventResult> {
        if let Some((result, _)) = dispatch_mouse_event(&mut *self.child, event) {
            return Some(result);
        }
        (self.on_mouse)(event)
    }

    fn invalidate(&mut self) {
        self.child.invalidate();
    }

    fn tick(&mut self, now: Instant, ctx: &InputContext) -> bool {
        self.child.tick(now, ctx)
    }

    fn intrinsic_height(&mut self, width: usize) -> usize {
        self.child.intrinsic_height(width)
    }

    fn paint_layout(
        &mut self,
        ctx: &mut LayoutCtx,
        x: usize,
        y: usize,
        width: usize,
        height: usize,
    ) {
        let id = self.id();
        ctx.record_box(id, x, y, width, height, 0);
        self.child.paint_layout(ctx, x, y, width, height);
    }

    fn children_mut(&mut self) -> Vec<&mut dyn Component> {
        vec![&mut *self.child as &mut dyn Component]
    }

    fn children_ref(&self) -> Vec<&dyn Component> {
        vec![&*self.child as &dyn Component]
    }

    fn set_focused_by_id(&mut self, id: usize, focused: bool) -> bool {
        if self.id() == id {
            return true;
        }
        self.child.set_focused_by_id(id, focused)
    }

    fn clear_all_focus(&mut self) {
        self.child.clear_all_focus();
    }
}
