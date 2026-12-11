//! Port de `components/v-stack.ts`.

use super::stack::{
    allocate_for_entries, intrinsic_heights, stack_infos, StackAlign, StackEntry, StackOptions,
};
use crate::pi_tui::layout::LayoutCtx;
use crate::pi_tui::tui::{Component, InputContext, TuiMouseEvent, TuiMouseEventResult};
use std::time::Instant;

pub struct VStack {
    entries: Vec<StackEntry>,
    gap: usize,
    // Reservado para paridade com StackOptions do TS; a pintura usa largura cheia.
    #[allow(dead_code)]
    align: StackAlign,
}

impl VStack {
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

    pub fn add(&mut self, entry: StackEntry) {
        self.entries.push(entry);
    }

    pub fn entries_mut(&mut self) -> &mut Vec<StackEntry> {
        &mut self.entries
    }
}

impl Component for VStack {
    fn render(&mut self, width: usize) -> Vec<String> {
        let intrinsics = intrinsic_heights(&mut self.entries, width, usize::MAX);
        let (visible_idx, infos) = stack_infos(&self.entries, &intrinsics);
        let sizes = allocate_for_entries(&infos, None, self.gap);
        let mut lines: Vec<String> = Vec::new();
        let mut size_iter = sizes.iter();
        for (vi, &idx) in visible_idx.iter().enumerate() {
            let size = *size_iter.next().unwrap_or(&0);
            if vi > 0 {
                for _ in 0..self.gap {
                    lines.push(String::new());
                }
            }
            let child_lines = self.entries[idx].component.render(width);
            for i in 0..size {
                lines.push(child_lines.get(i).cloned().unwrap_or_default());
            }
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
        let intrinsics = intrinsic_heights(&mut self.entries, width, usize::MAX);
        let (_, infos) = stack_infos(&self.entries, &intrinsics);
        let sizes = allocate_for_entries(&infos, None, self.gap);
        sizes.iter().sum::<usize>() + self.gap * infos.len().saturating_sub(1)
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
        let intrinsics = intrinsic_heights(&mut self.entries, width, height);
        let (visible_idx, infos) = stack_infos(&self.entries, &intrinsics);
        let sizes = allocate_for_entries(&infos, Some(height), self.gap);
        let mut row = y;
        for (vi, &idx) in visible_idx.iter().enumerate() {
            let size = sizes[vi];
            if vi > 0 {
                row += self.gap;
            }
            if size > 0 {
                self.entries[idx]
                    .component
                    .paint_layout(ctx, x, row, width, size);
            }
            row += size;
            if row - y >= height {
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
