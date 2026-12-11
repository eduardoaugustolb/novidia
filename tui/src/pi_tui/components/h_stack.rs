//! Port de `components/h-stack.ts`.

use super::stack::{allocate_for_entries, StackAlign, StackEntry, StackOptions};
use crate::pi_tui::layout::LayoutCtx;
use crate::pi_tui::layout::StackEntryInfo;
use crate::pi_tui::tui::{
    composite_tui_line, Component, InputContext, TuiMouseEvent, TuiMouseEventResult,
};
use crate::pi_tui::utils;
use std::time::Instant;

pub struct HStack {
    entries: Vec<StackEntry>,
    gap: usize,
    align: StackAlign,
}

impl HStack {
    pub fn new(entries: Vec<StackEntry>, options: StackOptions) -> Self {
        Self {
            entries,
            gap: options.gap,
            align: options.align,
        }
    }

    pub fn from_components(components: Vec<Box<dyn Component>>) -> Self {
        Self {
            entries: components.into_iter().map(StackEntry::plain).collect(),
            gap: 0,
            align: StackAlign::Stretch,
        }
    }

    fn intrinsic_widths(
        &mut self,
        avail_width: usize,
        viewport_height: usize,
    ) -> Vec<Option<usize>> {
        self.entries
            .iter_mut()
            .map(|e| {
                if !e.is_visible(avail_width, viewport_height) {
                    return None;
                }
                let lines = e.component.render(avail_width.max(1));
                Some(
                    lines
                        .iter()
                        .map(|l| utils::visible_width(l))
                        .max()
                        .unwrap_or(0),
                )
            })
            .collect()
    }

    fn infos(&self, intrinsics: &[Option<usize>]) -> (Vec<usize>, Vec<StackEntryInfo>) {
        let mut idxs = Vec::new();
        let mut infos = Vec::new();
        for (i, (e, v)) in self.entries.iter().zip(intrinsics.iter()).enumerate() {
            if let Some(w) = v {
                idxs.push(i);
                infos.push(e.info(*w));
            }
        }
        (idxs, infos)
    }
}

impl Component for HStack {
    fn render(&mut self, width: usize) -> Vec<String> {
        let intrinsics = self.intrinsic_widths(width, usize::MAX);
        let (visible_idx, infos) = self.infos(&intrinsics);
        let sizes = allocate_for_entries(&infos, Some(width), self.gap);
        let mut rendered: Vec<Vec<String>> = Vec::new();
        for (vi, &idx) in visible_idx.iter().enumerate() {
            let w = sizes[vi];
            let lines = if w == 0 {
                vec![]
            } else {
                self.entries[idx].component.render(w)
            };
            rendered.push(lines);
        }
        let height = rendered.iter().map(|l| l.len()).max().unwrap_or(0);
        let mut lines: Vec<String> = Vec::new();
        for row in 0..height {
            let mut line = String::new();
            let mut x = 0usize;
            for (vi, child_lines) in rendered.iter().enumerate() {
                let offset = match self.align {
                    StackAlign::Stretch | StackAlign::Start => 0,
                    StackAlign::Center => (height - child_lines.len()) / 2,
                    StackAlign::End => height - child_lines.len(),
                };
                let seg_row = row.checked_sub(offset);
                let seg = seg_row
                    .and_then(|r| child_lines.get(r))
                    .cloned()
                    .unwrap_or_default();
                line = composite_tui_line(&line, &seg, x, width);
                x += sizes[vi] + self.gap;
                if vi + 1 < rendered.len() {
                    // gap já avançado via x; nada a pintar nas colunas de gap
                }
            }
            lines.push(line);
        }
        lines
    }

    fn handle_input(&mut self, data: &str, ctx: &InputContext) {
        for e in &mut self.entries {
            e.component.handle_input(data, ctx);
        }
    }

    fn handle_mouse(&mut self, event: &TuiMouseEvent) -> Option<TuiMouseEventResult> {
        for e in &mut self.entries {
            if let Some(result) = e.component.handle_mouse(event) {
                return Some(result);
            }
        }
        None
    }

    fn invalidate(&mut self) {
        for e in &mut self.entries {
            e.component.invalidate();
        }
    }

    fn tick(&mut self, now: Instant, ctx: &InputContext) -> bool {
        let mut dirty = false;
        for e in &mut self.entries {
            dirty |= e.component.tick(now, ctx);
        }
        dirty
    }

    fn intrinsic_height(&mut self, width: usize) -> usize {
        self.render(width).len()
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
        let intrinsics = self.intrinsic_widths(width, height);
        let (visible_idx, infos) = self.infos(&intrinsics);
        let sizes = allocate_for_entries(&infos, Some(width), self.gap);
        let mut cx = x;
        for (vi, &idx) in visible_idx.iter().enumerate() {
            let w = sizes[vi];
            if w > 0 {
                let child_h = self.entries[idx].component.intrinsic_height(w);
                let offset = match self.align {
                    StackAlign::Stretch | StackAlign::Start => 0,
                    StackAlign::Center => height.saturating_sub(child_h) / 2,
                    StackAlign::End => height.saturating_sub(child_h),
                };
                let paint_h = if self.align == StackAlign::Stretch {
                    height
                } else {
                    child_h.min(height)
                };
                self.entries[idx]
                    .component
                    .paint_layout(ctx, cx, y + offset, w, paint_h);
            }
            cx += w + self.gap;
            if cx - x >= width {
                break;
            }
        }
    }

    fn children_mut(&mut self) -> Vec<&mut dyn Component> {
        self.entries
            .iter_mut()
            .map(|e| &mut *e.component as &mut dyn Component)
            .collect()
    }

    fn children_ref(&self) -> Vec<&dyn Component> {
        self.entries
            .iter()
            .map(|e| &*e.component as &dyn Component)
            .collect()
    }

    fn set_focused_by_id(&mut self, id: usize, focused: bool) -> bool {
        if self.id() == id {
            return true;
        }
        for e in &mut self.entries {
            if e.component.set_focused_by_id(id, focused) {
                return true;
            }
        }
        false
    }

    fn clear_all_focus(&mut self) {
        for e in &mut self.entries {
            e.component.clear_all_focus();
        }
    }
}
